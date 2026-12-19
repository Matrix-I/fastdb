use super::*;
use db_wire::{export::write_csv_field, sql::SqlDialect};
use std::io::{self, Write};
use ui_grid::{Changeset, GridSelection, RowRef};

const CLIPBOARD_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
pub(super) enum CopyFormat {
    Tsv,
    Csv,
    Sql,
}

impl CopyFormat {
    fn label(self) -> &'static str {
        match self {
            Self::Tsv => "TSV",
            Self::Csv => "CSV",
            Self::Sql => "SQL INSERT",
        }
    }
}

#[derive(Clone)]
pub(super) struct GridContextMenu {
    tab_id: u64,
    pager: Option<Arc<db_wire::QueryResultPager>>,
    position: Point<Pixels>,
    cell: Option<ui_grid::GridCoord>,
    revision: u64,
}

/// What a keyboard or text-view copy does with its result: the clipboard is written only on
/// success, and a failure surfaces as a footer message instead of copying wrong data.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CopyOutcome {
    Clipboard(String),
    Failed(String),
    Nothing,
}

const COPY_FAILED_PREFIX: &str = "Copy failed: ";

/// Whether the footer still shows the reason an earlier copy failed.
pub(super) fn is_copy_failure(footer_message: &Option<String>) -> bool {
    footer_message
        .as_deref()
        .is_some_and(|message| message.starts_with(COPY_FAILED_PREFIX))
}

/// Retires a "Copy failed" footer after a Copy or Cut key press in a text field wrote the
/// clipboard. `footer_before` is the footer before the key press: a failure the press itself
/// produced stays. Text counts as written when the clipboard text changed; re-copying the very
/// same text cannot be told apart from copying nothing, so that case keeps the notice.
pub(super) fn retire_stale_copy_failure(
    footer_message: &mut Option<String>,
    footer_before: &Option<String>,
    clipboard_before: Option<&str>,
    clipboard_after: Option<&str>,
) -> bool {
    let retire = is_copy_failure(footer_message)
        && footer_message == footer_before
        && clipboard_after.is_some()
        && clipboard_after != clipboard_before;
    if retire {
        *footer_message = None;
    }
    retire
}

/// Footer text for a context-menu copy that a newer copy overtook. The clipboard already holds
/// the newer copy's result, so only a failure reason that copy left in the footer must survive.
fn mark_superseded(footer_message: &mut Option<String>) {
    if is_copy_failure(footer_message) {
        return;
    }
    *footer_message = Some("Copy superseded by a newer request".into());
}

/// State a background context-menu copy sees when it finishes.
struct ContextCopy {
    request: u64,
    tab_request: u64,
    current_request: u64,
    result_unchanged: bool,
    rows: u64,
    format: CopyFormat,
}

/// Applies a finished background copy to the footer and returns the text to put on the
/// clipboard, if any. A copy overtaken on its tab is dropped silently.
fn finish_context_copy<E: std::fmt::Display>(
    footer_message: &mut Option<String>,
    copy: &ContextCopy,
    result: Result<String, E>,
) -> Option<String> {
    if copy.tab_request != copy.request {
        return None;
    }
    if copy.current_request != copy.request {
        mark_superseded(footer_message);
        return None;
    }
    if !copy.result_unchanged {
        *footer_message = Some("Copy cancelled: result changed".into());
        return None;
    }
    match result {
        Ok(text) => {
            *footer_message = Some(format!(
                "Copied {} row(s) as {}",
                copy.rows,
                copy.format.label()
            ));
            Some(text)
        }
        Err(error) => {
            *footer_message = Some(format!("{COPY_FAILED_PREFIX}{error}"));
            None
        }
    }
}

pub(super) fn copy_outcome<E: std::fmt::Display>(result: Result<Option<String>, E>) -> CopyOutcome {
    match result {
        Ok(Some(text)) => CopyOutcome::Clipboard(text),
        Ok(None) => CopyOutcome::Nothing,
        Err(error) => CopyOutcome::Failed(format!("{COPY_FAILED_PREFIX}{error}")),
    }
}

impl CopyOutcome {
    pub(super) fn apply(self, footer_message: &mut Option<String>, cx: &mut App) {
        if let Some(text) = self.update_footer(footer_message) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// Updates the footer for this outcome and returns the text to put on the clipboard.
    fn update_footer(self, footer_message: &mut Option<String>) -> Option<String> {
        match self {
            Self::Clipboard(text) => {
                // A successful copy retires an earlier failure notice; other messages stay.
                if is_copy_failure(footer_message) {
                    *footer_message = None;
                }
                Some(text)
            }
            Self::Failed(message) => {
                *footer_message = Some(message);
                None
            }
            Self::Nothing => None,
        }
    }
}

impl Workspace {
    /// Copies text from a panel button or shortcut: supersedes any background grid copy and
    /// retires a stale "Copy failed" footer on the active tab.
    pub(super) fn copy_text_to_clipboard(&mut self, text: String, cx: &mut Context<Self>) {
        self.clipboard_request_id += 1;
        match self.tabs.get_mut(self.active_tab) {
            Some(tab) => CopyOutcome::Clipboard(text).apply(&mut tab.export.message, cx),
            None => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        }
        cx.notify();
    }
}

impl GridContextMenu {
    fn matches_result(&self, tab: &TabState) -> bool {
        tab.id == self.tab_id
            && tab
                .current_result
                .grid
                .pager
                .as_ref()
                .zip(self.pager.as_ref())
                .is_some_and(|(current, original)| Arc::ptr_eq(current, original))
    }

