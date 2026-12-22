//! DBeaver-style editing of a table's rows in the result grid: cells are edited in place,
//! rows are added, duplicated or marked for deletion, and everything stays staged in the
//! grid's changeset until Save writes it in one transaction or Cancel drops it.

use std::rc::Rc;

use gpui::prelude::FluentBuilder;
use ui_grid::{CellEdit, CellEditorRenderer, RowRef};

use super::*;
use db_wire::sql::{RowChanges, SqlDialect};

const MAX_DUPLICATE_CELLS: u64 = 1024;

fn validate_duplicate_range(first: u64, last: u64, columns: usize) -> Result<(), String> {
    let rows = last
        .checked_sub(first)
        .and_then(|span| span.checked_add(1))
        .ok_or("The selected row range is unavailable")?;
    if rows.saturating_mul(columns as u64) > MAX_DUPLICATE_CELLS {
        return Err("Duplicate supports up to 1,024 cells at a time".into());
    }
    Ok(())
}

/// Original bytes of a fetched cell. Unlike `QueryResultPager::get_cell`, a page that cannot
/// be read back is an error: an edit must never take an unreadable original for NULL or "".
fn read_original_cell(
    pager: &db_wire::QueryResultPager,
    row: u64,
    col: usize,
) -> Result<Option<Vec<u8>>, String> {
    pager
        .try_with_row(row, |cells| cells.cell(col).map(<[u8]>::to_vec))
        .map_err(|error| format!("{UNREADABLE_CELL_PREFIX}: {error:#}"))
}

/// The staged value of a cell if any, else its original; `None` for SQL NULL and for an
/// unset cell of a new row. Fails when the original sits on a page that cannot be read.
fn current_cell(
    grid: &VirtualDataGrid,
    pager: &db_wire::QueryResultPager,
    row: u64,
    col: usize,
) -> Result<Option<String>, String> {
    ui_grid::try_resolve_cell(pager, &grid.changeset, row, col)
        .map_err(|error| format!("{UNREADABLE_CELL_PREFIX}: {error}"))
}

/// Text the cell editor opens with: "" for NULL and unset cells, which `stage_cell_text`
/// keeps as they are when nothing is typed. An unreadable cell does not open on "".
fn editor_seed(grid: &VirtualDataGrid, row: u64, col: usize) -> Result<String, String> {
    let Some(pager) = grid.pager.as_ref() else {
        return Ok(String::new());
    };
    current_cell(grid, pager, row, col).map(Option::unwrap_or_default)
}

/// Stages the editor's text for its cell as one undo step. Nothing is staged when the
/// original of a fetched cell cannot be read, since it is recorded for the Save `WHERE`,
/// or when no text was entered in a NULL or unset cell, which the editor shows as "".
fn stage_cell_text(
    grid: &mut VirtualDataGrid,
    pager: &db_wire::QueryResultPager,
    edit: CellEdit,
) -> Result<(), String> {
    let current = current_cell(grid, pager, edit.row, edit.col)?;
    if current.is_none() && edit.text.is_empty() {
        return Ok(());
    }
    let unchanged_text = current.as_deref() == Some(edit.text.as_str());
    match grid.changeset.resolve_row(edit.row) {
        RowRef::New(i) => grid.stage(|changeset| {
            if let Some(row) = changeset.inserted_rows.get_mut(i)
                && let Some(cell) = row.values.get_mut(edit.col)
            {
                row.explicit_nulls.remove(&edit.col);
                *cell = Some(edit.text);
            }
        }),
        RowRef::Fetched(row) => {
            let original = read_original_cell(pager, row, edit.col)?;
            let unchanged = original
                .as_deref()
                .map(|b| String::from_utf8_lossy(b) == edit.text.as_str())
                .unwrap_or(false);
            grid.stage(|changeset| {
                if unchanged {
                    changeset.revert_cell(row, edit.col);
                } else if !unchanged_text {
                    changeset.set_cell(row, edit.col, original, Some(edit.text));
                }
            });
        }
    }
    Ok(())
}

/// Stages the open editor's text and closes it. On failure the editor stays open with
/// the typed text, so a page that became unreadable does not eat the user's input.
pub(super) fn commit_editor(
    grid: &mut VirtualDataGrid,
    pager: &db_wire::QueryResultPager,
) -> Result<Option<CellEdit>, String> {
    let Some(edit) = grid.editing_cell.take() else {
        return Ok(None);
    };
    if let Err(message) = stage_cell_text(grid, pager, edit.clone()) {
        grid.editing_cell = Some(edit);
        return Err(message);
    }
    Ok(Some(edit))
}

/// Shows a committed edit in the compact record view. A cell that still has no value keeps
/// its NULL or DEFAULT label: the editor's "" is not its value.
pub(super) fn refresh_compact_cell(tab: &mut TabState, edit: &CellEdit) {
    let grid = &tab.current_result.grid;
    if grid.cell_value(edit.row, edit.col).is_none() {
        return;
    }
    if let Some(view) = tab
        .record_view
        .as_mut()
        .filter(|view| view.shows_compact_row(grid, edit.row))
    {
        let value = super::record_view::preview(edit.text.as_bytes());
        view.update_compact_cell(edit.col, value, grid.changeset_revision());
    }
}

/// Prefix of the banner shown when a cell's original value cannot be read back
/// from a spilled page.
const UNREADABLE_CELL_PREFIX: &str = "Cannot read original cell";

/// Whether `message` is an unreadable-cell banner that a later successful edit
/// step makes stale; any other message is unrelated and must stay.
fn is_stale_cell_read_error(message: Option<&str>) -> bool {
    message.is_some_and(|message| message.starts_with(UNREADABLE_CELL_PREFIX))
}

/// Drops a stale unreadable-cell banner after a successful begin, commit or cancel.
pub(super) fn clear_stale_cell_read_error(tab: &mut TabState) {
    if is_stale_cell_read_error(tab.current_result.last_error.as_deref()) {
        tab.current_result.last_error = None;
    }
}

