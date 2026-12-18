//! The native application menu bar. GPUI 0.2.2 draws it on macOS only; on Linux
//! `set_menus` stores the menus without showing them.
use crate::workspace::{MenuCommand, Workspace};
use gpui::{Action, App, Menu, MenuItem, SystemMenuType};
use ui_core::actions::{
    About, AddConnection, CancelQuery, CheckForUpdates, CloseTab, CopySelection, CutSelection,
    FormatSql, NewSqlScript, PasteClipboard, Quit, ResetZoom, RunQuery, RunScript, SelectAllText,
    ToggleSidebar, ToggleTheme, ZoomIn, ZoomOut,
};

/// Menus in DBeaver's order, holding only entries backed by working features
pub fn app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "FastDB".into(),
            items: vec![
                MenuItem::action("About FastDB", About),
                MenuItem::separator(),
                MenuItem::action("Check for Updates...", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Quit FastDB", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("Add Connection...", AddConnection),
                MenuItem::action("New SQL Script", NewSqlScript),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::action("Cut", CutSelection),
                MenuItem::action("Copy", CopySelection),
                MenuItem::action("Paste", PasteClipboard),
                MenuItem::separator(),
                MenuItem::action("Select All", SelectAllText),
            ],
        },
        Menu {
            name: "SQL Editor".into(),
            items: vec![
                MenuItem::action("Execute SQL Statement", RunQuery),
                MenuItem::action("Execute SQL Script", RunScript),
                MenuItem::action("Cancel Query", CancelQuery),
                MenuItem::separator(),
                MenuItem::action("Format SQL", FormatSql),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Toggle Navigator", ToggleSidebar),
                MenuItem::action("Toggle Theme", ToggleTheme),
                MenuItem::separator(),
                MenuItem::action("Zoom In (Editor)", ZoomIn),
                MenuItem::action("Zoom Out (Editor)", ZoomOut),
                MenuItem::action("Reset Zoom (Editor)", ResetZoom),
            ],
        },
        Menu {
            name: "Help".into(),
            items: vec![
                MenuItem::action("Check for Updates...", CheckForUpdates),
                MenuItem::separator(),
                MenuItem::action("About FastDB", About),
            ],
        },
    ]
}

/// The workspace command a menu action runs; `None` for actions the app-level handlers
/// in `main.rs` own
fn command_for(action: &dyn Action) -> Option<MenuCommand> {
    let action = action.as_any();
    [
        (action.is::<AddConnection>(), MenuCommand::AddConnection),
        (action.is::<NewSqlScript>(), MenuCommand::NewSqlScript),
        (action.is::<CloseTab>(), MenuCommand::CloseTab),
        (action.is::<CutSelection>(), MenuCommand::Cut),
        (action.is::<CopySelection>(), MenuCommand::Copy),
        (action.is::<PasteClipboard>(), MenuCommand::Paste),
        (action.is::<SelectAllText>(), MenuCommand::SelectAll),
        (action.is::<RunQuery>(), MenuCommand::RunStatement),
        (action.is::<RunScript>(), MenuCommand::RunScript),
        (action.is::<CancelQuery>(), MenuCommand::CancelQuery),
        (action.is::<FormatSql>(), MenuCommand::FormatSql),
    ]
    .into_iter()
    .find_map(|(matches, command)| matches.then_some(command))
}

/// Runs `command` in the workspace window once the menu dispatch has released the
/// window it borrows
fn dispatch(command: MenuCommand, cx: &mut App) {
    cx.defer(move |cx| {
        for handle in cx.windows() {
            if let Some(handle) = handle.downcast::<Workspace>() {
                if let Err(error) = handle.update(cx, |workspace, window, cx| {
                    window.activate_window();
                    workspace.run_menu_command(command, cx);
                }) {
                    tracing::warn!("Failed to run menu command {command:?}: {error}");
                }
                break;
            }
        }
    });
}

fn on_command<A: Action>(cx: &mut App) {
    cx.on_action(|action: &A, cx| match command_for(action) {
        Some(command) => dispatch(command, cx),
        None => tracing::warn!("Menu action {} has no workspace command", action.name()),
    });
}

/// Registers the handlers of the menu entries that run workspace commands
pub fn register_menu_commands(cx: &mut App) {
    on_command::<AddConnection>(cx);
    on_command::<NewSqlScript>(cx);
    on_command::<CloseTab>(cx);
    on_command::<CutSelection>(cx);
    on_command::<CopySelection>(cx);
    on_command::<PasteClipboard>(cx);
    on_command::<SelectAllText>(cx);
    on_command::<RunQuery>(cx);
    on_command::<RunScript>(cx);
    on_command::<CancelQuery>(cx);
    on_command::<FormatSql>(cx);
}

#[cfg(test)]
mod tests {
    use super::{app_menus, command_for};
    use crate::workspace::MenuCommand;
    use gpui::{Action, Menu, MenuItem};
    use ui_core::actions::{
        About, AddConnection, CancelQuery, CheckForUpdates, CloseTab, CopySelection, CutSelection,
        FormatSql, NewSqlScript, PasteClipboard, Quit, ResetZoom, RunQuery, RunScript,
        SelectAllText, ToggleSidebar, ToggleTheme, ZoomIn, ZoomOut,
    };