    fn can_refresh(&self, tab: &TabState) -> bool {
        tab.id == self.tab_id && tab.table_name.is_some() && tab.active_subtab == TableSubTab::Data
    }
}

struct SelectionSnapshot {
    pager: Arc<db_wire::QueryResultPager>,
    changeset: Changeset,
    rows: std::ops::RangeInclusive<u64>,
    columns: Vec<usize>,
}

impl SelectionSnapshot {
    fn capture(grid: &VirtualDataGrid) -> Option<Self> {
        let (first, last, columns) = grid.selection_display_range()?;
        Some(Self {
            rows: first..=last,
            columns: grid.display_columns()[columns].to_vec(),
            pager: grid.pager.clone()?,
            changeset: grid.changeset.clone(),
        })
    }

    /// Cell texts of one grid row, staged edits and inserted rows included. As in
    /// `resolve_cell`, a staged edit wins over the stored cell and `None` is SQL NULL; unlike
    /// it, a fetched row on an unreadable page is an error.
    fn row_values(&self, row: u64, columns: &[usize]) -> anyhow::Result<Vec<Option<String>>> {
        match self.changeset.resolve_row(row) {
            RowRef::New(index) => Ok(columns
                .iter()
                .map(|&col| {
                    self.changeset
                        .inserted_rows
                        .get(index)
                        .and_then(|r| r.values.get(col).cloned().flatten())
                })
                .collect()),
            RowRef::Fetched(fetched) => Ok(self.pager.try_with_row(fetched, |cells| {
                columns
                    .iter()
                    .map(|&col| match self.changeset.edited_value(fetched, col) {
                        Some(edited) => edited.map(str::to_string),
                        None => cells
                            .cell(col)
                            .map(|bytes| String::from_utf8_lossy(bytes).into_owned()),
                    })
                    .collect()
            })?),
        }
    }