/// Drops the "Save or Cancel ..." departure-guard banner once nothing is staged,
/// so it does not outlive the draft it was warning about.
pub(super) fn clear_pending_edit_guard_error(tab: &mut TabState) {
    let grid = &tab.current_result.grid;
    if grid.changeset.is_dirty() || grid.editing_cell.is_some() {
        return;
    }
    if tab
        .current_result
        .last_error
        .as_deref()
        .is_some_and(|message| message.starts_with("Save or Cancel "))
    {
        tab.current_result.last_error = None;
    }
}

fn duplicate_cell(
    grid: &VirtualDataGrid,
    row: u64,
    column: usize,
    provider: DbDriverKind,
) -> Result<Option<String>, String> {
    let pager = grid.pager.clone().ok_or("No loaded result")?;
    let row = grid.changeset.resolve_row(row);
    let staged = match row {
        RowRef::Fetched(row) => grid.changeset.edited_value(row, column),
        RowRef::New(index) => Some(grid.changeset.inserted_rows[index].values[column].as_deref()),
    };
    if staged
        .flatten()
        .is_some_and(|value| value.len() > super::value_files::MAX_VALUE_BYTES * 2 + 2)
    {
        return Err("Value exceeds the duplication size limit".into());
    }
    super::value_editor::read_value(super::value_editor::ValueRead {
        pager,
        row,
        column,
        staged: staged.map(|value| value.map(str::to_owned)),
        provider,
    })
    .map(|(value, _)| value)
}

