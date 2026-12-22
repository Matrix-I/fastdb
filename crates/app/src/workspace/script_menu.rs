//! The editor rail's ⋯ menu: SQL tab commands without a rail button of their own.
use super::script_lines::LineCommand;
use super::*;
use db_wire::session_context::{ContextKind, choices_sql};

/// Labels for `execution_log::TIMEOUT_SECONDS`, in the same order
const TIMEOUT_LABELS: [&str; 5] = [
    "Timeout: Off",
    "Timeout: 5 s",
    "Timeout: 30 s",
    "Timeout: 60 s",
    "Timeout: 300 s",
];

/// Space kept between a scrolling menu and the window edges
const WINDOW_MARGIN: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ScriptCommand {
    FindReplace,
    Lines(LineCommand),
    Snippets,
    History,
    ExecutionLog,
    /// Index into `execution_log::TIMEOUT_SECONDS`
    Timeout(usize),
    Context(ContextKind),
    ImportSql,
    SaveSqlCopy,
    Rename,
    Delete,
}

/// The open popup; it closes when its tab or the window size changes
#[derive(Clone, Debug)]
pub(super) struct ScriptMenu {
    tab_id: u64,
    button_bounds: Bounds<Pixels>,
    viewport_size: Size<Pixels>,
}

impl ScriptMenu {
    fn matches_context(&self, active_tab_id: Option<u64>, viewport: Size<Pixels>) -> bool {
        active_tab_id == Some(self.tab_id) && viewport == self.viewport_size
    }
}

/// The popup for a tab's ⋯ button
pub(super) fn menu_for_tab(
    tab: &mut TabState,
    button_bounds: Bounds<Pixels>,
    viewport_size: Size<Pixels>,
) -> ScriptMenu {
    // A click on the rail leaves completions open, over the menu and the dialogs it opens
    tab.editor.hide_completions();
    ScriptMenu {
        tab_id: tab.id,
        button_bounds,
        viewport_size,
    }
}

/// What the menu needs to know about its tab
struct MenuState {
    /// An operation runs somewhere in the workspace
    running: bool,
    /// The script file is being renamed or moved
    file_busy: bool,
    /// A SQL file or context dialog is open for the tab
    dialog_busy: bool,
    has_file: bool,
    /// The tab is connected and its driver keeps a session per SQL tab
    has_session: bool,
    provider: DbDriverKind,
    timeout_index: usize,
    show_history: bool,
    show_log: bool,
}

struct Entry {
    command: ScriptCommand,
    label: &'static str,
    shortcut: Option<&'static str>,
    checked: bool,
    enabled: bool,
}

impl MenuState {
    fn allows(&self, command: ScriptCommand) -> bool {
        use ScriptCommand::*;
        match command {
            FindReplace | Lines(_) | Snippets => !self.file_busy,
            History | ExecutionLog => true,
            Timeout(_) => !self.running,
            Context(kind) => {
                self.has_session
                    && !self.running
                    && !self.file_busy
                    && !self.dialog_busy
                    && choices_sql(self.provider, kind).is_ok()
            }
            ImportSql | SaveSqlCopy => !self.file_busy && !self.dialog_busy,
            Rename | Delete => self.has_file && !self.running && !self.file_busy,
        }
    }

    fn entry(&self, command: ScriptCommand, label: &'static str) -> Entry {
        let shortcut = match command {
            ScriptCommand::FindReplace if cfg!(target_os = "macos") => Some("⌘F"),
            ScriptCommand::FindReplace => Some("Ctrl+F"),
            ScriptCommand::Lines(LineCommand::Comment) if cfg!(target_os = "macos") => Some("⌘/"),
            ScriptCommand::Lines(LineCommand::Comment) => Some("Ctrl+/"),
            _ => None,
        };
        Entry {
            command,
            label,
            shortcut,
            checked: match command {
                ScriptCommand::History => self.show_history,
                ScriptCommand::ExecutionLog => self.show_log,
                ScriptCommand::Timeout(index) => index == self.timeout_index,
                _ => false,
            },
            enabled: self.allows(command),
        }
    }
}