    fn serialize(
        &self,
        format: CopyFormat,
        dialect: SqlDialect,
        target: &str,
        limit: usize,
    ) -> anyhow::Result<String> {
        let mut output = ClipboardWriter {
            bytes: Vec::new(),
            limit,
        };
        for row in self.rows.clone() {
            let columns = if matches!(format, CopyFormat::Sql)
                && let ui_grid::RowRef::New(index) = self.changeset.resolve_row(row)
            {
                let inserted = &self.changeset.inserted_rows[index];
                std::borrow::Cow::Owned(
                    self.columns
                        .iter()
                        .copied()
                        .filter(|&column| {
                            inserted.values.get(column).is_some_and(Option::is_some)
                                || inserted.explicit_nulls.contains(&column)
                        })
                        .collect::<Vec<_>>(),
                )
            } else {
                std::borrow::Cow::Borrowed(self.columns.as_slice())
            };
            // Resolve the row before writing any of it, so an unreadable page fails the
            // copy instead of putting NULLs on the clipboard.
            let values = self.row_values(row, &columns)?;
            if columns.is_empty() {
                writeln!(output, "{}", dialect.default_insert(target)?)?;
                continue;
            }
            if matches!(format, CopyFormat::Sql) {
                write!(output, "INSERT INTO {target} (")?;
                for (index, &col) in columns.iter().enumerate() {
                    if index > 0 {
                        output.write_all(b", ")?;
                    }
                    write!(
                        output,
                        "{}",
                        dialect.quote_ident(&self.pager.columns[col].name)
                    )?;
                }
                output.write_all(b") VALUES (")?;
            }
            for (index, value) in values.iter().enumerate() {
                if index > 0 {
                    output.write_all(match format {
                        CopyFormat::Tsv => b"\t",
                        CopyFormat::Csv => b",",
                        CopyFormat::Sql => b", ",
                    })?;
                }
                match format {
                    CopyFormat::Tsv => {
                        output.write_all(value.as_deref().unwrap_or_default().as_bytes())?
                    }
                    CopyFormat::Csv => write_csv_field(
                        &mut output,
                        value.as_deref().unwrap_or_default().as_bytes(),
                    )?,
                    CopyFormat::Sql => write!(output, "{}", dialect.literal(value.as_deref()))?,
                }
            }
            match format {
                CopyFormat::Sql => output.write_all(b");\n")?,
                CopyFormat::Csv => output.write_all(b"\n")?,
                CopyFormat::Tsv if row < *self.rows.end() => output.write_all(b"\n")?,
                CopyFormat::Tsv => {}
            }
        }
        Ok(String::from_utf8(output.bytes)?)
    }
}

// A clipboard needs a complete in-memory string. Stop before growing it beyond
// the budget; never truncate CSV fields or SQL and never replace it on failure.
struct ClipboardWriter {
    bytes: Vec<u8>,
    limit: usize,
}
impl Write for ClipboardWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.limit.saturating_sub(self.bytes.len()) {
            return Err(io::Error::other(
                "selection exceeds the clipboard size limit; select fewer cells or use Export CSV / SQL",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Workspace {
    pub(super) fn open_grid_context_menu(
        &mut self,
        index: usize,
        cell: Option<ui_grid::GridCoord>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if cell.is_some() && !self.commit_cell_edit() {
            cx.notify();
            return;
        }
        let Some(tab) = self.tabs.get_mut(index) else {
            return;
        };
        let pager = tab.current_result.grid.pager.clone();
        if let Some(ui_grid::GridCoord { row, col }) = cell {
            let Some(pager) = pager.as_ref() else {
                return;
            };
            if row >= tab.current_result.grid.row_count() || col >= pager.columns.len() {
                return;
            }
            let selected = tab
                .current_result
                .grid
                .selection_display_range()
                .is_some_and(|(first, last, columns)| {
                    (first..=last).contains(&row)
                        && tab.current_result.grid.display_columns()[columns].contains(&col)
                });
            if !selected {
                tab.current_result.grid.selection = GridSelection::single(row, col);
            }
        }
        tab.editor_focused = false;
        self.input.is_filter_focused = false;
        self.input.is_fetch_size_focused = false;
        self.menus.nav_context_menu = None;
        self.menus.tab_context_menu = None;
        self.menus.column_menu = None;
        self.menus.grid_context_menu = Some(GridContextMenu {
            tab_id: tab.id,
            pager,
            position,
            cell,
            revision: tab.current_result.grid.changeset_revision(),
        });
        cx.notify();
    }

    pub(super) fn copy_grid_selection(
        &mut self,
        index: usize,
        format: CopyFormat,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.current_result.grid.editing_cell.is_some() {
            return;
        }
        let Some(snapshot) = SelectionSnapshot::capture(&tab.current_result.grid) else {
            return;
        };
        let dialect = SqlDialect(self.tab_provider(index));
        let target = super::export::sql_target(
            dialect,
            tab.schema_name.as_deref(),
            tab.table_name.as_deref(),
        );
        let tab_id = tab.id;
        let pager = snapshot.pager.clone();
        let rows = snapshot.rows.end() - snapshot.rows.start() + 1;
        self.clipboard_request_id += 1;
        let request = self.clipboard_request_id;
        self.tabs[index].clipboard_request_id = request;
        self.tabs[index].export.message = Some(format!("Copying selection as {}…", format.label()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { snapshot.serialize(format, dialect, &target, CLIPBOARD_LIMIT) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Some(tab) = this.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return;
                };
                let outcome = ContextCopy {
                    request,
                    tab_request: tab.clipboard_request_id,
                    current_request: this.clipboard_request_id,
                    result_unchanged: tab
                        .current_result
                        .grid
                        .pager
                        .as_ref()
                        .is_some_and(|p| Arc::ptr_eq(p, &pager)),
                    rows,
                    format,
                };
                if let Some(text) = finish_context_copy(&mut tab.export.message, &outcome, result) {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_grid_context_menu(
        &self,
        menu: GridContextMenu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let index = self.tabs.iter().position(|t| t.id == menu.tab_id);
        let enabled = index.is_some_and(|i| {
            let grid = &self.tabs[i].current_result.grid;
            grid.editing_cell.is_none()
                && grid.selection_display_range().is_some()
                && menu.matches_result(&self.tabs[i])
        });
        let theme = self.theme.clone();
        let mut panel = div()
            .id("grid-context-menu")
            .occlude()
            .flex()
            .flex_col()
            .w(px(200.0))
            .p_1()
            .rounded_md()
            .bg(theme.bg_surface)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menus.grid_context_menu = None;
                cx.notify();
            }));
        for (label, format) in [
            ("Copy (TSV)", CopyFormat::Tsv),
            ("Copy as CSV", CopyFormat::Csv),
            ("Copy as SQL INSERT", CopyFormat::Sql),
        ] {
            let mut item = div()
                .id(label)
                .h(px(26.0))
                .px_2()
                .rounded_sm()
                .text_size(px(12.0))
                .text_color(if enabled {
                    theme.text_primary
                } else {
                    theme.text_muted
                })
                .child(label);
            if enabled {
                let menu = menu.clone();
                item = item
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.bg_surface_selected))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menus.grid_context_menu = None;
                        if let Some(i) = this.tabs.iter().position(|tab| menu.matches_result(tab)) {
                            this.copy_grid_selection(i, format, cx);
                        }
                        cx.notify();
                    }));
            }
            panel = panel.child(item);
        }
        if enabled
            && index == Some(self.active_tab)
            && self.can_edit_active_rows()
            && let Some(cell) = menu.cell
        {
            let new_row = matches!(
                self.tabs[self.active_tab]
                    .current_result
                    .grid
                    .changeset
                    .resolve_row(cell.row),
                ui_grid::RowRef::New(_)
            );
            for (label, default) in [("Set SQL NULL", false), ("Use database default", true)] {
                if default && !new_row {
                    continue;
                }
                let menu = menu.clone();
                panel = panel.child(super::script_tools::tool(label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.menus.grid_context_menu = None;
                        if this.tabs.get(this.active_tab).is_some_and(|tab| {
                            menu.matches_result(tab)
                                && tab.current_result.grid.changeset_revision() == menu.revision
                        }) {
                            this.set_grid_empty_value(cell, default, cx);
                        }
                        cx.notify();
                    },
                )));
            }
        }
        if enabled
            && let Some(index) = index.filter(|&index| index == self.active_tab)
            && let Some(cell) = menu.cell
        {
            for (index, reference) in self
                .grid_references(index, cell)
                .into_iter()
                .take(8)
                .enumerate()
            {
                if reference.can_choose() && self.can_edit_active_rows() {
                    let picker_menu = menu.clone();
                    let picker_reference = reference.clone();
                    panel = panel.child(
                        div()
                            .id(("grid-key-lookup", index))
                            .px_2()
                            .py_1()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .cursor_pointer()
                            .child(format!("Choose key ({})", reference.name))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menus.grid_context_menu = None;
                                if this.tabs.get(this.active_tab).is_some_and(|tab| {
                                    picker_menu.matches_result(tab)
                                        && tab.current_result.grid.changeset_revision()
                                            == picker_menu.revision
                                }) {
                                    this.choose_grid_reference(cell, picker_reference.clone(), cx);
                                }
                                cx.notify();
                            })),
                    );
                }
                let menu = menu.clone();
                panel = panel.child(
                    div()
                        .id(("grid-reference", index))
                        .px_2()
                        .py_1()
                        .text_size(px(12.0))
                        .text_color(theme.text_primary)
                        .cursor_pointer()
                        .child(reference.label())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.menus.grid_context_menu = None;
                            if this.tabs.get(this.active_tab).is_some_and(|tab| {
                                menu.matches_result(tab)
                                    && tab.current_result.grid.changeset_revision() == menu.revision
                            }) {
                                this.open_grid_reference(cell, reference.clone(), cx);
                            }
                            cx.notify();
                        })),
                );
            }
        }
        if self
            .tabs
            .get(self.active_tab)
            .is_some_and(|tab| menu.can_refresh(tab))
        {
            let refresh_menu = menu.clone();
            panel = panel.child(super::script_tools::tool("Refresh").on_click(cx.listener(
                move |this, _, _, cx| {
                    this.menus.grid_context_menu = None;
                    if this
                        .tabs
                        .get(this.active_tab)
                        .is_some_and(|tab| refresh_menu.can_refresh(tab))
                    {
                        this.run_active_query(cx);
                    }
                    cx.notify();
                },
            )));
        }
        deferred(
            anchored()
                .position(menu.position)
                .snap_to_window()
                .child(panel),
        )
        .with_priority(1)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CLIPBOARD_LIMIT, ClipboardWriter, CopyFormat, CopyOutcome, SelectionSnapshot, copy_outcome,
        mark_superseded,
    };
    use db_wire::{ColumnMeta, DbDriverKind, QueryResultPager, sql::SqlDialect};
    use mem_engine::DataType;
    use std::{io::Write, sync::Arc};
    use ui_core::theme::Theme;
    use ui_grid::{GridCoord, GridSelection, VirtualDataGrid};

    #[test]
    fn copy_outcome_writes_text_only_when_the_copy_succeeded() {
        assert_eq!(
            copy_outcome(Ok::<_, String>(Some("a\tb".into()))),
            CopyOutcome::Clipboard("a\tb".into())
        );
        assert_eq!(
            copy_outcome(Ok::<Option<String>, String>(None)),
            CopyOutcome::Nothing
        );
    }

    #[test]
    fn copy_outcome_reports_a_failed_copy_without_clipboard_text() {
        assert_eq!(
            copy_outcome(Err::<Option<String>, _>("page 0 unreadable")),
            CopyOutcome::Failed("Copy failed: page 0 unreadable".into())
        );
    }

    #[test]
    fn superseded_copy_keeps_a_newer_copy_failure_in_the_footer() {
        let mut footer = Some("Copy failed: page 0 unreadable".to_string());
        mark_superseded(&mut footer);
        assert_eq!(footer.as_deref(), Some("Copy failed: page 0 unreadable"));
    }

    #[test]
    fn superseded_copy_replaces_any_other_footer_message() {
        for before in [None, Some("Copying selection as CSV…".to_string())] {
            let mut footer = before;
            mark_superseded(&mut footer);
            assert_eq!(
                footer.as_deref(),
                Some("Copy superseded by a newer request")
            );
        }
    }

    #[test]
    fn copy_outcome_clears_a_stale_copy_failure_on_success() {
        let mut footer = Some("Copy failed: page 0 unreadable".to_string());
        let text = CopyOutcome::Clipboard("a".into()).update_footer(&mut footer);
        assert_eq!(text.as_deref(), Some("a"));
        assert_eq!(footer, None);
    }

    fn context_copy(request: u64, current_request: u64) -> super::ContextCopy {
        super::ContextCopy {
            request,
            tab_request: request,
            current_request,
            result_unchanged: true,
            rows: 3,
            format: CopyFormat::Csv,
        }
    }

    #[test]
    fn superseded_context_copy_keeps_a_newer_copy_failure() {
        let mut footer = Some("Copy failed: page 0 unreadable".to_string());
        let text = super::finish_context_copy(
            &mut footer,
            &context_copy(1, 2),
            Ok::<_, String>("a".into()),
        );
        assert_eq!(text, None);
        assert_eq!(footer.as_deref(), Some("Copy failed: page 0 unreadable"));
    }

    #[test]
    fn superseded_context_copy_replaces_other_messages_and_writes_nothing() {
        let mut footer = Some("Copying selection as CSV…".to_string());
        let text = super::finish_context_copy(
            &mut footer,
            &context_copy(1, 2),
            Ok::<_, String>("a".into()),
        );
        assert_eq!(text, None);
        assert_eq!(
            footer.as_deref(),
            Some("Copy superseded by a newer request")
        );
    }

    #[test]
    fn current_context_copy_returns_text_and_reports_rows() {
        let mut footer = None;
        let text = super::finish_context_copy(
            &mut footer,
            &context_copy(2, 2),
            Ok::<_, String>("a".into()),
        );
        assert_eq!(text.as_deref(), Some("a"));
        assert_eq!(footer.as_deref(), Some("Copied 3 row(s) as CSV"));
    }

    #[test]
    fn current_context_copy_error_sets_the_failure_footer() {
        let mut footer = None;
        let text = super::finish_context_copy(&mut footer, &context_copy(2, 2), Err("boom"));
        assert_eq!(text, None);
        assert_eq!(footer.as_deref(), Some("Copy failed: boom"));
    }

    #[test]
    fn context_copy_for_another_tab_request_is_dropped_untouched() {
        let mut footer = Some("Exported 3 rows".to_string());
        let mut copy = context_copy(2, 2);
        copy.tab_request = 3;
        let text = super::finish_context_copy(&mut footer, &copy, Ok::<_, String>("a".into()));
        assert_eq!(text, None);
        assert_eq!(footer.as_deref(), Some("Exported 3 rows"));
    }

    #[test]
    fn context_copy_of_a_changed_result_is_cancelled() {
        let mut footer = None;
        let mut copy = context_copy(2, 2);
        copy.result_unchanged = false;
        let text = super::finish_context_copy(&mut footer, &copy, Ok::<_, String>("a".into()));
        assert_eq!(text, None);
        assert_eq!(footer.as_deref(), Some("Copy cancelled: result changed"));
    }

    #[test]
    fn text_copy_retires_a_stale_copy_failure() {
        use super::retire_stale_copy_failure;
        let failed = || Some("Copy failed: page 0 unreadable".to_string());
        // Clipboard text changed and the failure predates the key press: cleared.
        let mut footer = failed();
        assert!(retire_stale_copy_failure(
            &mut footer,
            &failed(),
            Some("old"),
            Some("SELECT 1")
        ));
        assert_eq!(footer, None);
        // Nothing was copied (clipboard untouched): the failure stays.
        let mut footer = failed();
        assert!(!retire_stale_copy_failure(
            &mut footer,
            &failed(),
            Some("old"),
            Some("old")
        ));
        assert_eq!(footer, failed());
        // The key press itself produced the failure: it stays.
        let mut footer = failed();
        assert!(!retire_stale_copy_failure(
            &mut footer,
            &None,
            Some("old"),
            Some("new")
        ));
        assert_eq!(footer, failed());
        // Other messages stay.
        let mut footer = Some("Exported 3 rows".to_string());
        let before = footer.clone();
        assert!(!retire_stale_copy_failure(
            &mut footer,
            &before,
            Some("old"),
            Some("new")
        ));
        assert_eq!(footer.as_deref(), Some("Exported 3 rows"));
    }

    #[test]
    fn is_copy_failure_matches_only_copy_failure_messages() {
        use super::is_copy_failure;
        assert!(is_copy_failure(&Some(
            "Copy failed: page 0 unreadable".into()
        )));
        assert!(!is_copy_failure(&Some("Exported 3 rows".into())));
        assert!(!is_copy_failure(&None));
    }

    #[test]
    fn copy_outcome_keeps_unrelated_footer_messages_on_success() {
        let mut footer = Some("Exported 3 rows".to_string());
        let text = CopyOutcome::Clipboard("a".into()).update_footer(&mut footer);
        assert_eq!(text.as_deref(), Some("a"));
        assert_eq!(footer.as_deref(), Some("Exported 3 rows"));
    }

    #[test]
    fn copy_outcome_failure_sets_the_footer_and_returns_no_text() {
        let mut footer = None;
        let text = CopyOutcome::Failed("Copy failed: x".into()).update_footer(&mut footer);
        assert_eq!(text, None);
        assert_eq!(footer.as_deref(), Some("Copy failed: x"));
    }

    #[test]
    fn grid_refresh_targets_only_the_active_table_data_tab() {
        use super::{GridContextMenu, TabState, TableSubTab};
        let mut tab = TabState::table(
            7,
            "main",
            "items",
            Theme::dark(),
            Arc::new(sql_intel::SchemaCache::new().unwrap()),
        );
        let menu = GridContextMenu {
            tab_id: 7,
            pager: None,
            position: Default::default(),
            cell: None,
            revision: 0,
        };

        assert!(menu.can_refresh(&tab));
        tab.id = 8;
        assert!(!menu.can_refresh(&tab));
        tab.id = 7;
        tab.active_subtab = TableSubTab::Properties;
        assert!(!menu.can_refresh(&tab));
        tab.active_subtab = TableSubTab::Data;
        tab.table_name = None;
        assert!(!menu.can_refresh(&tab));
    }

    fn grid() -> VirtualDataGrid {
        let pager = Arc::new(
            QueryResultPager::new(vec![
                ColumnMeta::new("excluded", DataType::Text),
                ColumnMeta::new("a\"`]", DataType::Text),
                ColumnMeta::new("nullable", DataType::Text),
            ])
            .unwrap(),
        );
        pager
            .append_row([
                Some("ignore"),
                Some("O'Reilly\\path,\"quoted\"\r\nTiếng Việt"),
                None,
            ])
            .unwrap();
        pager
            .append_row([Some("ignore too"), Some(""), Some("NULL")])
            .unwrap();
        let mut grid = VirtualDataGrid::new(Some(pager), Theme::dark());
        // A reversed range must copy in visual row/column order.
        grid.selection
            .set_range(GridCoord { row: 1, col: 2 }, GridCoord { row: 0, col: 1 });
        grid
    }

    #[test]
    fn csv_quotes_selected_values_without_headers_and_preserves_tsv_behavior() {
        let grid = grid();
        let snapshot = SelectionSnapshot::capture(&grid).unwrap();
        let dialect = SqlDialect(DbDriverKind::Postgres);
        assert_eq!(
            snapshot
                .serialize(CopyFormat::Csv, dialect, "unused", CLIPBOARD_LIMIT)
                .unwrap(),
            "\"O'Reilly\\path,\"\"quoted\"\"\r\nTiếng Việt\",\n,NULL\n"
        );
        assert_eq!(
            snapshot
                .serialize(CopyFormat::Tsv, dialect, "unused", CLIPBOARD_LIMIT)
                .unwrap(),
            grid.selection_text().unwrap().unwrap()
        );
    }

    #[test]
    fn sql_uses_selected_columns_and_provider_literals_and_identifiers() {
        let snapshot = SelectionSnapshot::capture(&grid()).unwrap();
        for provider in [
            DbDriverKind::Postgres,
            DbDriverKind::MySql,
            DbDriverKind::MariaDb,
            DbDriverKind::Sqlite,
            DbDriverKind::SqlServer,
            DbDriverKind::Oracle,
            DbDriverKind::Db2,
        ] {
            let dialect = SqlDialect(provider);
            let target = dialect.qualified_table("sch\"`", "order\"`]");
            let sql = snapshot
                .serialize(CopyFormat::Sql, dialect, &target, CLIPBOARD_LIMIT)
                .unwrap();
            assert_eq!(sql.matches("INSERT INTO").count(), 2);
            assert!(!sql.contains("excluded"));
            assert!(sql.contains(", NULL);\n"));
            assert!(sql.ends_with(if provider == DbDriverKind::SqlServer {
                "VALUES (N'', N'NULL');\n"
            } else {
                "VALUES ('', 'NULL');\n"
            }));
            match provider {
                DbDriverKind::MySql | DbDriverKind::MariaDb => {
                    assert!(sql.starts_with("INSERT INTO `sch\"```"));
                    assert!(sql.contains("VALUES (CONVERT(X'4f275265696c6c795c70617468"));
                }
                DbDriverKind::SqlServer => {
                    assert!(sql.contains("([a\"`]]], [nullable]) VALUES (N'O''Reilly\\path"))
                }
                DbDriverKind::Postgres => {
                    assert!(sql.contains("(\"a\"\"`]\", \"nullable\") VALUES (E'O''Reilly\\\\path"))
                }
                _ => assert!(sql.contains("(\"a\"\"`]\", \"nullable\") VALUES ('O''Reilly\\path")),
            }
        }
    }

    /// Copied INSERTs must run as a script on the provider they came from and store the copied
    /// text, whatever the server's backslash settings are.
    #[test]
    fn sql_copies_backslash_values_that_read_the_same_in_every_server_mode() {
        let pager = Arc::new(
            QueryResultPager::new(vec![
                ColumnMeta::new("v", DataType::Text),
                ColumnMeta::new("w", DataType::Text),
            ])
            .unwrap(),
        );
        pager.append_row([Some("C:\\"), Some("a\\'b")]).unwrap();
        pager.append_row([Some("O'Reilly é"), None]).unwrap();
        let mut grid = VirtualDataGrid::new(Some(pager), Theme::dark());
        grid.selection
            .set_range(GridCoord { row: 0, col: 0 }, GridCoord { row: 1, col: 1 });
        let snapshot = SelectionSnapshot::capture(&grid).unwrap();
        let mysql_values = "(CONVERT(X'433a5c' USING utf8mb4), CONVERT(X'615c2762' USING utf8mb4))";
        for (provider, first_values) in [
            (DbDriverKind::MySql, mysql_values),
            (DbDriverKind::MariaDb, mysql_values),
            (DbDriverKind::Postgres, "(E'C:\\\\', E'a\\\\''b')"),
            (DbDriverKind::Sqlite, "('C:\\', 'a\\''b')"),
        ] {
            let dialect = SqlDialect(provider);
            let insert = format!(
                "INSERT INTO t ({}, {}) VALUES ",
                dialect.quote_ident("v"),
                dialect.quote_ident("w")
            );
            let sql = snapshot
                .serialize(CopyFormat::Sql, SqlDialect(provider), "t", CLIPBOARD_LIMIT)
                .unwrap();
            assert_eq!(
                sql,
                format!("{insert}{first_values};\n{insert}('O''Reilly é', NULL);\n"),
                "{provider:?}"
            );
            let statements = super::super::sql_script::split_for_provider(&sql, provider)
                .unwrap_or_else(|error| panic!("{provider:?}: {error}"));
            assert_eq!(statements.len(), 2, "{provider:?}: {statements:?}");
        }
    }

    #[test]
    fn snapshot_includes_staged_edits_insertions_and_nulls_and_ignores_later_changes() {
        let mut grid = grid();
        grid.changeset.set_cell(0, 1, None, Some("edited".into()));
        grid.changeset.set_cell(1, 2, None, None);
        grid.changeset.insert_row_at(
            1,
            vec![
                Some("skip".into()),
                Some("inserted".into()),
                Some("new".into()),
            ],
        );
        grid.selection
            .set_range(GridCoord { row: 0, col: 1 }, GridCoord { row: 2, col: 2 });
        let snapshot = SelectionSnapshot::capture(&grid).unwrap();
        grid.changeset.clear();
        grid.pager
            .as_ref()
            .unwrap()
            .append_row([Some("later"), Some("later"), Some("later")])
            .unwrap();
        assert_eq!(
            snapshot
                .serialize(
                    CopyFormat::Csv,
                    SqlDialect(DbDriverKind::Postgres),
                    "unused",
                    CLIPBOARD_LIMIT
                )
                .unwrap(),
            "edited,\ninserted,new\n,\n"
        );
    }

    #[test]
    fn empty_and_stale_ranges_are_rejected_and_endpoints_are_clamped() {
        let mut grid = grid();
        grid.selection.clear();
        assert!(SelectionSnapshot::capture(&grid).is_none());
        grid.selection = GridSelection::single(u64::MAX, usize::MAX);
        assert!(SelectionSnapshot::capture(&grid).is_none());
        grid.selection.set_range(
            GridCoord { row: 0, col: 1 },
            GridCoord {
                row: u64::MAX,
                col: usize::MAX,
            },
        );
        assert!(SelectionSnapshot::capture(&grid).is_none());
        grid.selection.focus.as_mut().unwrap().col = 2;
        let snapshot = SelectionSnapshot::capture(&grid).unwrap();
        assert_eq!(snapshot.rows, 0..=1);
        assert_eq!(snapshot.columns, [1, 2]);
        grid.set_pager(Arc::new(QueryResultPager::new(vec![]).unwrap()));
        grid.selection = GridSelection::single(0, 0);
        assert!(SelectionSnapshot::capture(&grid).is_none());
    }

    #[test]
    fn clipboard_budget_fails_atomically_instead_of_truncating_output() {
        let snapshot = SelectionSnapshot::capture(&grid()).unwrap();
        for format in [CopyFormat::Csv, CopyFormat::Sql, CopyFormat::Tsv] {
            assert!(
                snapshot
                    .serialize(format, SqlDialect(DbDriverKind::Postgres), "\"t\"", 5)
                    .unwrap_err()
                    .to_string()
                    .contains("size limit")
            );
        }
        let mut writer = ClipboardWriter {
            bytes: Vec::new(),
            limit: 3,
        };
        writer.write_all(b"abc").unwrap();
        assert!(writer.write_all(b"d").is_err());
        assert_eq!(writer.bytes, b"abc");
    }

    #[test]
    fn copy_fails_on_an_unreadable_spilled_page_instead_of_copying_nulls() {
        let pager = Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("text", DataType::Text)])
                .unwrap()
                .with_max_resident_pages(2),
        );
        // About 1 KiB per row seals several 64 KiB pages, so page 0 spills.
        for row in 0..400u64 {
            pager
                .append_row([Some(format!("r{row:04}{}", "x".repeat(1000)))])
                .unwrap();
        }
        pager.break_spill_file_for_test().unwrap();
        let mut grid = VirtualDataGrid::new(Some(pager), Theme::dark());
        grid.selection
            .set_range(GridCoord { row: 0, col: 0 }, GridCoord { row: 1, col: 0 });
        let snapshot = SelectionSnapshot::capture(&grid).unwrap();
        for format in [CopyFormat::Tsv, CopyFormat::Csv, CopyFormat::Sql] {
            let error = snapshot
                .serialize(
                    format,
                    SqlDialect(DbDriverKind::Postgres),
                    "\"t\"",
                    CLIPBOARD_LIMIT,
                )
                .unwrap_err();
            assert!(
                format!("{error:#}").contains("row 0"),
                "{format:?}: {error:#}"
            );
        }
    }

    #[test]
    fn selection_text_fails_on_an_unreadable_spilled_page_instead_of_copying_empty_cells() {
        let pager = Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("text", DataType::Text)])
                .unwrap()
                .with_max_resident_pages(2),
        );
        // About 1 KiB per row seals several 64 KiB pages, so page 0 spills.
        for row in 0..400u64 {
            pager
                .append_row([Some(format!("r{row:04}{}", "x".repeat(1000)))])
                .unwrap();
        }
        pager.break_spill_file_for_test().unwrap();
        let mut grid = VirtualDataGrid::new(Some(pager), Theme::dark());
        grid.selection
            .set_range(GridCoord { row: 0, col: 0 }, GridCoord { row: 1, col: 0 });
        // Cmd/Ctrl+C and Edit > Copy write this text to the clipboard.
        let error = grid
            .selection_text()
            .expect_err("rows of an unreadable page were copied as empty text");
        assert!(
            error.contains("page"),
            "error names the failed read: {error}"
        );
    }

    #[test]
    fn sqlite_selected_insert_replays_null_empty_and_unicode_text() {
        use db_wire::{ConnectionConfig, DatabaseDriver, SqliteDriver};
        let dir = tempfile::tempdir().unwrap();
        let driver = SqliteDriver::new(ConnectionConfig {
            driver: DbDriverKind::Sqlite,
            database: dir.path().join("clipboard.sqlite").to_string_lossy().into(),
            ..Default::default()
        })
        .unwrap();
        let sql = SelectionSnapshot::capture(&grid())
            .unwrap()
            .serialize(
                CopyFormat::Sql,
                SqlDialect(DbDriverKind::Sqlite),
                "\"copy_target\"",
                CLIPBOARD_LIMIT,
            )
            .unwrap();
        db_wire::get_runtime().block_on(async {
            driver
                .execute_query("CREATE TABLE copy_target (\"a\"\"`]\" TEXT, nullable TEXT)")
                .await
                .unwrap();
            // The fixture contains a newline, but no semicolon inside a value.
            for statement in sql.split(';').filter(|s| !s.trim().is_empty()) {
                driver.execute_query(statement).await.unwrap();
            }
            let (pager, count, _) = driver
                .execute_query("SELECT * FROM copy_target ORDER BY rowid")
                .await
                .unwrap();
            assert_eq!(count, 2);
            assert_eq!(
                pager.get_cell(0, 0).unwrap().as_slice(),
                b"O'Reilly\\path,\"quoted\"\r\nTi\xe1\xba\xbfng Vi\xe1\xbb\x87t"
            );
            assert!(pager.get_cell(0, 1).is_none());
            assert_eq!(pager.get_cell(1, 0).unwrap().as_slice(), b"");
            assert_eq!(pager.get_cell(1, 1).unwrap().as_slice(), b"NULL");
        });
    }
}