impl Workspace {
    /// Whether the active tab shows a table whose rows can be edited
    pub(super) fn can_edit_active_rows(&self) -> bool {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return false;
        };
        !self.operations.is_running()
            && (tab.table_name.is_some() || self.editable_query_result(self.active_tab))
            && tab.reference_picker.is_none()
            && tab.current_result.grid.pager.is_some()
            && self
                .tab_session(self.active_tab)
                .driver
                .as_ref()
                .is_some_and(|driver| !driver.is_read_only())
    }

    /// Whether the active tab has staged edits waiting for Save or Cancel
    pub(super) fn has_pending_edits(&self) -> bool {
        self.tabs.get(self.active_tab).is_some_and(|t| {
            t.current_result.grid.changeset.is_dirty()
                || t.current_result.grid.editing_cell.is_some()
        })
    }

    /// Opens the in-place editor on a cell (double-click or the "Edit cell" button)
    pub(super) fn begin_cell_edit(&mut self, row: u64, col: usize) {
        if !self.commit_cell_edit() {
            return;
        }
        if !self.can_edit_active_rows() {
            return;
        }
        let tab = &mut self.tabs[self.active_tab];
        let is_deleted = matches!(tab.current_result.grid.changeset.resolve_row(row), RowRef::Fetched(f) if tab.current_result.grid.changeset.is_deleted(f));
        let compact_row = tab
            .record_view
            .as_ref()
            .is_some_and(|view| view.shows_compact_row(&tab.current_result.grid, row));
        let visible = if compact_row {
            tab.current_result
                .grid
                .pager
                .as_ref()
                .is_some_and(|pager| col < pager.columns.len())
        } else {
            tab.current_result.grid.display_columns().contains(&col)
        };
        if is_deleted || row >= tab.current_result.grid.row_count() || !visible {
            return;
        }
        if tab.is_script()
            && !tab
                .current_result
                .grid
                .pager
                .as_ref()
                .and_then(|pager| pager.query_edit_origin.as_ref())
                .and_then(|origin| origin.columns.get(col))
                .is_some_and(|column| column.writable && !column.key)
        {
            tab.current_result.last_error = Some("This query result column is read-only".into());
            return;
        }
        if tab
            .current_result
            .grid
            .pager
            .as_ref()
            .and_then(|pager| pager.columns.get(col))
            .is_some_and(|column| column.data_type == DataType::Bytea)
        {
            tab.current_result.last_error =
                Some("Use Value editor to edit binary bytes without text conversion".into());
            return;
        }
        // Seed first: a failed read must not close the compact record view.
        let text = match editor_seed(&tab.current_result.grid, row, col) {
            Ok(text) => text,
            Err(message) => {
                tab.current_result.last_error = Some(message);
                return;
            }
        };
        if tab
            .record_view
            .as_ref()
            .is_some_and(|view| view.compact && !compact_row)
        {
            tab.leave_record_view();
        }
        tab.current_result.grid.selection = ui_grid::GridSelection::single(row, col);
        tab.current_result.grid.editing_cell = Some(CellEdit {
            row,
            col,
            text,
            caret: usize::MAX,
            anchor: Some(0),
        });
        clear_stale_cell_read_error(tab);
        self.input.cell_edit_history.clear();
        self.input.is_filter_focused = false;
        self.blur_fetch_size();
        self.input.cursor_visible = true;
    }

    /// Opens the editor on the focused cell
    pub(super) fn edit_focused_cell(&mut self) {
        let focus = self
            .tabs
            .get(self.active_tab)
            .and_then(|t| t.current_result.grid.selection.focus);
        if let Some(f) = focus {
            self.begin_cell_edit(f.row, f.col);
        }
    }

    /// Closes the in-place editor, staging its text in the changeset as one undo step.
    /// Returns `false` when staging failed: the editor stays open with the typed text and
    /// the error is shown, so callers about to save, move focus or leave must stop.
    #[must_use]
    pub(super) fn commit_cell_edit(&mut self) -> bool {
        if self.operations.is_running() {
            return true;
        }
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return true;
        };
        let Some(pager) = tab.current_result.grid.pager.clone() else {
            tab.current_result.grid.editing_cell = None;
            return true;
        };
        let edit = match commit_editor(&mut tab.current_result.grid, &pager) {
            Ok(Some(edit)) => edit,
            Ok(None) => return true,
            Err(message) => {
                tab.current_result.last_error = Some(message);
                return false;
            }
        };
        clear_stale_cell_read_error(tab);
        refresh_compact_cell(tab, &edit);
        true
    }

    pub(super) fn set_grid_empty_value(
        &mut self,
        focus: ui_grid::GridCoord,
        default: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_active_rows() {
            return;
        }
        let tab = &mut self.tabs[self.active_tab];
        let Some(pager) = tab.current_result.grid.pager.clone() else {
            return;
        };
        let Some(column) = pager.columns.get(focus.col) else {
            return;
        };
        if tab.is_script()
            && !pager
                .query_edit_origin
                .as_ref()
                .and_then(|origin| origin.columns.get(focus.col))
                .is_some_and(|column| column.writable && !column.key)
        {
            return;
        }
        if tab.schema_stale
            || tab.current_result.grid.editing_cell.is_some()
            || focus.row >= tab.current_result.grid.row_count()
        {
            return;
        }
        if !default && !column.nullable {
            tab.current_result.last_error =
                Some(format!("Column {} does not accept SQL NULL", column.name));
            cx.notify();
            return;
        }
        let row = tab.current_result.grid.changeset.resolve_row(focus.row);
        match row {
            RowRef::New(index) => tab.current_result.grid.stage(|changes| {
                let row = &mut changes.inserted_rows[index];
                row.values[focus.col] = None;
                if default {
                    row.explicit_nulls.remove(&focus.col);
                } else {
                    row.explicit_nulls.insert(focus.col);
                }
            }),
            RowRef::Fetched(row)
                if !default && !tab.current_result.grid.changeset.is_deleted(row) =>
            {
                let Some((page, local_row)) = pager.locate_row(row) else {
                    return;
                };
                let page = match pager.get_page(page) {
                    Ok(page) => page,
                    Err(error) => {
                        tab.current_result.last_error =
                            Some(format!("{UNREADABLE_CELL_PREFIX}: {error}"));
                        cx.notify();
                        return;
                    }
                };
                let original = page.get_cell(local_row, focus.col).map(<[u8]>::to_vec);
                tab.current_result.grid.stage(|changes| {
                    if original.is_some() {
                        changes.set_cell(row, focus.col, original, None);
                    } else {
                        changes.revert_cell(row, focus.col);
                    }
                });
            }
            _ => return,
        }
        tab.current_result.last_error = None;
        cx.notify();
    }

    /// Closes the in-place editor without keeping what was typed
    pub(super) fn cancel_cell_edit(&mut self) {
        if self.operations.is_running() {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.cancel_cell_edit();
        }
    }

    /// Adds an empty row below the focused row, or at the end without a selection,
    /// and opens the editor on it
    pub(super) fn add_row(&mut self) {
        if self
            .tabs
            .get(self.active_tab)
            .is_some_and(TabState::is_script)
        {
            return;
        }

        if !self.can_edit_active_rows() {
            return;
        }
        if !self.commit_cell_edit() {
            return;
        }
        let tab = &mut self.tabs[self.active_tab];
        let num_cols = tab
            .current_result
            .grid
            .pager
            .as_ref()
            .map(|p| p.num_cols() as usize)
            .unwrap_or(0);
        let Some(first_column) = tab.current_result.grid.display_columns().first().copied() else {
            return;
        };
        let row_count = tab.current_result.grid.row_count();
        let row = tab
            .current_result
            .grid
            .selection
            .focus
            .map(|f| (f.row + 1).min(row_count))
            .unwrap_or(row_count);
        tab.current_result
            .grid
            .stage(|changeset| changeset.insert_row_at(row, vec![None; num_cols]));
        tab.current_result
            .grid
            .vertical_scroll_handle
            .scroll_to_item(row as usize, ScrollStrategy::Bottom);
        let col = tab
            .current_result
            .grid
            .selection
            .focus
            .map(|f| f.col)
            .filter(|col| tab.current_result.grid.display_columns().contains(col))
            .unwrap_or(first_column);
        self.begin_cell_edit(row, col);
    }

    /// Adds a copy of every selected row right below the selection
    pub(super) fn duplicate_selected_rows(&mut self) {
        if self
            .tabs
            .get(self.active_tab)
            .is_some_and(TabState::is_script)
        {
            return;
        }

        if !self.can_edit_active_rows() {
            return;
        }
        if !self.commit_cell_edit() {
            return;
        }
        let provider = self.tab_provider(self.active_tab);
        let tab = &mut self.tabs[self.active_tab];
        let Some((min_r, max_r, _, _)) = tab.current_result.grid.selection.bounding_box() else {
            return;
        };
        let num_cols = tab
            .current_result
            .grid
            .pager
            .as_ref()
            .map(|p| p.num_cols() as usize)
            .unwrap_or(0);
        let max_r = max_r.min(tab.current_result.grid.row_count().saturating_sub(1));
        let (Some(&first_column), Some(&last_column)) = (
            tab.current_result.grid.display_columns().first(),
            tab.current_result.grid.display_columns().last(),
        ) else {
            return;
        };
        if let Err(error) = validate_duplicate_range(min_r, max_r, num_cols) {
            tab.current_result.last_error = Some(error);
            return;
        }
        let mut bytes = 0usize;
        let copies: Result<Vec<_>, String> = (min_r..=max_r)
            .map(|row| {
                let values = (0..num_cols)
                    .map(|column| {
                        let value =
                            duplicate_cell(&tab.current_result.grid, row, column, provider)?;
                        bytes += value.as_ref().map_or(0, String::len);
                        if bytes > super::value_files::MAX_VALUE_BYTES {
                            return Err("Duplicate values exceed the 256 KiB budget".into());
                        }
                        Ok(value)
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                let nulls = match tab.current_result.grid.changeset.resolve_row(row) {
                    RowRef::New(index) => tab.current_result.grid.changeset.inserted_rows[index]
                        .explicit_nulls
                        .clone(),
                    RowRef::Fetched(_) => values
                        .iter()
                        .enumerate()
                        .filter_map(|(column, value)| value.is_none().then_some(column))
                        .collect(),
                };
                Ok((values, nulls))
            })
            .collect();
        let copies = match copies {
            Ok(copies) => copies,
            Err(error) => {
                tab.current_result.last_error = Some(error);
                return;
            }
        };
        if copies.is_empty() {
            return;
        }
        let first_new = max_r + 1;
        let added = copies.len() as u64;
        tab.current_result.grid.stage(|changeset| {
            for (i, (values, nulls)) in copies.into_iter().enumerate() {
                let position = first_new + i as u64;
                changeset.insert_row_at(position, values);
                if let RowRef::New(index) = changeset.resolve_row(position) {
                    changeset.inserted_rows[index].explicit_nulls = nulls;
                }
            }
        });
        tab.current_result.grid.selection.set_range(
            ui_grid::GridCoord {
                row: first_new,
                col: first_column,
            },
            ui_grid::GridCoord {
                row: first_new + added - 1,
                col: last_column,
            },
        );
        tab.current_result
            .grid
            .vertical_scroll_handle
            .scroll_to_item((first_new + added - 1) as usize, ScrollStrategy::Bottom);
    }

    /// Marks every selected fetched row for deletion; selected new rows are dropped at once
    pub(super) fn delete_selected_rows(&mut self) {
        if self
            .tabs
            .get(self.active_tab)
            .is_some_and(TabState::is_script)
        {
            return;
        }

        if !self.can_edit_active_rows() {
            return;
        }
        self.cancel_cell_edit();
        let tab = &mut self.tabs[self.active_tab];
        let Some((min_r, max_r, _, _)) = tab.current_result.grid.selection.bounding_box() else {
            return;
        };
        let max_r = max_r.min(tab.current_result.grid.row_count().saturating_sub(1));
        let dropped_new_rows = tab.current_result.grid.stage(|changeset| {
            let mut dropped_new_rows = false;
            // Bottom up, so dropping a new row does not move the rows still to visit
            for r in (min_r..=max_r).rev() {
                match changeset.resolve_row(r) {
                    RowRef::Fetched(f) => {
                        changeset.deleted_rows.insert(f);
                    }
                    RowRef::New(i) => {
                        changeset.remove_inserted_row(i);
                        dropped_new_rows = true;
                    }
                }
            }
            dropped_new_rows
        });
        if dropped_new_rows {
            tab.current_result.grid.selection.clear();
        }
    }

    /// Drops every staged edit of the active tab (the Cancel button); Cmd+Z brings them back
    pub(super) fn discard_pending_edits(&mut self) {
        if self.operations.is_running() {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.discard_pending_edits();
        }
    }

    /// Undoes (`redo == false`) or redoes the last staged change of the active table:
    /// a cell edit, added, duplicated or deleted rows, or Cancel
    pub(super) fn step_pending_edits(&mut self, redo: bool) {
        if self.operations.is_running() {
            return;
        }
        if !self.commit_cell_edit() {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            tab.step_pending_edits(redo);
        }
    }

    pub(super) fn table_edit_statements(&self, index: usize) -> Result<Vec<String>, String> {
        let tab = self.tabs.get(index).ok_or("Table tab is unavailable")?;
        if !tab.current_result.grid.changeset.is_dirty() {
            return Ok(Vec::new());
        }
        let (Some(schema), Some(table), Some(pager)) = (
            tab.schema_name.clone(),
            tab.table_name.clone(),
            tab.current_result.grid.pager.clone(),
        ) else {
            return Err("Table result is unavailable".into());
        };

        let dialect = SqlDialect(self.tab_provider(index));
        let target = dialect.qualified_table(&schema, &table);
        // Rows are found by their primary key when the result has every key column
        let pk_names: Vec<&str> = self
            .tab_session(index)
            .table_columns
            .get(&(schema.clone(), table.clone()))
            .map(|cols| {
                cols.iter()
                    .filter(|c| c.is_primary_key)
                    .map(|c| c.name.as_str())
                    .collect()
            })
            .unwrap_or_default();
        let key_cols: Vec<usize> = pk_names
            .iter()
            .filter_map(|name| pager.columns.iter().position(|c| c.name == *name))
            .collect();
        let key_cols = if key_cols.len() == pk_names.len() {
            key_cols
        } else {
            Vec::new()
        };

        let changes = &tab.current_result.grid.changeset;
        let request = RowChanges {
            changes: changes
                .changes
                .iter()
                .map(|(key, cell)| ((key.row_idx, key.col_idx), cell.new_value.clone()))
                .collect(),
            inserted_rows: changes
                .inserted_rows
                .iter()
                .map(|row| row.values.clone())
                .collect(),
            inserted_nulls: changes
                .inserted_rows
                .iter()
                .enumerate()
                .flat_map(|(row, values)| {
                    values
                        .explicit_nulls
                        .iter()
                        .map(move |&column| (row, column))
                })
                .collect(),
            deleted_rows: changes.deleted_rows.clone(),
        };
        request
            .plan_sql(&target, &pager, &key_cols, dialect)
            .map_err(|error| format!("{error:#}"))
    }

    /// Writes the staged edits of the active tab to the database in one transaction,
    /// then reloads the rows (Save button / Cmd+S)
    pub(super) fn save_pending_edits(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab)
            && tab.schema_stale
        {
            tab.current_result.last_error =
                Some("Schema changed; cancel staged row edits and reload before saving".into());
            cx.notify();
            return;
        }
        if !self.commit_cell_edit() {
            cx.notify();
            return;
        }
        if self
            .tabs
            .get(self.active_tab)
            .is_some_and(TabState::is_script)
        {
            self.save_query_result_edits(cx);
            return;
        }
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        if !tab.current_result.grid.changeset.is_dirty() {
            return;
        }
        let Some(driver) = self.tab_session(self.active_tab).driver.clone() else {
            return;
        };
        if driver.supports_script_session() {
            let boundary = if self.tabs[self.active_tab].manual_transactions {
                super::table_session::Boundary::Save
            } else {
                super::table_session::Boundary::Commit
            };
            self.apply_table_transaction(boundary, cx);
            return;
        }
        if self.operations.is_running() {
            cx.notify();
            return;
        }
        let statements = match self.table_edit_statements(self.active_tab) {
            Ok(statements) => statements,
            Err(error) => {
                self.tabs[self.active_tab].current_result.last_error = Some(error);
                cx.notify();
                return;
            }
        };
        let tab_id = tab.id;
        let connection_id = tab
            .connection_id
            .clone()
            .expect("table tab owns a connection");
        let saved_changes = tab.current_result.grid.changeset.clone();
        let Some(operation_id) =
            self.operations
                .begin(tab_id, connection_id, driver.clone(), OperationKind::Save)
        else {
            return;
        };
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = db_wire::run_on_shared_runtime(async move {
                driver.apply_row_changes(&statements).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if !this.operations.finish(operation_id) {
                    return;
                }
                let Some(idx) = this.tabs.iter().position(|t| t.id == tab_id) else {
                    return;
                };
                let saved = this.tabs[idx]
                    .finish_row_save(&saved_changes, result.map_err(|error| format!("{error:#}")));
                if saved && idx == this.active_tab {
                    this.run_active_query(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Save / Cancel and the row editing buttons at the start of the result footer
    pub(super) fn render_edit_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = &self.theme;
        let can_edit = self.can_edit_active_rows();
        let can_change_rows = can_edit
            && self
                .tabs
                .get(self.active_tab)
                .is_some_and(|tab| !tab.is_script());
        let has_selection = self
            .tabs
            .get(self.active_tab)
            .is_some_and(|t| t.current_result.grid.selection.focus.is_some());
        let dirty = self.has_pending_edits() && !self.operations.is_running();

        let button =
            |id: &'static str, icon: &'static str, label: Option<&'static str>, enabled: bool| {
                let el = div()
                    .id(id)
                    .flex()
                    .items_center()
                    .gap_1()
                    .h(px(20.0))
                    .px_1()
                    .rounded_xs()
                    .text_size(px(11.0))
                    .text_color(if enabled {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    })
                    .child(img(icon).w(px(14.0)).h(px(14.0)))
                    .children(label);
                if enabled {
                    el.cursor_pointer().hover(|s| s.bg(theme.bg_surface_hover))
                } else {
                    el.opacity(0.45)
                }
            };
        let separator = || div().w(px(1.0)).h(px(14.0)).bg(theme.border);

        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                button("btn-save-edits", "icons/save.svg", Some("Save"), dirty).when(dirty, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| {
                        this.save_pending_edits(cx);
                        cx.notify();
                    }))
                }),
            )
            .child(
                button(
                    "btn-cancel-edits",
                    "icons/cancel.svg",
                    Some("Cancel"),
                    dirty,
                )
                .when(dirty, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| {
                        this.discard_pending_edits();
                        cx.notify();
                    }))
                }),
            )
            .child(separator())
            .child(
                button(
                    "btn-edit-cell",
                    "icons/row_edit.svg",
                    None,
                    can_edit && has_selection,
                )
                .when(can_edit && has_selection, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| {
                        this.edit_focused_cell();
                        cx.notify();
                    }))
                }),
            )
            .child(
                button("btn-add-row", "icons/row_add.svg", None, can_change_rows).when(
                    can_change_rows,
                    |b| {
                        b.on_click(cx.listener(|this, _, _, cx| {
                            this.add_row();
                            cx.notify();
                        }))
                    },
                ),
            )
            .child(
                button(
                    "btn-duplicate-row",
                    "icons/row_copy.svg",
                    None,
                    can_change_rows && has_selection,
                )
                .when(can_change_rows && has_selection, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| {
                        this.duplicate_selected_rows();
                        cx.notify();
                    }))
                }),
            )
            .child(
                button(
                    "btn-delete-row",
                    "icons/row_delete.svg",
                    None,
                    can_change_rows && has_selection,
                )
                .when(can_change_rows && has_selection, |b| {
                    b.on_click(cx.listener(|this, _, _, cx| {
                        this.delete_selected_rows();
                        cx.notify();
                    }))
                }),
            )
            .child(separator())
    }

    /// The editor drawn inside the cell being edited
    pub(super) fn cell_editor_renderer(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<(u64, usize, CellEditorRenderer)> {
        let edit = self
            .tabs
            .get(self.active_tab)?
            .current_result
            .grid
            .editing_cell
            .clone()?;
        let caret_visible = self.input.cursor_visible;
        let workspace = cx.entity().downgrade();
        let pick: CaretPick = Rc::new(move |index, kind, _, cx| {
            let _ = workspace.update(cx, |this, cx| {
                if let Some(e) = this
                    .tabs
                    .get_mut(this.active_tab)
                    .and_then(|t| t.current_result.grid.editing_cell.as_mut())
                {
                    apply_pick(&mut e.caret, &mut e.anchor, index, kind, true);
                }
                this.input.cursor_visible = true;
                cx.notify();
            });
        });
        let (row, col) = (edit.row, edit.col);
        let render: CellEditorRenderer = Rc::new(move || {
            let len = edit.text.chars().count();
            let selection = selection_range(edit.anchor, edit.caret, len);
            ui_editor::line_input::pick_surface(
                div().flex().items_center().overflow_hidden(),
                usize::MAX,
                &pick,
            )
            .children(render_caret_text(
                &edit.text,
                Some(edit.caret.min(len)),
                caret_visible,
                selection,
                &pick,
            ))
            .into_any_element()
        });
        Some((row, col, render))
    }
}

