//! Application-menu commands. A command that already has a keyboard shortcut replays that
//! shortcut through [`Workspace::handle_key_down`], the window's only key listener, so the
//! menu entry and the key press share one path. While a dialog or popup is open, or the
//! navigator search field or an in-place grid cell edit holds the keyboard, only the Edit
//! commands replay into it; the others would act on that field or dialog instead of doing
//! what their menu label says, so they are ignored.
use super::*;

/// A workspace command chosen from the application menu
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    AddConnection,
    NewSqlScript,
    CloseTab,
    Cut,
    Copy,
    Paste,
    SelectAll,
    RunStatement,
    RunScript,
    FormatSql,
    CancelQuery,
}

/// How a menu command reaches the workspace
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MenuRoute {
    /// Replay this keystroke (GPUI syntax) through the key router
    Keystroke(&'static str),
    OpenConnectionDialog,
    CancelQuery,
    /// A dialog or popup is open, or the navigator search field or an in-place grid cell
    /// edit holds the keyboard, and the command would not act as labelled there
    Ignore,
}

impl MenuCommand {
    /// Every command, for exhaustive tests
    #[cfg(test)]
    pub const ALL: [MenuCommand; 11] = [
        Self::AddConnection,
        Self::NewSqlScript,
        Self::CloseTab,
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::SelectAll,
        Self::RunStatement,
        Self::RunScript,
        Self::FormatSql,
        Self::CancelQuery,
    ];

    /// `blocked`: a dialog, popup or non-editor field holds the keyboard
    pub(super) fn route(self, blocked: bool) -> MenuRoute {
        match self {
            // Edit commands act on whichever text field has the keyboard, dialogs included
            Self::Cut => MenuRoute::Keystroke("secondary-x"),
            Self::Copy => MenuRoute::Keystroke("secondary-c"),
            Self::Paste => MenuRoute::Keystroke("secondary-v"),
            Self::SelectAll => MenuRoute::Keystroke("secondary-a"),
            _ if blocked => MenuRoute::Ignore,
            Self::NewSqlScript => MenuRoute::Keystroke("secondary-]"),
            Self::CloseTab => MenuRoute::Keystroke("secondary-w"),
            Self::RunStatement => MenuRoute::Keystroke("secondary-enter"),
            Self::RunScript => MenuRoute::Keystroke("secondary-shift-enter"),
            Self::FormatSql => MenuRoute::Keystroke("secondary-shift-f"),
            Self::AddConnection => MenuRoute::OpenConnectionDialog,
            Self::CancelQuery => MenuRoute::CancelQuery,
        }
    }
}

impl Workspace {
    /// Runs a command chosen from the application menu
    pub fn run_menu_command(&mut self, command: MenuCommand, cx: &mut Context<Self>) {
        match command.route(self.menu_blocked(cx)) {
            MenuRoute::Keystroke(source) => match Keystroke::parse(source) {
                Ok(keystroke) => self.handle_key_down(
                    &KeyDownEvent {
                        keystroke,
                        is_held: false,
                    },
                    cx,
                ),
                Err(error) => tracing::warn!("Invalid menu shortcut {source}: {error:?}"),
            },
            MenuRoute::OpenConnectionDialog => {
                self.open_new_connection_dialog();
                cx.notify();
            }
            MenuRoute::CancelQuery => self.cancel_running_query(cx),
            MenuRoute::Ignore => {}
        }
    }

    /// Whether File/SQL Editor commands must not replay: a modal dialog or popup covers the
    /// workspace (the overlays `render` draws after the body, plus the navigator search
    /// menu), or a field that takes every key holds the keyboard (navigator search field,
    /// in-place grid cell edit, as `keyboard.rs` routes them)
    fn menu_blocked(&self, cx: &App) -> bool {
        self.form.show_connection_modal
            || self.show_about_dialog
            || self.transaction_log.is_some()
            || self.session_monitor.is_some()
            || self.administration.is_some()
            || self.object_browser.is_some()
            || self.definition_search.is_some()
            || self.object_search.is_some()
            || self.drop_object_modal.is_some()
            || self.native_backup_modal.is_some()
            || self.schema_action_modal.is_some()
            || self.import_modal.is_some()
            || self.params_modal.is_some()
            || self.snippet_modal.is_some()
            || self.filter_builder.is_some()
            || self.script_chooser.is_some()
            || self.script_action.is_some()
            || self.script_search.is_some()
            || self.result_search.is_some()
            || self.value_editor.is_some()
            || self
                .column_pending
                .as_ref()
                .is_some_and(|pending| !pending.awaiting_save)
            || self.updates.read(cx).is_open()
            || self.menus.nav_context_menu.is_some()
            || self.menus.tab_context_menu.is_some()
            || self.menus.column_menu.is_some()
            || self.menus.grid_context_menu.is_some()
            || self.menus.tx_menu.is_some()
            || self.navigator_filter.menu_open
            || self.navigator_filter.field_focused
            || self.tabs.get(self.active_tab).is_some_and(|tab| {
                tab.active_subtab == TableSubTab::Data
                    && tab.current_result.grid.editing_cell.is_some()
                    && (!tab.is_script() || !tab.editor_focused)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{MenuCommand, MenuRoute};
    use gpui::Keystroke;
    use ui_editor::text_edit::TextCommand;

    const EDIT: [MenuCommand; 4] = [
        MenuCommand::Cut,
        MenuCommand::Copy,
        MenuCommand::Paste,
        MenuCommand::SelectAll,
    ];

    fn keystroke(command: MenuCommand) -> Keystroke {
        match command.route(false) {
            MenuRoute::Keystroke(source) => Keystroke::parse(source).expect("menu shortcut parses"),
            other => panic!("{command:?} routes to {other:?}, not a shortcut"),
        }
    }

    #[test]
    fn shortcut_commands_replay_the_documented_keys() {
        for (command, key, shift) in [
            (MenuCommand::NewSqlScript, "]", false),
            (MenuCommand::CloseTab, "w", false),
            (MenuCommand::RunStatement, "enter", false),
            (MenuCommand::RunScript, "enter", true),
            (MenuCommand::FormatSql, "f", true),
        ] {
            let keystroke = keystroke(command);
            assert_eq!(keystroke.key, key, "{command:?}");
            assert_eq!(keystroke.modifiers.shift, shift, "{command:?}");
            assert!(!keystroke.modifiers.alt, "{command:?}");
            assert!(
                keystroke.modifiers.platform || keystroke.modifiers.control,
                "{command:?} needs the command modifier the key router checks"
            );
        }
    }

    #[test]
    fn command_modifier_matches_the_platform() {
        let keystroke = keystroke(MenuCommand::CloseTab);
        assert_eq!(keystroke.modifiers.platform, cfg!(target_os = "macos"));
        assert_eq!(keystroke.modifiers.control, !cfg!(target_os = "macos"));
    }

    #[test]
    fn edit_commands_reach_the_shared_text_commands() {
        for (command, expected) in EDIT.into_iter().zip([
            TextCommand::Cut,
            TextCommand::Copy,
            TextCommand::Paste,
            TextCommand::SelectAll,
        ]) {
            assert_eq!(
                TextCommand::from_key(&keystroke(command), true),
                Some(expected),
                "{command:?}"
            );
        }
    }

    #[test]
    fn commands_without_a_shortcut_run_directly() {
        assert_eq!(
            MenuCommand::AddConnection.route(false),
            MenuRoute::OpenConnectionDialog
        );
        assert_eq!(
            MenuCommand::CancelQuery.route(false),
            MenuRoute::CancelQuery
        );
    }

    #[test]
    fn edit_commands_replay_inside_dialogs() {
        for command in EDIT {
            assert_eq!(command.route(true), command.route(false), "{command:?}");
            assert!(matches!(command.route(true), MenuRoute::Keystroke(_)));
        }
    }

    #[test]
    fn workspace_commands_are_ignored_while_the_workspace_is_blocked() {
        // `blocked` covers dialogs, popups, the navigator search field and grid cell edits:
        // a replayed Cmd+Enter would connect, open the object browser or commit the cell
        for command in MenuCommand::ALL.into_iter().filter(|c| !EDIT.contains(c)) {
            assert_eq!(command.route(true), MenuRoute::Ignore, "{command:?}");
            assert_ne!(command.route(false), MenuRoute::Ignore, "{command:?}");
        }
        assert_eq!(MenuCommand::ALL.len(), 11);
    }
}
