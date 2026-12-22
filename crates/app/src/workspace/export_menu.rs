//! The result footer's Export menu: exports, transfer and CSV import for the active tab.
use super::export::ExportFormat;
use super::*;

/// Space kept between a scrolling menu and the window edges
const WINDOW_MARGIN: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportCommand {
    /// The rows loaded in the grid
    Loaded(ExportFormat),
    /// Every row of the source table or query
    Full(ExportFormat),
    Transfer,
    ImportCsv,
}

/// The open popup; it closes when its tab or the window size changes
#[derive(Clone, Debug)]
pub(super) struct ExportMenu {
    tab_id: u64,
    button_bounds: Bounds<Pixels>,
    viewport_size: Size<Pixels>,
}

struct MenuState {
    can_export: bool,
    /// `None` for results that are not a table
    can_import: Option<bool>,
    unsaved_edits: bool,
}

struct Entry {
    command: ExportCommand,
    label: &'static str,
    enabled: bool,
}

impl MenuState {
    fn hint(&self) -> Option<&'static str> {
        self.unsaved_edits.then_some("Save or cancel edits first")
    }
}

/// The menu's groups, top to bottom; the view draws a separator between them
fn entries(state: &MenuState) -> Vec<Vec<Entry>> {
    use ExportCommand::*;
    let group = |items: &[(ExportCommand, &'static str)]| {
        items
            .iter()
            .map(|&(command, label)| Entry {
                command,
                label,
                enabled: state.can_export,
            })
            .collect::<Vec<_>>()
    };
    let mut groups = vec![
        group(&[
            (Loaded(ExportFormat::Csv), "Export CSV"),
            (Loaded(ExportFormat::Sql), "Export SQL"),
            (Loaded(ExportFormat::Json), "Export JSON"),
            (Loaded(ExportFormat::Html), "Export HTML"),
            (Loaded(ExportFormat::Markdown), "Export Markdown"),
        ]),
        group(&[
            (Full(ExportFormat::Csv), "Export All (CSV)"),
            (Full(ExportFormat::Sql), "Export All (SQL)"),
        ]),
        group(&[(Transfer, "Transfer…")]),
    ];
    if let Some(enabled) = state.can_import {
        groups.push(vec![Entry {
            command: ImportCsv,
            label: "Import CSV…",
            enabled,
        }]);
    }
    groups
}

impl Workspace {
    /// The connection an import into the tab's table writes to
    fn import_connection(&self, index: usize) -> Option<String> {
        self.tabs[index]
            .connection_id
            .clone()
            .or_else(|| self.connections.active_connection_id.clone())
    }

    fn export_menu_state(&self, index: usize) -> Option<MenuState> {
        let tab = self.tabs.get(index)?;
        // A running export replaces the menu button with Cancel export
        if tab.export.cancel.is_some() {
            return None;
        }
        let grid = &tab.current_result.grid;
        Some(MenuState {
            can_export: self.can_export(index),
            can_import: tab
                .table_name
                .is_some()
                .then(|| self.import_connection(index).is_some()),
            unsaved_edits: grid.changeset.is_dirty() || grid.editing_cell.is_some(),
        })
    }

    fn run_export_command(&mut self, tab_id: u64, command: ExportCommand, cx: &mut Context<Self>) {
        let index = self.active_tab;
        if self.tabs.get(index).map(|tab| tab.id) != Some(tab_id) {
            return;
        }
        match command {
            ExportCommand::Loaded(format) => self.export_result(index, format, cx),
            ExportCommand::Full(format) => self.export_all_result(index, format, cx),
            ExportCommand::Transfer => self.open_result_transfer(index, cx),
            ExportCommand::ImportCsv => {
                let tab = &self.tabs[index];
                let schema = tab.schema_name.clone().unwrap_or_else(|| "public".into());
                if let (Some(connection), Some(table)) =
                    (self.import_connection(index), tab.table_name.clone())
                {
                    self.open_import_modal(&connection, &schema, &table, cx);
                }
            }
        }
        cx.notify();
    }

    /// The footer's Export button, or Cancel export while a full export runs
    pub(super) fn render_export_button(
        &self,
        index: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = self.theme.clone();
        let button = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(20.0))
            .px_1p5()
            .rounded_xs()
            .text_color(theme.text_secondary)
            .cursor_pointer()
            .hover(move |s| s.bg(theme.bg_surface_hover));
        if self.tabs[index].export.cancel.is_some() {
            return button
                .id("export-cancel")
                .child("Cancel export")
                .on_click(cx.listener(move |this, _, _, cx| this.cancel_full_export(index, cx)))
                .into_any_element();
        }
        let tab_id = self.tabs[index].id;
        let bounds = ScrollHandle::new();
        button
            .id("btn-export-menu")
            .track_scroll(&bounds)
            .child("Export ▾")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.menus.export_menu = Some(ExportMenu {
                        tab_id,
                        button_bounds: bounds.bounds(),
                        viewport_size: window.viewport_size(),
                    });
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    pub(super) fn render_export_menu(
        &mut self,
        menu: ExportMenu,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let viewport = window.viewport_size();
        let is_current = viewport == menu.viewport_size
            && self.tabs.get(self.active_tab).map(|tab| tab.id) == Some(menu.tab_id);
        let state = is_current
            .then(|| self.export_menu_state(self.active_tab))
            .flatten();
        let Some(state) = state else {
            self.menus.export_menu = None;
            return div().into_any_element();
        };
        let theme = self.theme.clone();
        let tab_id = menu.tab_id;
        let mut panel = div()
            .id("export-menu")
            .occlude()
            .flex()
            .flex_col()
            .min_w(px(190.0))
            .max_h(viewport.height - px(WINDOW_MARGIN))
            .overflow_y_scroll()
            .p_1()
            .rounded_md()
            .bg(theme.bg_surface)
            .border_1()
            .border_color(theme.border)
            .shadow_lg()
            .text_size(px(12.0))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menus.export_menu = None;
                cx.notify();
            }));
        if let Some(hint) = state.hint() {
            panel = panel.child(
                div()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_color(theme.text_muted)
                    .child(hint),
            );
        }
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
                    .text_color(if entry.enabled {
                        theme.text_primary
                    } else {
                        theme.text_muted
                    })
                    .child(entry.label);
                panel = panel.child(if entry.enabled {
                    row.cursor_pointer()
                        .hover(|style| style.bg(theme.bg_surface_selected))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.menus.export_menu = None;
                            this.run_export_command(tab_id, command, cx);
                        }))
                } else {
                    row
                });
            }
        }
        // The footer is at the bottom of the window, so the menu opens upwards
        deferred(
            anchored()
                .anchor(Corner::BottomLeft)
                .position(menu.button_bounds.origin)
                .snap_to_window()
                .child(panel),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{ExportCommand, MenuState, entries};
    use crate::workspace::export::ExportFormat::*;

    fn labels(state: &MenuState) -> Vec<(&'static str, bool)> {
        entries(state)
            .into_iter()
            .flatten()
            .map(|entry| (entry.label, entry.enabled))
            .collect()
    }

    #[test]
    fn a_table_menu_holds_every_export_transfer_and_import_command() {
        let state = MenuState {
            can_export: true,
            can_import: Some(true),
            unsaved_edits: false,
        };
        assert_eq!(
            labels(&state),
            [
                ("Export CSV", true),
                ("Export SQL", true),
                ("Export JSON", true),
                ("Export HTML", true),
                ("Export Markdown", true),
                ("Export All (CSV)", true),
                ("Export All (SQL)", true),
                ("Transfer…", true),
                ("Import CSV…", true),
            ]
        );
        let commands: Vec<_> = entries(&state)
            .into_iter()
            .flatten()
            .map(|entry| entry.command)
            .collect();
        assert_eq!(
            commands,
            [
                ExportCommand::Loaded(Csv),
                ExportCommand::Loaded(Sql),
                ExportCommand::Loaded(Json),
                ExportCommand::Loaded(Html),
                ExportCommand::Loaded(Markdown),
                ExportCommand::Full(Csv),
                ExportCommand::Full(Sql),
                ExportCommand::Transfer,
                ExportCommand::ImportCsv,
            ]
        );
        assert_eq!(state.hint(), None);
    }

    #[test]
    fn script_results_have_no_import_and_edits_block_exports_only() {
        let script = MenuState {
            can_export: true,
            can_import: None,
            unsaved_edits: false,
        };
        assert!(
            labels(&script)
                .iter()
                .all(|(label, _)| *label != "Import CSV…")
        );
        let dirty = MenuState {
            can_export: false,
            can_import: Some(true),
            unsaved_edits: true,
        };
        let labels = labels(&dirty);
        assert!(labels[..8].iter().all(|(_, enabled)| !enabled));
        assert_eq!(labels[8], ("Import CSV…", true));
        assert_eq!(dirty.hint(), Some("Save or cancel edits first"));
    }
}