#[cfg(test)]
mod value_tests {
    use super::{
        CellEdit, UNREADABLE_CELL_PREFIX, clear_pending_edit_guard_error, commit_editor,
        duplicate_cell, editor_seed, is_stale_cell_read_error, stage_cell_text,
        validate_duplicate_range,
    };
    use crate::workspace::TabState;
    use db_wire::{DatabaseDriver, DbDriverKind, SqliteDriver};
    use ui_core::theme::Theme;
    use ui_grid::VirtualDataGrid;

    #[test]
    fn duplication_rejects_stale_overflowing_or_oversized_selections() {
        assert!(validate_duplicate_range(9, 8, 1).is_err());
        assert!(validate_duplicate_range(0, u64::MAX, 1).is_err());
        assert!(validate_duplicate_range(0, 1024, 1).is_err());
        assert!(validate_duplicate_range(0, 0, 1025).is_err());
        assert!(validate_duplicate_range(0, 1023, 1).is_ok());
        assert!(validate_duplicate_range(12, 12, 2).is_ok());
    }

    #[test]
    fn duplicate_then_save_preserves_raw_binary_prefix_and_non_utf8() {
        db_wire::get_runtime().block_on(async {
            let driver = SqliteDriver::new_memory();
            driver
                .execute_query("CREATE TABLE blobs (value BLOB)")
                .await
                .unwrap();
            driver
                .execute_query(
                    "INSERT INTO blobs VALUES (X'5c7864656164'), (X'00ff'), (NULL), (X'')",
                )
                .await
                .unwrap();
            let (pager, _, _) = driver
                .execute_query("SELECT value FROM blobs")
                .await
                .unwrap();
            let grid = VirtualDataGrid::new(Some(pager), Theme::dark());
            let mut changes = db_wire::sql::RowChanges::default();
            for row in 0..4 {
                let value = duplicate_cell(&grid, row, 0, DbDriverKind::Sqlite).unwrap();
                if value.is_none() {
                    changes.inserted_nulls.insert((row as usize, 0));
                }
                changes.inserted_rows.push(vec![value]);
            }
            let sql = changes
                .plan_sql(
                    "blobs",
                    grid.pager.as_ref().unwrap(),
                    &[],
                    db_wire::sql::SqlDialect(DbDriverKind::Sqlite),
                )
                .unwrap();
            driver.apply_row_changes(&sql).await.unwrap();
            let (stored, _, _) = driver
                .execute_query("SELECT value FROM blobs")
                .await
                .unwrap();
            assert_eq!(stored.total_rows(), 8);
            for row in 0..4 {
                assert_eq!(stored.get_cell(row, 0), stored.get_cell(row + 4, 0));
            }
        });
    }