/// The menu's groups, top to bottom; the view draws a separator between them
fn entries(state: &MenuState) -> Vec<Vec<Entry>> {
    use ScriptCommand::*;
    let group = |items: &[(ScriptCommand, &'static str)]| {
        items
            .iter()
            .map(|&(command, label)| state.entry(command, label))
            .collect::<Vec<_>>()
    };
    vec![
        group(&[
            (FindReplace, "Find / Replace…"),
            (Lines(LineCommand::Comment), "Comment / Uncomment"),
            (Lines(LineCommand::Indent), "Indent"),
            (Lines(LineCommand::Outdent), "Outdent"),
            (Snippets, "Snippets…"),
        ]),
        group(&[(History, "History"), (ExecutionLog, "Execution log")]),
        TIMEOUT_LABELS
            .into_iter()
            .enumerate()
            .map(|(index, label)| state.entry(Timeout(index), label))
            .collect(),
        group(&[
            (Context(ContextKind::Database), "Database…"),
            (Context(ContextKind::Schema), "Schema…"),
        ]),
        group(&[
            (ImportSql, "Import SQL copy…"),
            (SaveSqlCopy, "Save SQL copy…"),
            (Rename, "Rename…"),
            (Delete, "Delete…"),
        ]),
    ]
}

impl Workspace {
    pub(super) fn open_script_menu(
        &mut self,
        tab_id: u64,
        button_bounds: Bounds<Pixels>,
        viewport_size: Size<Pixels>,
    ) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == tab_id) else {
            return;
        };
        self.menus.script_menu = Some(menu_for_tab(tab, button_bounds, viewport_size));
    }

    fn script_menu_state(&self, index: usize) -> Option<MenuState> {
        let tab = self.tabs.get(index).filter(|tab| tab.is_script())?;
        Some(MenuState {
            running: self.operations.is_running(),
            file_busy: tab.file_busy,
            dialog_busy: tab.script_file_dialog_busy,
            has_file: tab.script_path.is_some(),
            has_session: self
                .tab_session(index)
                .driver
                .as_ref()
                .is_some_and(|driver| driver.supports_script_session()),
            provider: self.tab_provider(index),
            timeout_index: tab.timeout_index,
            show_history: tab.show_history,
            show_log: tab.show_execution_log,
        })
    }

    fn run_script_command(
        &mut self,
        tab_id: u64,
        command: ScriptCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.tabs.get(self.active_tab).map(|tab| tab.id) != Some(tab_id) {
            return;
        }
        // Like a click on the rail: an open cell edit is committed first, and when that fails
        // the cell keeps the keyboard and shows its error.
        if !self.focus_script_editor(true) {
            cx.notify();
            return;
        }
        match command {
            ScriptCommand::FindReplace => self.open_script_search(cx),
            ScriptCommand::Lines(command) => self.edit_script_lines(command, cx),
            ScriptCommand::Snippets => self.open_snippet_modal(cx),
            ScriptCommand::History => self.toggle_history(cx),
            ScriptCommand::ExecutionLog => {
                let tab = &mut self.tabs[self.active_tab];
                tab.show_execution_log = !tab.show_execution_log;
            }
            ScriptCommand::Timeout(index) => {
                if !self.execution_busy(cx) {
                    self.tabs[self.active_tab].timeout_index = index;
                }
            }
            ScriptCommand::Context(kind) => self.choose_sql_context(tab_id, kind, window, cx),
            ScriptCommand::ImportSql => self.import_script_file(cx),
            ScriptCommand::SaveSqlCopy => self.save_script_copy(cx),
            ScriptCommand::Rename => self.open_script_action(false, cx),
            ScriptCommand::Delete => self.open_script_action(true, cx),
        }
        cx.notify();
    }

    pub(super) fn render_script_menu(
        &mut self,
        menu: ScriptMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let viewport = window.viewport_size();
        let state = menu
            .matches_context(self.tabs.get(self.active_tab).map(|tab| tab.id), viewport)
            .then(|| self.script_menu_state(self.active_tab))
            .flatten();
        let Some(state) = state else {
            self.menus.script_menu = None;
            return div().into_any_element();
        };
        let theme = self.theme.clone();
        let tab_id = menu.tab_id;
        let mut panel = div()
            .id("script-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(230.0))
            .max_h(viewport.height - px(WINDOW_MARGIN))
            .overflow_y_scroll()
            .p_1()
            .rounded_md()
            .bg(theme.bg_surface)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menus.script_menu = None;
                cx.notify();
            }));
        for (index, group) in entries(&state).into_iter().enumerate() {
            if index > 0 {
                panel = panel.child(div().flex_none().h(px(1.0)).my_1().mx_1().bg(theme.border));
            }
            for entry in group {
                let command = entry.command;
                let row = div()
                    .id(entry.label)
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(24.0))
                    .px_2()
                    .rounded_sm()
                    .text_size(px(12.0))
                    .text_color(if entry.enabled {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    })
                    .child(
                        div()
                            .flex_none()
                            .w(px(18.0))
                            .text_size(px(11.0))
                            .text_color(theme.text_accent)
                            .child(if entry.checked { "✓" } else { "" }),
                    )
                    .child(div().flex_1().child(entry.label))
                    .children(entry.shortcut.map(|shortcut| {
                        div()
                            .flex_none()
                            .pl_3()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(shortcut)
                    }));
                panel = panel.child(if entry.enabled {
                    row.cursor_pointer()
                        .hover(|style| style.bg(theme.bg_surface_selected))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.menus.script_menu = None;
                            this.run_script_command(tab_id, command, window, cx);
                        }))
                } else {
                    row
                });
            }
        }
        deferred(
            anchored()
                .position(menu.button_bounds.top_right())
                .snap_to_window()
                .child(panel),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, MenuState, ScriptCommand, ScriptMenu, entries, menu_for_tab};
    use crate::workspace::script_lines::LineCommand;
    use db_wire::DbDriverKind;
    use db_wire::session_context::ContextKind;

    fn idle() -> MenuState {
        MenuState {
            running: false,
            file_busy: false,
            dialog_busy: false,
            has_file: true,
            has_session: true,
            provider: DbDriverKind::Postgres,
            timeout_index: 0,
            show_history: false,
            show_log: false,
        }
    }

    fn all(state: &MenuState) -> Vec<Entry> {
        entries(state).into_iter().flatten().collect()
    }

    fn enabled(state: &MenuState) -> Vec<ScriptCommand> {
        all(state)
            .into_iter()
            .filter(|entry| entry.enabled)
            .map(|entry| entry.command)
            .collect()
    }

    fn checked(state: &MenuState) -> Vec<ScriptCommand> {
        all(state)
            .into_iter()
            .filter(|entry| entry.checked)
            .map(|entry| entry.command)
            .collect()
    }

    const DATABASE: ScriptCommand = ScriptCommand::Context(ContextKind::Database);
    const SCHEMA: ScriptCommand = ScriptCommand::Context(ContextKind::Schema);

    #[test]
    fn an_idle_saved_script_offers_every_command_once_in_order() {
        use ScriptCommand::*;
        let labels: Vec<_> = all(&idle()).iter().map(|entry| entry.label).collect();
        assert_eq!(
            labels,
            [
                "Find / Replace…",
                "Comment / Uncomment",
                "Indent",
                "Outdent",
                "Snippets…",
                "History",
                "Execution log",
                "Timeout: Off",
                "Timeout: 5 s",
                "Timeout: 30 s",
                "Timeout: 60 s",
                "Timeout: 300 s",
                "Database…",
                "Schema…",
                "Import SQL copy…",
                "Save SQL copy…",
                "Rename…",
                "Delete…",
            ]
        );
        assert_eq!(
            enabled(&idle()),
            [
                FindReplace,
                Lines(LineCommand::Comment),
                Lines(LineCommand::Indent),
                Lines(LineCommand::Outdent),
                Snippets,
                History,
                ExecutionLog,
                Timeout(0),
                Timeout(1),
                Timeout(2),
                Timeout(3),
                Timeout(4),
                DATABASE,
                SCHEMA,
                ImportSql,
                SaveSqlCopy,
                Rename,
                Delete,
            ]
        );
    }

    #[test]
    fn timeout_labels_match_the_values_the_tab_applies() {
        assert_eq!(
            super::TIMEOUT_LABELS.len(),
            crate::workspace::execution_log::TIMEOUT_SECONDS.len()
        );
        for (label, seconds) in super::TIMEOUT_LABELS
            .iter()
            .zip(crate::workspace::execution_log::TIMEOUT_SECONDS)
        {
            let expected = if seconds == 0 {
                "Timeout: Off".to_owned()
            } else {
                format!("Timeout: {seconds} s")
            };
            assert_eq!(*label, expected);
        }
    }

    #[test]
    fn a_running_operation_keeps_only_text_file_copy_and_panel_commands() {
        use ScriptCommand::*;
        let state = MenuState {
            running: true,
            ..idle()
        };
        assert_eq!(
            enabled(&state),
            [
                FindReplace,
                Lines(LineCommand::Comment),
                Lines(LineCommand::Indent),
                Lines(LineCommand::Outdent),
                Snippets,
                History,
                ExecutionLog,
                ImportSql,
                SaveSqlCopy,
            ]
        );
    }

    #[test]
    fn a_script_file_move_blocks_commands_that_touch_the_text_or_the_file() {
        use ScriptCommand::*;
        let state = MenuState {
            file_busy: true,
            ..idle()
        };
        assert_eq!(
            enabled(&state),
            [
                History,
                ExecutionLog,
                Timeout(0),
                Timeout(1),
                Timeout(2),
                Timeout(3),
                Timeout(4),
            ]
        );
    }

    #[test]
    fn an_open_file_or_context_dialog_blocks_a_second_one() {
        use ScriptCommand::*;
        let state = MenuState {
            dialog_busy: true,
            ..idle()
        };
        let available = enabled(&state);
        for command in [DATABASE, SCHEMA, ImportSql, SaveSqlCopy] {
            assert!(!available.contains(&command), "{command:?}");
        }
        for command in [FindReplace, Snippets, Rename, Delete, Timeout(1)] {
            assert!(available.contains(&command), "{command:?}");
        }
    }

    #[test]
    fn a_temporary_tab_cannot_be_renamed_or_deleted_but_can_be_saved() {
        let state = MenuState {
            has_file: false,
            ..idle()
        };
        let available = enabled(&state);
        assert!(!available.contains(&ScriptCommand::Rename));
        assert!(!available.contains(&ScriptCommand::Delete));
        assert!(available.contains(&ScriptCommand::SaveSqlCopy));
    }

    #[test]
    fn context_selectors_follow_the_provider_and_the_session() {
        let contexts = |provider, has_session| {
            let available = enabled(&MenuState {
                provider,
                has_session,
                ..idle()
            });
            (available.contains(&DATABASE), available.contains(&SCHEMA))
        };
        assert_eq!(contexts(DbDriverKind::Postgres, true), (true, true));
        assert_eq!(contexts(DbDriverKind::MySql, true), (true, false));
        assert_eq!(contexts(DbDriverKind::MariaDb, true), (true, false));
        assert_eq!(contexts(DbDriverKind::SqlServer, true), (true, false));
        assert_eq!(contexts(DbDriverKind::Oracle, true), (false, true));
        assert_eq!(contexts(DbDriverKind::Db2, true), (false, true));
        assert_eq!(contexts(DbDriverKind::Sqlite, true), (false, false));
        assert_eq!(contexts(DbDriverKind::Postgres, false), (false, false));
    }

    #[test]
    fn check_marks_show_the_timeout_and_the_open_panels() {
        assert_eq!(checked(&idle()), [ScriptCommand::Timeout(0)]);
        let state = MenuState {
            timeout_index: 2,
            show_history: true,
            show_log: true,
            ..idle()
        };
        assert_eq!(
            checked(&state),
            [
                ScriptCommand::History,
                ScriptCommand::ExecutionLog,
                ScriptCommand::Timeout(2),
            ]
        );
    }

    #[test]
    fn opening_the_menu_closes_completions() {
        use crate::workspace::TabState;
        let mut tab = TabState::blank(7);
        tab.editor.show_completions = true;

        let menu = menu_for_tab(&mut tab, Default::default(), Default::default());

        assert!(!tab.editor.show_completions);
        assert!(menu.matches_context(Some(7), Default::default()));
    }

    #[test]
    fn popup_dismisses_when_window_size_or_active_tab_changes() {
        use gpui::{Bounds, point, px, size};
        let viewport = size(px(1280.0), px(800.0));
        let menu = ScriptMenu {
            tab_id: 7,
            button_bounds: Bounds {
                origin: point(px(284.0), px(180.0)),
                size: size(px(28.0), px(28.0)),
            },
            viewport_size: viewport,
        };
        assert!(menu.matches_context(Some(7), viewport));
        assert!(!menu.matches_context(Some(8), viewport));
        assert!(!menu.matches_context(None, viewport));
        assert!(!menu.matches_context(Some(7), size(px(1280.0), px(600.0))));
    }
}