    fn action_entries(menus: &[Menu]) -> Vec<(String, String, &dyn Action)> {
        menus
            .iter()
            .flat_map(|menu| {
                menu.items.iter().filter_map(move |item| match item {
                    MenuItem::Action { name, action, .. } => {
                        Some((menu.name.to_string(), name.to_string(), action.as_ref()))
                    }
                    _ => None,
                })
            })
            .collect()
    }

    /// Actions handled by the existing global handlers in `main.rs`
    fn app_level_actions() -> Vec<Box<dyn Action>> {
        vec![
            Box::new(About),
            Box::new(CheckForUpdates),
            Box::new(Quit),
            Box::new(ToggleTheme),
            Box::new(ToggleSidebar),
            Box::new(ZoomIn),
            Box::new(ZoomOut),
            Box::new(ResetZoom),
        ]
    }

    #[test]
    fn menu_bar_lists_menus_in_dbeaver_order() {
        let names: Vec<String> = app_menus().iter().map(|m| m.name.to_string()).collect();
        assert_eq!(
            names,
            ["FastDB", "File", "Edit", "SQL Editor", "Window", "Help"]
        );
    }

    #[test]
    fn app_menu_keeps_the_services_submenu() {
        let menus = app_menus();
        assert!(menus[0].items.iter().any(
            |item| matches!(item, MenuItem::SystemMenu(menu) if menu.name.as_ref() == "Services")
        ));
    }

    #[test]
    fn every_entry_dispatches_its_action() {
        let expected: Vec<(&str, &str, Box<dyn Action>)> = vec![
            ("FastDB", "About FastDB", Box::new(About)),
            ("FastDB", "Check for Updates...", Box::new(CheckForUpdates)),
            ("FastDB", "Quit FastDB", Box::new(Quit)),
            ("File", "Add Connection...", Box::new(AddConnection)),
            ("File", "New SQL Script", Box::new(NewSqlScript)),
            ("File", "Close Tab", Box::new(CloseTab)),
            ("Edit", "Cut", Box::new(CutSelection)),
            ("Edit", "Copy", Box::new(CopySelection)),
            ("Edit", "Paste", Box::new(PasteClipboard)),
            ("Edit", "Select All", Box::new(SelectAllText)),
            ("SQL Editor", "Execute SQL Statement", Box::new(RunQuery)),
            ("SQL Editor", "Execute SQL Script", Box::new(RunScript)),
            ("SQL Editor", "Cancel Query", Box::new(CancelQuery)),
            ("SQL Editor", "Format SQL", Box::new(FormatSql)),
            ("Window", "Toggle Navigator", Box::new(ToggleSidebar)),
            ("Window", "Toggle Theme", Box::new(ToggleTheme)),
            ("Window", "Zoom In (Editor)", Box::new(ZoomIn)),
            ("Window", "Zoom Out (Editor)", Box::new(ZoomOut)),
            ("Window", "Reset Zoom (Editor)", Box::new(ResetZoom)),
            ("Help", "Check for Updates...", Box::new(CheckForUpdates)),
            ("Help", "About FastDB", Box::new(About)),
        ];
        let menus = app_menus();
        let actual = action_entries(&menus);
        assert_eq!(actual.len(), expected.len());
        for ((menu, label, action), (expected_menu, expected_label, expected_action)) in
            actual.iter().zip(&expected)
        {
            assert_eq!(menu, expected_menu);
            assert_eq!(label, expected_label);
            assert!(
                action.partial_eq(expected_action.as_ref()),
                "{expected_menu} > {expected_label} dispatches {}",
                action.name()
            );
        }
    }

    #[test]
    fn workspace_actions_map_to_their_commands() {
        let cases: Vec<(Box<dyn Action>, MenuCommand)> = vec![
            (Box::new(AddConnection), MenuCommand::AddConnection),
            (Box::new(NewSqlScript), MenuCommand::NewSqlScript),
            (Box::new(CloseTab), MenuCommand::CloseTab),
            (Box::new(CutSelection), MenuCommand::Cut),
            (Box::new(CopySelection), MenuCommand::Copy),
            (Box::new(PasteClipboard), MenuCommand::Paste),
            (Box::new(SelectAllText), MenuCommand::SelectAll),
            (Box::new(RunQuery), MenuCommand::RunStatement),
            (Box::new(RunScript), MenuCommand::RunScript),
            (Box::new(CancelQuery), MenuCommand::CancelQuery),
            (Box::new(FormatSql), MenuCommand::FormatSql),
        ];
        for (action, command) in &cases {
            assert_eq!(
                command_for(action.as_ref()),
                Some(*command),
                "{}",
                action.name()
            );
        }
        // Every workspace command is reachable from exactly one action
        for command in MenuCommand::ALL {
            assert_eq!(
                cases.iter().filter(|(_, c)| *c == command).count(),
                1,
                "{command:?}"
            );
        }
        for action in app_level_actions() {
            assert_eq!(command_for(action.as_ref()), None, "{}", action.name());
        }
    }

    #[test]
    fn every_menu_entry_has_a_handler() {
        let app_level = app_level_actions();
        for (menu, label, action) in action_entries(&app_menus()) {
            assert!(
                command_for(action).is_some()
                    || app_level
                        .iter()
                        .any(|known| action.partial_eq(known.as_ref())),
                "{menu} > {label} has no handler"
            );
        }
    }
}