    #[test]
    fn guard_banner_clears_only_after_the_draft_is_gone() {
        let mut tab = TabState::blank(1);
        tab.current_result
            .grid
            .stage(|changes| changes.set_cell(0, 0, None, Some("draft".into())));
        tab.current_result.last_error = Some("Save or Cancel row edits before continuing".into());
        clear_pending_edit_guard_error(&mut tab);
        assert!(
            tab.current_result.last_error.is_some(),
            "draft still staged"
        );

        tab.current_result.grid.stage(|changes| changes.clear());
        clear_pending_edit_guard_error(&mut tab);
        assert_eq!(tab.current_result.last_error, None);
    }

    #[test]
    fn guard_cleanup_keeps_unrelated_errors() {
        let mut tab = TabState::blank(1);
        tab.current_result.last_error = Some("Connection lost".into());
        clear_pending_edit_guard_error(&mut tab);
        assert_eq!(
            tab.current_result.last_error.as_deref(),
            Some("Connection lost")
        );
    }

    #[test]
    fn cancel_cell_edit_clears_guard_banner_when_no_other_draft_remains() {
        let mut tab = TabState::blank(1);
        tab.current_result.grid.editing_cell = Some(ui_grid::CellEdit {
            row: 0,
            col: 0,
            text: "typing".into(),
            caret: 6,
            anchor: None,
        });
        tab.current_result.last_error = Some("Save or Cancel row edits before continuing".into());
        tab.cancel_cell_edit();
        assert!(tab.current_result.grid.editing_cell.is_none());
        assert_eq!(tab.current_result.last_error, None);
    }

