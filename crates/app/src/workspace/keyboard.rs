use ui_core::history::UndoKey;

use super::script_lines::LineCommand;
use super::script_menu::{ScriptCommand, ScriptMenu};
use super::*;

fn clear_navigator_selection_on_escape(
    navigator: &mut super::connection_state::NavigatorState,
    key: &Keystroke,
) -> bool {
    if key.key != "escape" || navigator.selected_relations.is_empty() {
        return false;
    }
    navigator.select_relation(None);
    true
}

/// An open script menu takes every key; only Escape does something, closing it
fn script_menu_key(menu: &mut Option<ScriptMenu>, key: &Keystroke) -> bool {
    if menu.is_none() {
        return false;
    }
    if key.key == "escape" {
        *menu = None;
    }
    true
}

fn is_record_tab(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "tab" && !event.keystroke.modifiers.modified() && !event.is_held
}

fn closes_record_view(compact: bool, event: &KeyDownEvent) -> bool {
    if compact {
        is_record_tab(event)
    } else {
        event.keystroke.key == "escape"
    }
}

fn opens_record_view(tab: &TabState, event: &KeyDownEvent) -> bool {
    is_record_tab(event)
        && tab.table_name.is_some()
        && tab.active_subtab == TableSubTab::Data
        && tab.view_mode == DataViewMode::Grid
        && tab
            .current_result
            .grid
            .selection
            .focus
            .is_some_and(|cell| cell.row < tab.current_result.grid.row_count())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogKeyTarget {
    ObjectBrowser,
    DefinitionSearch,
    ObjectSearch,
    SchemaAction,
    Import,
    Parameters,
    Snippets,
    ScriptSearch,
    ResultSearch,
}

#[derive(Clone, Copy)]
struct DialogKeys {
    object_browser: bool,
    definition_search: bool,
    object_search: bool,
    schema_action: bool,
    import: bool,
    parameters: bool,
    snippets: bool,
    script_search: bool,
    result_search: bool,
}

impl DialogKeys {
    fn target(self, blocked: bool) -> Option<DialogKeyTarget> {
        use DialogKeyTarget::*;

        [
            (ObjectBrowser, self.object_browser),
            (DefinitionSearch, self.definition_search),
            (ObjectSearch, self.object_search),
            (SchemaAction, self.schema_action),
            (Import, self.import),
            (Parameters, self.parameters),
            (Snippets, self.snippets),
            (ScriptSearch, self.script_search),
            (ResultSearch, self.result_search),
        ]
        .into_iter()
        .find_map(|(target, open)| (open && (!blocked || target == ScriptSearch)).then_some(target))
    }
}

/// Copy or cut shortcut; the key compares case-insensitively like the handlers do.
fn is_copy_or_cut_key(keystroke: &Keystroke) -> bool {
    (keystroke.modifiers.platform || keystroke.modifiers.control)
        && (keystroke.key.eq_ignore_ascii_case("c") || keystroke.key.eq_ignore_ascii_case("x"))
}

/// Shortcuts of the focused SQL editor that run a script command instead of editing text
fn editor_shortcut(key: &Keystroke) -> Option<ScriptCommand> {
    let modifiers = &key.modifiers;
    // Alt combined with Ctrl types characters on some layouts
    if !(modifiers.platform || modifiers.control) || modifiers.alt {
        return None;
    }
    if key.key == "/" {
        Some(ScriptCommand::Lines(LineCommand::Comment))
    } else if key.key.eq_ignore_ascii_case("f") && !modifiers.shift {
        Some(ScriptCommand::FindReplace)
    } else {
        None
    }
}

impl Workspace {
    /// Handles every key press for the window: app shortcuts, the connection form,
    /// the filter bar and the SQL editor
    pub(super) fn handle_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let copy_key = is_copy_or_cut_key(&event.keystroke);
        if copy_key {
            // A newer clipboard action supersedes any background grid copy.
            self.clipboard_request_id += 1;
        }
        // Only read the system clipboard when a failure notice could be retired.
        let stale_failure = copy_key
            .then(|| {
                let footer = self.tabs.get(self.active_tab)?.export.message.clone();
                grid_clipboard::is_copy_failure(&footer).then(|| {
                    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
                    (footer, clipboard)
                })
            })
            .flatten();
        let before = self
            .tabs
            .get(self.active_tab)
            .map(|t| (t.id, t.editor.buffer.revision()));
        self.handle_workspace_key_down(event, cx);
        if let Some((footer_before, clipboard_before)) = stale_failure {
            let clipboard_after = cx.read_from_clipboard().and_then(|item| item.text());
            if let Some(tab) = self.tabs.get_mut(self.active_tab)
                && grid_clipboard::retire_stale_copy_failure(
                    &mut tab.export.message,
                    &footer_before,
                    clipboard_before.as_deref(),
                    clipboard_after.as_deref(),
                )
            {
                cx.notify();
            }
        }
        if let Some((id, revision)) = before
            && let Some(tab) = self.tabs.iter().find(|t| t.id == id)
            && tab.is_script()
            && tab.editor.buffer.revision() != revision
        {
            self.schedule_autosave(id, tab.editor.buffer.revision(), cx);
        }
    }
    fn handle_workspace_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if self.value_editor.is_some() {
            self.value_editor_key(&event.keystroke, cx);
            return;
        }
        // Intercept Cmd+Q (macOS) / Ctrl+Q (Linux/Windows) unconditionally to close the app
        if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.key.eq_ignore_ascii_case("q")
        {
            self.filter_builder = None;
            self.params_modal = None;
            self.snippet_modal = None;
            self.script_search = None;
            self.close_result_search();
            self.request_quit(cx);
            return;
        }

        if self.transaction_log.is_some() {
            self.transaction_log_key(&event.keystroke, cx);
            return;
        }

        // Toggle Theme shortcut: Cmd+Shift+T / Ctrl+Shift+T
        if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.modifiers.shift
            && event.keystroke.key.eq_ignore_ascii_case("t")
        {
            self.toggle_theme(cx);
            return;
        }

        // Editor Zoom shortcuts: Cmd+= / Cmd+- / Cmd+0
        if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && matches!(event.keystroke.key.as_str(), "=" | "+")
        {
            self.zoom_in_editor(cx);
            return;
        }
        if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.key == "-"
        {
            self.zoom_out_editor(cx);
            return;
        }
        if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.key == "0"
        {
            self.reset_editor_zoom(cx);
            return;
        }

        if self.session_monitor.is_none()
            && self.drop_object_modal.is_some()
            && !self.updates.read(cx).is_open()
        {
            self.drop_object_key(&event.keystroke, cx);
            return;
        }
        if self.native_backup_modal.is_some() && !self.updates.read(cx).is_open() {
            self.native_backup_key(&event.keystroke, cx);
            return;
        }
        if self.administration.is_some() {
            if self.updates.read(cx).is_open() {
                if event.keystroke.key == "escape" {
                    self.updates.update(cx, |updates, cx| updates.dismiss(cx));
                }
            } else {
                self.administration_key(&event.keystroke, cx);
            }
            return;
        }
        // Before the text handlers: Escape closes the popup and keeps the editor's selection
        if script_menu_key(&mut self.menus.script_menu, &event.keystroke) {
            if self.menus.script_menu.is_none() {
                cx.notify();
            }
            return;
        }
        if self.navigator_filter_key(&event.keystroke, cx) {
            return;
        }

        if self.show_about_dialog {
            if self
                .column_pending
                .as_ref()
                .is_some_and(|p| !p.awaiting_save)
            {
                if event.keystroke.key == "escape" {
                    self.column_pending = None;
                    cx.notify();
                }
                return;
            }

            if event.keystroke.key == "escape"
                || ((event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                    && event.keystroke.key.eq_ignore_ascii_case("w"))
            {
                self.show_about_dialog = false;
                cx.notify();
            }
            return;
        }

        if self.session_monitor.is_some() {
            if self.updates.read(cx).is_open() {
                if event.keystroke.key == "escape" {
                    self.updates.update(cx, |updates, cx| updates.dismiss(cx));
                }
            } else if self
                .column_pending
                .as_ref()
                .is_some_and(|pending| !pending.awaiting_save)
            {
                if event.keystroke.key == "escape" {
                    self.column_pending = None;
                    cx.notify();
                }
            } else {
                self.session_monitor_key(&event.keystroke, cx);
            }
            return;
        }
        if self.route_dialog_key(&event.keystroke, cx) {
            return;
        }
        if self.filter_builder.is_some() {
            if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                && event.keystroke.key == "w"
            {
                self.filter_builder = None;
                cx.notify();
                return;
            }
            if self.handle_filter_builder_key(event, cx) {
                return;
            }
        }
        if event.keystroke.key == "escape"
            && !self.updates.read(cx).is_open()
            && self.menus.grid_context_menu.is_none()
            && self.menus.column_menu.is_none()
            && self.menus.nav_context_menu.is_none()
            && self.cancel_focused_text_selection()
        {
            self.input.cursor_visible = true;
            cx.notify();
            return;
        }

        if event.keystroke.key == "escape"
            && self.menus.grid_context_menu.is_none()
            && self.menus.column_menu.is_none()
            && self.menus.nav_context_menu.is_none()
            && self.layout.focus_data
            && !self.tabs.get(self.active_tab).is_some_and(|tab| {
                tab.active_subtab == TableSubTab::Data
                    && tab.record_view.as_ref().is_some_and(|view| view.compact)
            })
            && !self.form.show_connection_modal
            && self.script_action.is_none()
            && self.script_chooser.is_none()
            && !self.updates.read(cx).is_open()
        {
            self.layout.focus_data = false;
            cx.notify();
            return;
        }
        if self.script_action.is_some() {
            self.handle_script_action_key(&event.keystroke, cx);
            return;
        }

        // Intercept Cmd+W (macOS) / Ctrl+W (Linux/Windows) to close active tab
        if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.key.eq_ignore_ascii_case("w")
        {
            if self.form.show_connection_modal {
                self.form.invalidate();
                self.form.show_connection_modal = false;
                self.form.field_anchor = None;
            } else if !self.tabs.is_empty() {
                self.close_tab(self.active_tab, cx);
            }
            cx.notify();
            return;
        }

        if self.updates.read(cx).is_open() {
            if event.keystroke.key == "escape" {
                self.updates.update(cx, |updates, cx| updates.dismiss(cx));
            }
            return;
        }

        if self.script_chooser.is_some() {
            self.handle_script_chooser_key(&event.keystroke, cx);
            return;
        }

        if !self.form.show_connection_modal
            && self.column_pending.is_none()
            && self.menus.grid_context_menu.is_none()
            && self.menus.column_menu.is_none()
            && self.menus.nav_context_menu.is_none()
            && self.menus.tx_menu.is_none()
            && clear_navigator_selection_on_escape(
                self.connections.navigator_mut(),
                &event.keystroke,
            )
        {
            cx.notify();
        }

        if !self.form.show_connection_modal
            && self.menus.grid_context_menu.is_none()
            && self.menus.column_menu.is_none()
            && self.menus.nav_context_menu.is_none()
            && (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && let Some(factor) = super::diagram_model::zoom_shortcut(&event.keystroke.key)
            && let Some(tab) = self.tabs.get_mut(self.active_tab)
            && tab.active_subtab == TableSubTab::Diagram
        {
            tab.diagram.zoom_to(if factor == 0.0 {
                1.0
            } else {
                tab.diagram.zoom * factor
            });
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if !self.form.show_connection_modal
            && self.column_pending.is_none()
            && !event.keystroke.modifiers.platform
            && !event.keystroke.modifiers.control
            && matches!(event.keystroke.key.as_str(), "enter" | "return")
            && let Some((owner, schema, table, column)) = self.column_pick.take()
        {
            self.open_column(owner, schema, table, column, cx);
            return;
        }
        if !self.form.show_connection_modal
            && self.column_pending.is_none()
            && self.menus.grid_context_menu.is_none()
            && self.menus.column_menu.is_none()
            && self.menus.nav_context_menu.is_none()
            && self.handle_column_key(event, cx)
        {
            return;
        }
        if self.column_pending.is_some() {
            return;
        }
        // Cmd+] (macOS) / Ctrl+] opens a new SQL script, as in DBeaver
        if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.key == "]"
            && !self.form.show_connection_modal
        {
            self.open_sql_script(None, cx);
            cx.notify();
            return;
        }

        if self.menus.grid_context_menu.is_some() {
            if event.keystroke.key == "escape" {
                self.menus.grid_context_menu = None;
                cx.notify();
            }
            return;
        }

        if self.menus.tx_menu.is_some() {
            if event.keystroke.key == "escape" {
                self.menus.tx_menu = None;
                cx.notify();
            }
            return;
        }

        if self.menus.column_menu.is_some() {
            if event.keystroke.key == "escape" {
                self.menus.column_menu = None;
                cx.notify();
            }
            return;
        }

        if self.menus.nav_context_menu.is_some() {
            if event.keystroke.key == "escape" {
                self.menus.nav_context_menu = None;
                cx.notify();
            }
            return;
        }

        if self.form.show_connection_modal {
            if event.keystroke.key == "escape" {
                self.form.invalidate();
                self.form.show_connection_modal = false;
                self.form.field_anchor = None;
                cx.notify();
                return;
            }
            if self.form.choosing_provider {
                if event.keystroke.key == "enter" || event.keystroke.key == "return" {
                    self.form.show_configuration();
                    cx.notify();
                }
                return;
            }
            if event.keystroke.key == "enter" || event.keystroke.key == "return" {
                self.connect_to_database(cx);
                return;
            }
            if event.keystroke.key == "tab" {
                self.form.field_anchor = None;
                self.form.field_cursor = usize::MAX;
                self.input.cursor_visible = true;
                self.form
                    .cycle_settings_field(event.keystroke.modifiers.shift);
                cx.notify();
                return;
            }
            if let Some(field) = self.form.active_field {
                if matches!(
                    field,
                    FormField::SshSecret | FormField::ClientArchivePassword
                ) && (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                    && (event.keystroke.key.eq_ignore_ascii_case("c")
                        || event.keystroke.key.eq_ignore_ascii_case("x"))
                {
                    return;
                }
                let mut caret = self.form.field_cursor;
                let mut anchor = self.form.field_anchor;
                let mut history = self.form.form_history.remove(&field).unwrap_or_default();
                let text = self.field_value_mut(field);
                let before = text.clone();
                let input = LineInput {
                    text,
                    caret: &mut caret,
                    anchor: &mut anchor,
                    digits_only: matches!(
                        field,
                        FormField::Port | FormField::SshPort | FormField::ConnectTimeout
                    ),
                    history: &mut history,
                };
                let consumed = handle_line_key(input, &event.keystroke, cx);
                self.form.form_history.insert(field, history);
                if consumed {
                    if *self.field_value_mut(field) != before {
                        self.form.test_result = None;
                        self.form.invalidate();
                    }
                    self.form.field_cursor = caret;
                    self.form.field_anchor = anchor;
                    self.input.cursor_visible = true;
                    cx.notify();
                }
            }
        } else if self
            .tabs
            .get(self.active_tab)
            .is_some_and(TabState::cell_edit_holds_keyboard)
        {
            self.handle_cell_edit_key(event, cx);
        } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.key.eq_ignore_ascii_case("s")
        {
            self.save_pending_edits(cx);
            cx.notify();
        } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && (event.keystroke.key == "enter" || event.keystroke.key == "return")
        {
            if event.keystroke.modifiers.shift {
                self.run_script(cx);
            } else {
                self.run_active_query(cx);
            }
        } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
            && event.keystroke.modifiers.shift
            && event.keystroke.key.eq_ignore_ascii_case("f")
        {
            self.format_script(cx);
        } else if self.handle_ddl_key(&event.keystroke, cx) {
            cx.notify();
        } else if !self.tabs.is_empty() {
            let quote = if matches!(
                self.tab_provider(self.active_tab),
                DbDriverKind::MySql | DbDriverKind::MariaDb
            ) {
                '`'
            } else {
                '"'
            };
            let tab = &mut self.tabs[self.active_tab];
            if self.input.is_fetch_size_focused {
                if event.keystroke.key == "escape" {
                    tab.current_result.fetch.size_text = tab.current_result.fetch.size.to_string();
                    self.input.is_fetch_size_focused = false;
                    self.input.fetch_size_anchor = None;
                    cx.notify();
                } else if event.keystroke.key == "enter" || event.keystroke.key == "return" {
                    // Like DBeaver, a new fetch size re-reads the result from the first row
                    self.run_active_query(cx);
                } else {
                    let input = LineInput {
                        text: &mut tab.current_result.fetch.size_text,
                        caret: &mut self.input.fetch_size_cursor,
                        anchor: &mut self.input.fetch_size_anchor,
                        digits_only: true,
                        history: &mut tab.current_result.fetch.size_history,
                    };
                    if handle_line_key(input, &event.keystroke, cx) {
                        self.input.cursor_visible = true;
                        cx.notify();
                    }
                }
            } else if self.input.is_filter_focused {
                if self.handle_filter_suggest_key(&event.keystroke) {
                    cx.notify();
                } else if event.keystroke.key == "escape" {
                    self.input.is_filter_focused = false;
                    self.input.filter_anchor = None;
                    cx.notify();
                } else if event.keystroke.key == "enter" || event.keystroke.key == "return" {
                    self.run_active_query(cx);
                } else if event.keystroke.modifiers.control && event.keystroke.key == "space" {
                    self.refresh_filter_suggest(true);
                    cx.notify();
                } else {
                    let tab = &mut self.tabs[self.active_tab];
                    let before = tab.filter_sql.clone();
                    let input = LineInput {
                        text: &mut tab.filter_sql,
                        caret: &mut self.input.filter_cursor,
                        anchor: &mut self.input.filter_anchor,
                        digits_only: false,
                        history: &mut tab.filter_history,
                    };
                    if handle_line_key(input, &event.keystroke, cx) {
                        // Only typing opens the list; moving the caret just closes it
                        if self.tabs[self.active_tab].filter_sql != before {
                            self.refresh_filter_suggest(false);
                        } else {
                            self.input.filter_suggest = None;
                        }
                        self.input.cursor_visible = true;
                        cx.notify();
                    }
                }
            } else if tab.is_script() && tab.editor_focused {
                if tab.file_busy {
                    return;
                }
                match editor_shortcut(&event.keystroke) {
                    Some(ScriptCommand::FindReplace) => {
                        self.open_script_search(cx);
                        return;
                    }
                    Some(ScriptCommand::Lines(command)) => {
                        self.edit_script_lines(command, cx);
                        return;
                    }
                    _ => {}
                }
                tab.editor.identifier_quote = quote;
                if !tab.editor.handle_input_key(&event.keystroke, cx) {
                    return;
                }
                self.input.cursor_visible = true;
                cx.notify();
            } else if let Some(view) = &tab.record_view {
                // Only the editable preview routes undo and redo to the hidden grid.
                if closes_record_view(view.compact, event) {
                    tab.leave_record_view();
                    cx.notify();
                } else if view.compact
                    && let Some(undo_key) = UndoKey::from_keystroke(&event.keystroke)
                {
                    self.step_pending_edits(undo_key == UndoKey::Redo);
                    cx.notify();
                } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                    && event.keystroke.key.eq_ignore_ascii_case("c")
                    && let Some(text) = tab.record_text()
                {
                    self.copy_text_to_clipboard(text, cx);
                }
            } else if opens_record_view(tab, event) {
                let tab_id = tab.id;
                self.open_compact_record_view(tab_id, cx);
                cx.stop_propagation();
            } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                && event.keystroke.key.eq_ignore_ascii_case("v")
            {
                self.paste_grid_cells(cx);
            } else if (event.keystroke.modifiers.platform || event.keystroke.modifiers.control)
                && event.keystroke.key.eq_ignore_ascii_case("c")
            {
                // Clipboard untouched and footer says why when a spilled page is unreadable
                copy_outcome(tab.current_result.grid.selection_text())
                    .apply(&mut tab.export.message, cx);
                cx.notify();
            } else if let Some(undo_key) = UndoKey::from_keystroke(&event.keystroke) {
                let redo = undo_key == UndoKey::Redo;
                if tab.active_subtab == TableSubTab::Data {
                    self.step_pending_edits(redo);
                }
                cx.notify();
            }
        }
    }

    fn route_dialog_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        let dialogs = DialogKeys {
            object_browser: self.object_browser.is_some(),
            definition_search: self.definition_search.is_some(),
            object_search: self.object_search.is_some(),
            schema_action: self.schema_action_modal.is_some(),
            import: self.import_modal.is_some(),
            parameters: self.params_modal.is_some(),
            snippets: self.snippet_modal.is_some(),
            script_search: self.script_search.is_some(),
            result_search: self.result_search.is_some(),
        };
        let blocked = self.column_pending.is_some() || self.updates.read(cx).is_open();
        let Some(target) = dialogs.target(blocked) else {
            return false;
        };
        match target {
            DialogKeyTarget::ObjectBrowser => {
                if key.key == "escape"
                    || ((key.modifiers.platform || key.modifiers.control)
                        && key.key.eq_ignore_ascii_case("w"))
                {
                    self.object_browser = None;
                    cx.notify();
                }
            }
            DialogKeyTarget::DefinitionSearch => self.definition_search_key(key, cx),
            DialogKeyTarget::ObjectSearch => self.object_search_key(key, cx),
            DialogKeyTarget::SchemaAction => self.schema_action_modal_key(key, cx),
            DialogKeyTarget::Import => self.import_modal_key(key, cx),
            DialogKeyTarget::Parameters => self.handle_params_modal_key(key, cx),
            DialogKeyTarget::Snippets => self.handle_snippet_modal_key(key, cx),
            DialogKeyTarget::ScriptSearch => self.search_key(key, cx),
            DialogKeyTarget::ResultSearch => self.result_search_key(key, cx),
        }
        true
    }

    fn handle_ddl_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(tab) = self.tabs.get(self.active_tab) else {
            return false;
        };
        if tab.active_subtab != TableSubTab::Properties
            || tab.active_property_section != PropertySection::Ddl
            || self.input.is_filter_focused
            || self.input.is_fetch_size_focused
        {
            return false;
        }
        let cmd = key.modifiers.platform || key.modifiers.control;
        if cmd && key.key.eq_ignore_ascii_case("a") {
            self.tabs[self.active_tab].ddl_selected_all = true;
        } else if cmd && key.key.eq_ignore_ascii_case("c") {
            if tab.ddl_selected_all
                && !tab.catalog.ddl_loading
                && !matches!(tab.catalog.relation_ddl, Some(Err(_)))
            {
                let schema = tab.schema_name.clone().unwrap_or_default();
                let table = tab.table_name.clone().unwrap_or_default();
                if let Some(model) = tab
                    .catalog
                    .relation_ddl
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .or_else(|| {
                        self.tab_session(self.active_tab)
                            .properties
                            .get(&(schema, table))
                    })
                {
                    let ddl = model.ddl.clone();
                    self.copy_text_to_clipboard(ddl, cx);
                }
            }
        } else if key.key == "escape" {
            self.tabs[self.active_tab].ddl_selected_all = false;
        }
        // Read-only pane: never route its keystrokes to the hidden data grid/editor.
        true
    }

    /// Keys while a grid cell is edited in place: Enter keeps the text, Escape drops it,
    /// Tab moves on to the next column, Cmd+S keeps it and saves; the rest edit the text
    fn handle_cell_edit_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let cmd = keystroke.modifiers.platform || keystroke.modifiers.control;
        match keystroke.key.as_str() {
            "enter" | "return" => {
                // On failure the editor stays open and the error is shown
                let _ = self.commit_cell_edit();
            }
            "escape" => self.cancel_cell_edit(),
            "tab" => {
                let next = self.tabs.get(self.active_tab).and_then(|t| {
                    let edit = t.current_result.grid.editing_cell.as_ref()?;
                    let forward = !keystroke.modifiers.shift;
                    let col = if t.record_view.as_ref().is_some_and(|view| view.compact) {
                        if forward {
                            edit.col.checked_add(1).filter(|col| {
                                *col < t
                                    .current_result
                                    .grid
                                    .pager
                                    .as_ref()
                                    .map_or(0, |pager| pager.columns.len())
                            })
                        } else {
                            edit.col.checked_sub(1)
                        }
                    } else {
                        t.current_result.grid.adjacent_column(edit.col, forward)
                    }?;
                    Some((edit.row, col))
                });
                if !self.commit_cell_edit() {
                    return;
                }
                if let Some((row, col)) = next {
                    self.begin_cell_edit(row, col);
                }
            }
            "s" if cmd => self.save_pending_edits(cx),
            _ => {
                let Some(edit) = self
                    .tabs
                    .get_mut(self.active_tab)
                    .and_then(|t| t.current_result.grid.editing_cell.as_mut())
                else {
                    return;
                };
                let input = LineInput {
                    text: &mut edit.text,
                    caret: &mut edit.caret,
                    anchor: &mut edit.anchor,
                    digits_only: false,
                    history: &mut self.input.cell_edit_history,
                };
                if !handle_line_key(input, keystroke, cx) {
                    return;
                }
                self.input.cursor_visible = true;
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use db_wire::{ColumnMeta, QueryResultPager};
    use gpui::{KeyDownEvent, Keystroke};
    use mem_engine::DataType;
    use ui_core::theme::Theme;
    use ui_grid::{GridSelection, VirtualDataGrid};

    use super::{DataViewMode, TabState, TableSubTab, closes_record_view, opens_record_view};

    #[test]
    fn copy_or_cut_key_ignores_key_case_and_needs_a_command_modifier() {
        use super::is_copy_or_cut_key;
        let key = |text: &str| Keystroke::parse(text).unwrap();
        assert!(is_copy_or_cut_key(&key("cmd-c")));
        assert!(is_copy_or_cut_key(&key("ctrl-x")));
        let mut upper = key("cmd-c");
        upper.key = "C".into();
        assert!(is_copy_or_cut_key(&upper));
        assert!(!is_copy_or_cut_key(&key("c")));
        assert!(!is_copy_or_cut_key(&key("cmd-v")));
    }

    #[test]
    fn keyboard_dialog_priority_matches_existing_branch_order() {
        use super::{DialogKeyTarget::*, DialogKeys};

        let mut keys = DialogKeys {
            object_browser: true,
            definition_search: true,
            object_search: true,
            schema_action: true,
            import: true,
            parameters: true,
            snippets: true,
            script_search: true,
            result_search: true,
        };

        assert_eq!(keys.target(true), Some(ScriptSearch));
        assert_eq!(keys.target(false), Some(ObjectBrowser));
        keys.object_browser = false;
        assert_eq!(keys.target(false), Some(DefinitionSearch));
        keys.definition_search = false;
        assert_eq!(keys.target(false), Some(ObjectSearch));
        keys.object_search = false;
        assert_eq!(keys.target(false), Some(SchemaAction));
        keys.schema_action = false;
        assert_eq!(keys.target(false), Some(Import));
        keys.import = false;
        assert_eq!(keys.target(false), Some(Parameters));
        keys.parameters = false;
        assert_eq!(keys.target(false), Some(Snippets));
        keys.snippets = false;
        assert_eq!(keys.target(false), Some(ScriptSearch));
        keys.script_search = false;
        assert_eq!(keys.target(false), Some(ResultSearch));
        assert_eq!(keys.target(true), None);
        keys.result_search = false;
        assert_eq!(keys.target(false), None);

        let blocked = DialogKeys {
            object_browser: true,
            definition_search: true,
            object_search: true,
            schema_action: true,
            import: true,
            parameters: true,
            snippets: true,
            result_search: true,
            ..keys
        };
        assert_eq!(blocked.target(true), None);
    }

    #[test]
    fn escape_clears_navigator_selection_and_its_range_anchor() {
        use crate::workspace::connection_state::NavigatorState;
        let key = |name: &str| ("public".to_owned(), name.to_owned());
        let visible = [key("a"), key("b"), key("c")];
        let mut state = NavigatorState::default();
        state.select_relation(Some(key("a")));
        state.select_relation_range(key("c"), &visible, true);
        assert!(!super::clear_navigator_selection_on_escape(
            &mut state,
            &Keystroke::parse("enter").unwrap()
        ));
        assert_eq!(state.selected_relations.len(), 3);
        assert!(super::clear_navigator_selection_on_escape(
            &mut state,
            &Keystroke::parse("escape").unwrap()
        ));
        assert!(state.selected_relation.is_none());
        assert!(state.selected_relations.is_empty());
        assert!(!super::clear_navigator_selection_on_escape(
            &mut state,
            &Keystroke::parse("escape").unwrap()
        ));
        state.select_relation_range(key("b"), &visible, true);
        assert_eq!(state.selected_relations, [key("b")].into());
        assert!(super::clear_navigator_selection_on_escape(
            &mut state,
            &Keystroke::parse("escape").unwrap()
        ));
        assert!(state.selected_relations.is_empty());
    }

    #[test]
    fn an_open_script_menu_takes_every_key_and_closes_on_escape() {
        use super::super::script_menu::menu_for_tab;
        use super::script_menu_key;
        let key = |text: &str| Keystroke::parse(text).unwrap();
        let mut menu = Some(menu_for_tab(
            &mut TabState::blank(1),
            Default::default(),
            Default::default(),
        ));

        for other in ["a", "cmd-enter", "ctrl-enter"] {
            assert!(script_menu_key(&mut menu, &key(other)), "{other}");
            assert!(menu.is_some(), "{other}");
        }
        assert!(script_menu_key(&mut menu, &key("escape")));
        assert!(menu.is_none());
        assert!(!script_menu_key(&mut menu, &key("escape")));
        assert!(!script_menu_key(&mut menu, &key("a")));
    }

    #[test]
    fn only_tab_closes_the_compact_record_from_the_keyboard() {
        let mut event = KeyDownEvent {
            keystroke: Keystroke::parse("escape").unwrap(),
            is_held: false,
        };
        assert!(!closes_record_view(true, &event));
        assert!(closes_record_view(false, &event));

        event.keystroke = Keystroke::parse("tab").unwrap();
        assert!(closes_record_view(true, &event));
        assert!(!closes_record_view(false, &event));

        event.is_held = true;
        assert!(!closes_record_view(true, &event));
        event.is_held = false;
        event.keystroke = Keystroke::parse("shift-tab").unwrap();
        assert!(!closes_record_view(true, &event));
    }

    #[test]
    fn tab_opens_record_only_for_a_loaded_selection_in_the_table_grid() {
        let mut event = KeyDownEvent {
            keystroke: Keystroke::parse("tab").unwrap(),
            is_held: false,
        };
        let cache = Arc::new(sql_intel::SchemaCache::new().unwrap());
        let theme = Theme::dark();
        let mut tab = TabState::table(1, "public", "example", theme.clone(), cache);
        let pager =
            Arc::new(QueryResultPager::new(vec![ColumnMeta::new("id", DataType::Int8)]).unwrap());
        pager.append_row([Some(b"1".as_slice())]).unwrap();
        pager.append_row([Some(b"2".as_slice())]).unwrap();
        tab.current_result.grid = VirtualDataGrid::new(Some(pager), theme);

        assert!(!opens_record_view(&tab, &event));
        tab.current_result.grid.selection = GridSelection::single(2, 0);
        assert!(!opens_record_view(&tab, &event));
        tab.current_result.grid.selection = GridSelection::single(1, 0);
        assert!(opens_record_view(&tab, &event));
        event.is_held = true;
        assert!(!opens_record_view(&tab, &event));
        event.is_held = false;
        event.keystroke = Keystroke::parse("shift-tab").unwrap();
        assert!(!opens_record_view(&tab, &event));
        event.keystroke = Keystroke::parse("tab").unwrap();

        tab.view_mode = DataViewMode::Text;
        assert!(!opens_record_view(&tab, &event));
        tab.view_mode = DataViewMode::Grid;
        tab.active_subtab = TableSubTab::Properties;
        assert!(!opens_record_view(&tab, &event));
    }

    #[test]
    fn find_and_comment_shortcuts_leave_typing_and_format_alone() {
        use super::super::script_lines::LineCommand;
        use super::super::script_menu::ScriptCommand;
        use super::editor_shortcut;
        let shortcut = |text: &str| editor_shortcut(&Keystroke::parse(text).unwrap());
        let find = Some(ScriptCommand::FindReplace);
        let comment = Some(ScriptCommand::Lines(LineCommand::Comment));

        assert_eq!(shortcut("cmd-f"), find);
        assert_eq!(shortcut("ctrl-f"), find);
        let mut caps_lock = Keystroke::parse("ctrl-f").unwrap();
        caps_lock.key = "F".into();
        assert_eq!(editor_shortcut(&caps_lock), find);
        assert_eq!(shortcut("cmd-/"), comment);
        assert_eq!(shortcut("ctrl-/"), comment);
        // Layouts that type "/" with Shift
        assert_eq!(shortcut("ctrl-shift-/"), comment);

        for other in ["f", "/", "cmd-shift-f", "ctrl-alt-f", "ctrl-alt-/", "cmd-a"] {
            assert_eq!(shortcut(other), None, "{other}");
        }
    }
}