    #[test]
    fn cancel_cell_edit_clears_stale_unreadable_cell_banner() {
        let mut tab = TabState::blank(1);
        tab.current_result.grid.editing_cell = Some(ui_grid::CellEdit {
            row: 0,
            col: 0,
            text: "typing".into(),
            caret: 6,
            anchor: None,
        });
        tab.current_result.last_error = Some(format!("{UNREADABLE_CELL_PREFIX}: page lost"));
        tab.cancel_cell_edit();
        assert!(tab.current_result.grid.editing_cell.is_none());
        assert_eq!(tab.current_result.last_error, None);
    }

    #[test]
    fn cancel_cell_edit_keeps_unrelated_errors() {
        let mut tab = TabState::blank(1);
        tab.current_result.grid.editing_cell = Some(ui_grid::CellEdit {
            row: 0,
            col: 0,
            text: "typing".into(),
            caret: 6,
            anchor: None,
        });
        tab.current_result.last_error = Some("Connection lost".into());
        tab.cancel_cell_edit();
        assert_eq!(
            tab.current_result.last_error.as_deref(),
            Some("Connection lost")
        );
    }

    #[test]
    fn discard_pending_edits_clears_guard_banner() {
        let mut tab = TabState::blank(1);
        tab.current_result
            .grid
            .stage(|changes| changes.set_cell(0, 0, None, Some("draft".into())));
        tab.current_result.last_error = Some("Save or Cancel row edits before continuing".into());
        tab.discard_pending_edits();
        assert!(!tab.current_result.grid.changeset.is_dirty());
        assert_eq!(tab.current_result.last_error, None);
    }

    #[test]
    fn step_pending_edits_undo_to_clean_clears_guard_banner() {
        let mut tab = TabState::blank(1);
        tab.current_result
            .grid
            .stage(|changes| changes.set_cell(0, 0, None, Some("draft".into())));
        tab.current_result.last_error = Some("Save or Cancel row edits before continuing".into());
        tab.step_pending_edits(false);
        assert!(!tab.current_result.grid.changeset.is_dirty());
        assert_eq!(tab.current_result.last_error, None);
    }

    /// Builds a result whose page 0 is spilled and then made unreadable.
    fn grid_with_unreadable_first_page() -> VirtualDataGrid {
        use db_wire::{ColumnMeta, DataType, QueryResultPager};
        let pager = std::sync::Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("val", DataType::Text)])
                .unwrap()
                .with_max_resident_pages(2),
        );
        for row in 0..400u32 {
            pager
                .append_row([Some(format!("r{row:04}{}", "x".repeat(1000)).into_bytes())])
                .unwrap();
        }
        pager.break_spill_file_for_test().unwrap();
        assert!(pager.try_with_row(0, |_| ()).is_err());
        VirtualDataGrid::new(Some(pager), Theme::dark())
    }

    #[test]
    fn editing_a_cell_on_an_unreadable_page_must_not_seed_or_stage_an_empty_original() {
        let mut grid = grid_with_unreadable_first_page();
        let pager = grid.pager.clone().unwrap();
        let seed = editor_seed(&grid, 0, 0).expect_err("the editor must not open on \"\"");
        assert!(seed.starts_with("Cannot read original cell"), "{seed}");
        // Enter on an editor that was opened with the display text of the cell
        let edit = CellEdit {
            row: 0,
            col: 0,
            text: String::new(),
            caret: 0,
            anchor: None,
        };
        let error = stage_cell_text(&mut grid, &pager, edit).expect_err("nothing may be staged");
        assert!(error.starts_with("Cannot read original cell"), "{error}");
        assert!(
            !grid.changeset.is_dirty(),
            "a no-op edit staged an overwrite with a NULL original"
        );
    }

    #[test]
    fn stale_unreadable_cell_banner_is_cleared_but_other_messages_are_kept() {
        let stale = format!("{UNREADABLE_CELL_PREFIX}: page lost");
        assert!(is_stale_cell_read_error(Some(&stale)));
        assert!(!is_stale_cell_read_error(Some("Connection lost")));
        assert!(!is_stale_cell_read_error(Some(
            "Save or Cancel row edits before continuing"
        )));
        assert!(!is_stale_cell_read_error(None));
    }

    #[test]
    fn a_failed_commit_keeps_the_editor_open_with_the_typed_text() {
        let mut grid = grid_with_unreadable_first_page();
        let pager = grid.pager.clone().unwrap();
        let typed = CellEdit {
            row: 0,
            col: 0,
            text: "typed".into(),
            caret: 5,
            anchor: Some(1),
        };
        grid.editing_cell = Some(typed.clone());
        let error = commit_editor(&mut grid, &pager).expect_err("the page is unreadable");
        assert!(error.starts_with("Cannot read original cell"), "{error}");
        assert_eq!(grid.editing_cell, Some(typed));
        assert!(!grid.changeset.is_dirty());
    }

    #[test]
    fn a_successful_commit_closes_the_editor_and_stages_the_text() {
        let mut grid = grid_with_unreadable_first_page();
        let pager = grid.pager.clone().unwrap();
        grid.stage(|changes| {
            changes.insert_row_at(400, vec![None]);
        });
        let row = grid.row_count() - 1;
        let typed = CellEdit {
            row,
            col: 0,
            text: "typed".into(),
            caret: 0,
            anchor: None,
        };
        grid.editing_cell = Some(typed.clone());
        assert_eq!(commit_editor(&mut grid, &pager), Ok(Some(typed)));
        assert_eq!(grid.editing_cell, None);
        assert_eq!(grid.cell_value(row, 0).as_deref(), Some("typed"));
        assert_eq!(commit_editor(&mut grid, &pager), Ok(None));
    }

    #[test]
    fn staged_edits_and_inserted_rows_do_not_need_the_unreadable_page() {
        let mut grid = grid_with_unreadable_first_page();
        let pager = grid.pager.clone().unwrap();
        grid.stage(|changes| {
            changes.set_cell(0, 0, Some(b"orig".to_vec()), Some("staged".into()));
            changes.insert_row_at(400, vec![None]);
        });
        let new_row = grid.row_count() - 1;
        // The staged value is the seed; no page read happens for it or for the new row
        assert_eq!(editor_seed(&grid, 0, 0).as_deref(), Ok("staged"));
        assert_eq!(editor_seed(&grid, new_row, 0).as_deref(), Ok(""));
        let edit = CellEdit {
            row: new_row,
            col: 0,
            text: "typed".into(),
            caret: 0,
            anchor: None,
        };
        stage_cell_text(&mut grid, &pager, edit).unwrap();
        assert_eq!(grid.cell_value(new_row, 0).as_deref(), Some("typed"));
    }

    #[test]
    fn editing_a_readable_cell_seeds_and_stages_as_before() {
        let mut grid = grid_with_readable_pager();
        let pager = grid.pager.clone().unwrap();
        assert_eq!(editor_seed(&grid, 1, 0).as_deref(), Ok("b"));
        let edit = |text: &str| CellEdit {
            row: 1,
            col: 0,
            text: text.into(),
            caret: 0,
            anchor: None,
        };
        stage_cell_text(&mut grid, &pager, edit("b")).unwrap();
        assert!(!grid.changeset.is_dirty());
        stage_cell_text(&mut grid, &pager, edit("changed")).unwrap();
        assert_eq!(grid.cell_value(1, 0).as_deref(), Some("changed"));
        stage_cell_text(&mut grid, &pager, edit("b")).unwrap();
        assert!(!grid.changeset.is_dirty());
    }

    fn grid_with_readable_pager() -> VirtualDataGrid {
        use db_wire::{ColumnMeta, DataType, QueryResultPager};
        let pager = std::sync::Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("val", DataType::Text)]).unwrap(),
        );
        for value in ["a", "b"] {
            pager.append_row([Some(value.as_bytes().to_vec())]).unwrap();
        }
        VirtualDataGrid::new(Some(pager), Theme::dark())
    }

    /// Column `val` with fetched rows 'abc', '' and NULL.
    fn grid_with_null_and_empty_cells() -> VirtualDataGrid {
        use db_wire::{ColumnMeta, DataType, QueryResultPager};
        let pager = std::sync::Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("val", DataType::Text)]).unwrap(),
        );
        for value in [Some(b"abc".to_vec()), Some(Vec::new()), None] {
            pager.append_row([value]).unwrap();
        }
        VirtualDataGrid::new(Some(pager), Theme::dark())
    }

    /// Opens the cell editor as `begin_cell_edit` does, replaces its text when `typed` is
    /// given, and leaves it as Enter, Tab or a click elsewhere does.
    fn open_and_leave(grid: &mut VirtualDataGrid, row: u64, col: usize, typed: Option<&str>) {
        let pager = grid.pager.clone().unwrap();
        let seed = editor_seed(grid, row, col).unwrap();
        grid.editing_cell = Some(CellEdit {
            row,
            col,
            text: typed.map_or(seed, str::to_string),
            caret: usize::MAX,
            anchor: Some(0),
        });
        commit_editor(grid, &pager).unwrap();
        assert_eq!(grid.editing_cell, None);
    }

    /// What Save sends for the staged edits, built as `table_edit_statements` does.
    fn saved_changes(grid: &VirtualDataGrid) -> db_wire::sql::RowChanges {
        let staged = &grid.changeset;
        db_wire::sql::RowChanges {
            changes: staged
                .changes
                .iter()
                .map(|(key, cell)| ((key.row_idx, key.col_idx), cell.new_value.clone()))
                .collect(),
            inserted_rows: staged
                .inserted_rows
                .iter()
                .map(|row| row.values.clone())
                .collect(),
            inserted_nulls: staged
                .inserted_rows
                .iter()
                .enumerate()
                .flat_map(|(row, values)| {
                    values
                        .explicit_nulls
                        .iter()
                        .map(move |&column| (row, column))
                })
                .collect(),
            deleted_rows: staged.deleted_rows.clone(),
        }
    }

    /// The value Save writes to a fetched cell: `None` when the cell is left alone.
    fn saved_cell(grid: &VirtualDataGrid, row: u64) -> Option<Option<String>> {
        saved_changes(grid).changes.get(&(row, 0)).cloned()
    }

    #[test]
    fn leaving_a_fetched_null_cell_untouched_stages_nothing() {
        let mut grid = grid_with_null_and_empty_cells();
        open_and_leave(&mut grid, 2, 0, None);
        assert_eq!(saved_cell(&grid, 2), None);
        assert!(!grid.changeset.is_dirty());
        assert!(!grid.step_staged_edits(false), "an undo step was recorded");
    }

    #[test]
    fn leaving_a_cell_staged_as_null_untouched_keeps_the_null() {
        let mut grid = grid_with_null_and_empty_cells();
        grid.stage(|changes| changes.set_cell(0, 0, Some(b"abc".to_vec()), None));
        open_and_leave(&mut grid, 0, 0, None);
        assert_eq!(saved_cell(&grid, 0), Some(None));
    }

    #[test]
    fn leaving_an_empty_cell_staged_as_null_untouched_keeps_the_null() {
        let mut grid = grid_with_null_and_empty_cells();
        grid.stage(|changes| changes.set_cell(1, 0, Some(Vec::new()), None));
        open_and_leave(&mut grid, 1, 0, None);
        assert_eq!(saved_cell(&grid, 1), Some(None));
    }

    #[test]
    fn leaving_an_unset_cell_of_a_new_row_untouched_keeps_the_default() {
        let mut grid = grid_with_null_and_empty_cells();
        grid.stage(|changes| changes.insert_row_at(3, vec![None]));
        open_and_leave(&mut grid, 3, 0, None);
        let saved = saved_changes(&grid);
        assert_eq!(saved.inserted_rows, vec![vec![None]]);
        assert!(saved.inserted_nulls.is_empty());
    }

    #[test]
    fn leaving_an_explicit_null_cell_of_a_new_row_untouched_keeps_the_null() {
        let mut grid = grid_with_null_and_empty_cells();
        grid.stage(|changes| {
            changes.insert_row_at(3, vec![None]);
            changes.inserted_rows[0].explicit_nulls.insert(0);
        });
        open_and_leave(&mut grid, 3, 0, None);
        let saved = saved_changes(&grid);
        assert_eq!(saved.inserted_rows, vec![vec![None]]);
        assert!(saved.inserted_nulls.contains(&(0, 0)));
    }

    #[test]
    fn text_typed_over_null_and_default_cells_is_staged() {
        let mut grid = grid_with_null_and_empty_cells();
        grid.stage(|changes| {
            changes.set_cell(0, 0, Some(b"abc".to_vec()), None);
            changes.set_cell(1, 0, Some(Vec::new()), None);
            changes.insert_row_at(3, vec![None]);
            changes.insert_row_at(4, vec![None]);
            changes.inserted_rows[1].explicit_nulls.insert(0);
        });
        for row in 0..5 {
            open_and_leave(&mut grid, row, 0, Some("typed"));
        }
        for row in 0..3 {
            assert_eq!(saved_cell(&grid, row), Some(Some("typed".into())));
        }
        let saved = saved_changes(&grid);
        assert_eq!(saved.inserted_rows, vec![vec![Some("typed".into())]; 2]);
        assert!(saved.inserted_nulls.is_empty());
    }

    #[test]
    fn clearing_a_non_null_cell_still_stages_an_empty_string() {
        let mut grid = grid_with_null_and_empty_cells();
        open_and_leave(&mut grid, 0, 0, Some(""));
        assert_eq!(saved_cell(&grid, 0), Some(Some(String::new())));
    }

    #[test]
    fn leaving_a_cell_staged_as_empty_untouched_keeps_the_empty_string() {
        let mut grid = grid_with_null_and_empty_cells();
        grid.stage(|changes| {
            changes.set_cell(2, 0, None, Some(String::new()));
            changes.insert_row_at(3, vec![Some(String::new())]);
        });
        open_and_leave(&mut grid, 2, 0, None);
        open_and_leave(&mut grid, 3, 0, None);
        assert_eq!(saved_cell(&grid, 2), Some(Some(String::new())));
        assert_eq!(
            saved_changes(&grid).inserted_rows,
            vec![vec![Some(String::new())]]
        );
    }

    #[test]
    fn saving_after_passing_over_null_and_default_cells_keeps_them() {
        db_wire::get_runtime().block_on(async {
            let driver = SqliteDriver::new_memory();
            for sql in [
                "CREATE TABLE items (id INTEGER PRIMARY KEY, note TEXT, kind TEXT DEFAULT 'std')",
                "INSERT INTO items VALUES (1, NULL, 'old')",
            ] {
                driver.execute_query(sql).await.unwrap();
            }
            let (pager, _, _) = driver
                .execute_query("SELECT id, note, kind FROM items")
                .await
                .unwrap();
            let mut grid = VirtualDataGrid::new(Some(pager.clone()), Theme::dark());
            // Tab through the fetched row, then through a new one, typing in one cell of each
            grid.stage(|changes| changes.insert_row_at(1, vec![None; 3]));
            open_and_leave(&mut grid, 0, 1, None);
            open_and_leave(&mut grid, 0, 2, Some("new"));
            open_and_leave(&mut grid, 1, 0, Some("2"));
            open_and_leave(&mut grid, 1, 1, None);
            open_and_leave(&mut grid, 1, 2, None);
            let sql = saved_changes(&grid)
                .plan_sql(
                    "items",
                    &pager,
                    &[0],
                    db_wire::sql::SqlDialect(DbDriverKind::Sqlite),
                )
                .unwrap();
            driver.apply_row_changes(&sql).await.unwrap();
            let (stored, _, _) = driver
                .execute_query("SELECT note, kind FROM items ORDER BY id")
                .await
                .unwrap();
            let rows: Vec<_> = (0..2)
                .map(|row| (stored.get_cell(row, 0), stored.get_cell(row, 1)))
                .collect();
            assert_eq!(
                rows,
                vec![(None, Some(b"new".to_vec())), (None, Some(b"std".to_vec()))]
            );
        });
    }
}
