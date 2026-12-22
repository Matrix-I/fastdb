# Editor Command Menu and Value Editor Entry Implementation Plan
> **For agentic workers:** REQUIRED SUB-SKILL: subagent-driven-strict or executing-plans-strict. Tasks are `### Task N: <name>`; steps use `- [ ]`.

**Goal:** Make the SQL editor and Value Editor features that lost their entry point in `59e9ae3` usable again, on macOS and Linux, without growing the editor action rail back to its old length.

**Architecture:** One new rail button (`⋯`) opens a popup menu anchored to it, built like the existing transaction mode popup (`crates/app/src/workspace/transaction_menu.rs`): state in `WorkspaceMenus`, rendered by the root view, dismissed on tab or window-size change. A pure function turns a small state struct into the menu's entries, so labels, checks and enabled states are tested without a window. The entries call the existing `Workspace` methods. The Value panel's toolbar gets a **Value editor** button that calls the existing `open_value_editor`.

**Tech Stack:** Rust edition 2024 (`rust-toolchain.toml`), GPUI 0.2.2.

**Branch:** `feature/reconnect-editor-commands` (from `origin/main` at `5a50cba`).

**Plan review:** Approved, round 3 (round 3 confirmed one fix from round 2); rejected: none

## Confirmed Requirements

User answers in chat, 2026-12-22:

1. The SQL commands go into a menu opened by one `⋯` button on the editor rail. The old per-command rail buttons do not come back.
2. The menu holds Find/Replace, Comment/Uncomment, Indent, Outdent, Snippets, History, Execution log, Import SQL copy, Save SQL copy, and also Timeout, Rename/Delete script and Database/Schema.
3. The Value Editor opens only from the Value panel. The grid's right-click menu does not change.
4. `Cmd/Ctrl+F` opens Find/Replace and `Cmd/Ctrl+/` toggles comments, only while the SQL editor has the keyboard.

## Decision Log

- Decisions 1–4 → not posted: the project has no ticket for this work; they go into the PR description.

## Scope Map

Invariant: every SQL editor command and the Value Editor that `docs/guide` describes, and that `59e9ae3` disconnected, can be reached from the UI.

| Path | Status |
| --- | --- |
| Find/Replace, Comment, Indent, Outdent, Snippets, History, Execution log, Import SQL copy, Save SQL copy | in (Task 1) |
| Timeout, Rename, Delete, Database, Schema | in (Task 1) |
| `Cmd/Ctrl+F`, `Cmd/Ctrl+/` | in (Task 2) |
| Value Editor | in (Task 3) |
| `recall_history` while a grid cell edit is open: it moves the keyboard to the editor without committing the cell | in (Task 1): reachable again, so it uses the same guard as the snippet dialog |
| Connections search field keeps the keyboard after a click in the SQL editor, so dialogs and shortcuts opened from there would not get the keys (`navigator_filter_key` runs before `route_dialog_key`) | in (Task 1): it would make Find / Replace unusable in that state |
| `toggle_history` unwraps `connection_id` | in (Task 1): reachable again, must not panic |
| Isolation and Autocommit dialogs (`choose_session_isolation`, `choose_session_autocommit`) | out (follow-up: the toolbar's transaction menu replaced them; the guide still describes the dialogs; outside requested scope) |
| Explicit Begin button (acceptance case T02) | out (follow-up; outside requested scope: the user was not offered it, Manual mode begins implicitly) |
| Run script rail button | none: `Cmd/Ctrl+Shift+Enter` and the macOS menu reach it |
| macOS SQL Editor menu entries for these commands | out (user chose the rail menu) |
| Grid right-click entry for the Value Editor | out (user excluded) |
| `Ctrl+Q` is ignored while the Value Editor is open (`keyboard.rs:137`) | out (follow-up; existing behavior of the modal: Escape closes it first) |

## Impact Map

| Changed shared symbol | Caller | Before / after | Verdict |
| --- | --- | --- | --- |
| `WorkspaceMenus` gains `script_menu` | constructor in `mod.rs:369` | field added | intended (Task 1, compiler) |
| `Workspace::menu_blocked` | macOS menu commands | with the new popup open, File/SQL Editor commands are ignored, as for the transaction popup | intended (Task 1; Task 4 end-to-end step 1) |
| `Workspace::handle_workspace_key_down` | every key press | new popup open: Escape closes it and other keys are swallowed, except Quit, theme toggle and editor zoom, which run earlier; script editor focused: two new shortcuts. Both keys did nothing in the editor before (`TextCommand::from_key` returns `None` for unknown command keys, `text_edit.rs:51-62`) | intended (Task 2 test; popup by Task 4 end-to-end step 1) |
| `Cmd/Ctrl+Shift+F` (Format) | `keyboard.rs:514-520` | runs before the editor branch; the new shortcut also refuses Shift | unchanged (Task 2 test pins it) |
| `LineCommand` gains `Debug, PartialEq, Eq` | `script_lines.rs` | derives only | unchanged |
| `recall_history` | History list click | an open cell edit is now committed (staged) by the click, as by any click into the editor; when the commit fails, nothing is inserted and the cell keeps its error | intended (commit: Task 4 end-to-end step 8; refusal: `a_failed_commit_keeps_the_editor_open_with_the_typed_text` in `data_edit.rs`, not observable in the GUI without an unreadable spill page) |
| Left press on the SQL editor or its rail (`capture_any_mouse_down`, `script_view.rs:108-114`) and `recall_history` | editor, rail and History list clicks | also take the keyboard from the Connections search field and close its mode menu, as `select_grid_cell` does; before, that field kept receiving the keys | intended (Task 4 end-to-end step 6) |
| `focus_script_editor` | `script_editor_pick` (also on drags), snippet and parameter dialogs | not changed: a drag that starts in the search field and crosses the editor must not move the keyboard, or the next key would replace the dragged SQL selection | unchanged (Task 4 end-to-end step 6) |
| `open_value_editor` | none today | its cell checks move to `can_open`, same conditions | unchanged (Task 3 test) |

## Existing Data & States

| Case | Intended behavior | Covered by |
| --- | --- | --- |
| An operation is running anywhere in the workspace | Timeout, Rename, Delete, Database and Schema are disabled; text, History, Execution log, Import and Save stay available, as on the old rail | Task 1 test |
| Script file move in progress (`file_busy`) | Text, file and context entries are disabled; the two shortcuts do nothing (`keyboard.rs:612`) | Task 1 test |
| SQL file or context dialog open (`script_file_dialog_busy`) | Import, Save copy, Database and Schema are disabled | Task 1 test |
| Temporary tab opened by **Database…** (no file) | Rename and Delete are disabled, Save SQL copy works | Task 1 test |
| Provider without the selector (SQLite both; MySQL Schema; SQL Server Schema; Oracle and Db2 Database), or a disconnected tab | Database/Schema disabled | Task 1 test |
| Schema with an open transaction | Entry stays enabled; the existing message "Commit or Rollback before changing schema" explains the refusal | unchanged code in `session_context.rs` |
| Popup open while the tab or window size changes | Popup closes | Task 1 test |
| Value panel with no cell, a cell being edited in place, a row marked for deletion | **Value editor** is disabled | Task 3 test |
| Read-only result | The editor opens read-only, as it already does | unchanged (`value_editor.rs`, `writable`) |

## Global Constraints

- Rules: `CLAUDE.md` (project) and `~/.claude/CLAUDE.md`. Commit only when asked: tasks end with "Ready to commit", no `git commit`.
- No heavy work in `render`: menu entries are a small fixed list.
- Verification: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- When a step removes an `allow(dead_code)` attribute and the compiler then reports an item that is still unused, put `#[allow(dead_code)]` on that item only and list it in the task report. Delete nothing.

## Technical Defaults

- Timeout is five checked entries (Off, 5 s, 30 s, 60 s, 300 s) instead of a cycling button — a popup closes on click, so cycling would need one reopening per step. Same values and same `timeout_index`.
- Unavailable entries are shown disabled, not hidden — matches the transaction popup.
- The `⋯` button stays visible while a query runs — its text commands work during a run, as they did on the old rail.
- The popup opens to the right of the button, is kept inside the window by `snap_to_window`, and scrolls when the window is shorter than the menu.
- Choosing an entry first commits an open grid cell edit through `focus_script_editor(true)`; if that fails, the command does not run and the cell keeps its error — the same rule as clicking the rail.
- Shortcut hints read `⌘F` on macOS and `Ctrl+F` elsewhere.
- The `/` shortcut ignores Shift, because some keyboard layouts need it to type `/`.

## Risks & Rollback

- The popup handles keys before other handlers → it only takes keys while open, and `Cmd/Ctrl+Q` still runs first → revert the branch.
- No persisted data, API or format changes; the script file, history and snippet code is unchanged apart from the two History guards, and a click in the SQL editor now also takes the keyboard from the Connections search field.
- Platform gap: GPUI windows are not testable in this crate (`test-support` is not enabled), so clicks, popup placement and file dialogs need the end-to-end pass in Task 4 on macOS; Linux stays pending.

### Task 1: Editor command menu

**Type:** feature · **Test level:** unit (no database, network or file boundary is added; the called commands keep their own tests)

**Files:** create `crates/app/src/workspace/script_menu.rs`; modify `mod.rs` (module list near line 74, constructor near 374, render near 626), `workspace_state.rs:22-28`, `script_view.rs:31-85` (rail), `108-114` (press handler) and `474-492` (new helper), `script_tools.rs` (symbols, explanations, attributes, `toggle_history`, `recall_history`, rail test), `script_lines.rs:1-11`, `keyboard.rs` (before `navigator_filter_key`), `menu_command.rs:131`, and the `allow(dead_code)` attributes in `script_search.rs`, `script_files.rs`, `snippet_modal.rs`, `query_history.rs`, `session_context.rs`, `tab_state.rs`. All under `crates/app/src/workspace/`.

**Interfaces:**
- Consumes: `open_script_search(cx)`, `edit_script_lines(LineCommand, cx)`, `open_snippet_modal(cx)`, `toggle_history(cx)`, `import_script_file(cx)`, `save_script_copy(cx)`, `choose_sql_context(u64, ContextKind, &mut Window, cx)`, `open_script_action(bool, cx)`, `focus_script_editor(bool) -> bool`, `execution_busy(cx) -> bool`, `execution_log::TIMEOUT_SECONDS`.
- Produces: `ScriptCommand` (enum, `Copy + PartialEq + Debug`), `ScriptMenu`, `Workspace::open_script_menu(u64, Bounds<Pixels>, Size<Pixels>)`, `Workspace::render_script_menu(ScriptMenu, &Window, &mut Context<Self>)`, `WorkspaceMenus::script_menu: Option<ScriptMenu>`.

- [x] **Write the failing tests.** Create `script_menu.rs` with only this test module, and add `mod script_menu;` after `mod script_lines;` in `mod.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::{Entry, MenuState, ScriptCommand, ScriptMenu, entries};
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
```

In `script_tools.rs`, add `"More…",` to the `labels` array of `every_rail_symbol_has_a_descriptive_explanation`.

- [x] **Run:** `cargo test -p fastdb-app script_menu`. Expect a compile failure: `Entry`, `MenuState`, `ScriptCommand`, `ScriptMenu`, `entries` and `TIMEOUT_LABELS` do not exist.

- [x] **Implement the menu.** In `script_lines.rs`, change the derive on `LineCommand` to `#[derive(Clone, Copy, Debug, PartialEq, Eq)]`. Put this above the test module in `script_menu.rs`:

```rust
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
        self.menus.script_menu = Some(ScriptMenu {
            tab_id,
            button_bounds,
            viewport_size,
        });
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
                panel = panel.child(
                    div()
                        .flex_none()
                        .h(px(1.0))
                        .my_1()
                        .mx_1()
                        .bg(theme.border),
                );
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
```

- [x] **Wire the state and rendering.** `workspace_state.rs`: add `pub script_menu: Option<super::script_menu::ScriptMenu>,` after `tx_menu`. `mod.rs`: add `script_menu: None,` after `tx_menu: None,` and, after the `tx_menu` render block:

```rust
        if let Some(menu) = self.menus.script_menu.clone() {
            root = root.child(self.render_script_menu(menu, window, cx));
        }
```

`menu_command.rs`: add `|| self.menus.script_menu.is_some()` after the `tx_menu` line in `menu_blocked`.

- [x] **Add the rail button.** In `script_tools.rs`, add `"More…" => "⋯",` to `rail_symbol` and `"More…" => "More commands: find, comment, snippets, history, log, timeout and script files",` to `rail_explanation`. In `render_script_view` (`script_view.rs`), before `let toolbar`, add:

```rust
        let menu_tab_id = self.tabs[tab_idx].id;
        let more_bounds = ScrollHandle::new();
```

After `.cursor_default()` on the rail, add:

```rust
            // The popup is anchored to a button that scrolling moves away
            .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                if this.menus.script_menu.take().is_some() {
                    cx.notify();
                }
            }))
```

and end the rail's builder chain, after the "Open plan JSON…" block, with:

```rust
            .child(
                tool("More…")
                    .id("btn-script-more")
                    .track_scroll(&more_bounds)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let more_bounds = more_bounds.clone();
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_script_menu(
                                    menu_tab_id,
                                    more_bounds.bounds(),
                                    window.viewport_size(),
                                );
                                cx.notify();
                            }
                        }),
                    ),
            );
```

- [x] **Close it with Escape.** In `handle_workspace_key_down` (`keyboard.rs`), directly before `if self.navigator_filter_key(&event.keystroke, cx)`:

```rust
        // Before the text handlers: Escape closes the popup and keeps the editor's selection
        if self.menus.script_menu.is_some() {
            if event.keystroke.key == "escape" {
                self.menus.script_menu = None;
                cx.notify();
            }
            return;
        }
```

- [x] **Take the keyboard from the Connections search field.** In `script_view.rs`, next to `focus_script_editor`:

```rust
    /// Takes the keyboard from the Connections search field, which gets keys before the
    /// editor and its dialogs. Call it for clicks only: a drag that starts in that field and
    /// crosses the editor must leave the keyboard where it is.
    pub(super) fn blur_navigator_filter(&mut self) {
        self.navigator_filter.field_focused = false;
        self.navigator_filter.menu_open = false;
    }
```

In the editor container's `capture_any_mouse_down` handler, replace `this.focus_script_editor(true);` with:

```rust
                    if this.focus_script_editor(true) {
                        this.blur_navigator_filter();
                    }
```

- [x] **Harden the two History paths.** In `toggle_history` (`script_tools.rs`), replace the body up to and including the `let receiver` line with:

```rust
        let Some(tab) = self.tabs.get_mut(self.active_tab).filter(|t| t.is_script()) else {
            return;
        };
        let Some(connection_id) = tab.connection_id.clone() else {
            return;
        };
        tab.show_history = !tab.show_history;
        if !tab.show_history {
            cx.notify();
            return;
        }
        let id = tab.id;
        let receiver = self.query_history.list(connection_id);
```

In `recall_history`, before its `let Some(tab)`:

```rust
        // A cell editor can be open below the list: commit it first and insert nothing when
        // that fails, so keys and text stay together.
        if !self.focus_script_editor(true) {
            cx.notify();
            return;
        }
        self.blur_navigator_filter();
```

- [x] **Remove the `allow(dead_code)` attributes of the reconnected code:** the file-level ones in `script_lines.rs`, `script_search.rs`, `script_files.rs`, `snippet_modal.rs`, `query_history.rs` and `session_context.rs`; those on `edit_script_lines`, `toggle_history` and `open_script_action` in `script_tools.rs`; those on `script_file_dialog_busy` and `database_script` in `tab_state.rs`.

- [x] **Run:** `cargo test -p fastdb-app script_menu` and `cargo test -p fastdb-app rail_tests`: PASS. Then `cargo clippy -p fastdb-app --all-targets -- -D warnings`: exit 0.

- [x] Ready to commit: the files above — "feat(app): reach sql editor commands from a rail menu"

### Task 2: Find and comment shortcuts

**Type:** feature · **Test level:** unit

**Files:** modify `crates/app/src/workspace/keyboard.rs` (script editor branch near line 611, tests).

**Interfaces:** Consumes `ScriptCommand` and `LineCommand` from Task 1. Produces `fn editor_shortcut(key: &Keystroke) -> Option<ScriptCommand>`.

- [x] **Write the failing test** in `keyboard.rs`'s `tests` module:

```rust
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
```

- [x] **Run:** `cargo test -p fastdb-app find_and_comment_shortcuts`. Expect a compile failure: `editor_shortcut` does not exist.

- [x] **Implement.** Above `impl Workspace` in `keyboard.rs`:

```rust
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
```

with `use super::script_lines::LineCommand;` and `use super::script_menu::ScriptCommand;` among the file's imports. In the `tab.is_script() && tab.editor_focused` branch, directly after the `if tab.file_busy { return; }` block:

```rust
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
```

- [x] **Run:** `cargo test -p fastdb-app keyboard`: PASS. The branch itself needs a live `Workspace`, which this crate cannot build in a test; Task 4 checks both keys in the app.

- [x] Ready to commit: `keyboard.rs` — "feat(app): add find and comment shortcuts to the sql editor"

### Task 3: Value Editor button in the Value panel

**Type:** feature · **Test level:** unit

**Files:** modify `crates/app/src/workspace/value_editor.rs` (`open_value_editor`, tests) and `value_panel.rs` (toolbar in `render_value_panel`).

**Interfaces:** Produces `pub(super) fn can_open(tab: &TabState) -> bool` in `value_editor.rs`. Consumes `open_value_editor(cx)`.

- [x] **Write the failing test** in `value_editor.rs`'s `tests` module:

```rust
    #[test]
    fn value_editor_opens_only_for_a_loaded_cell_that_is_not_being_edited_or_deleted() {
        use super::super::TabState;
        use ui_core::theme::Theme;
        use ui_grid::{GridSelection, VirtualDataGrid};

        let pager = read(Some(b"note"), DataType::Text, DbDriverKind::Postgres).pager;
        let mut tab = TabState::blank(1);
        assert!(!super::can_open(&tab), "no result");
        tab.current_result.grid = VirtualDataGrid::new(Some(pager), Theme::dark());
        assert!(!super::can_open(&tab), "no selection");

        tab.current_result.grid.selection = GridSelection::single(0, 0);
        assert!(super::can_open(&tab));

        tab.current_result.grid.selection = GridSelection::single(1, 0);
        assert!(!super::can_open(&tab), "row out of range");
        tab.current_result.grid.selection = GridSelection::single(0, 1);
        assert!(!super::can_open(&tab), "column out of range");

        tab.current_result.grid.selection = GridSelection::single(0, 0);
        tab.current_result.grid.editing_cell = Some(ui_grid::CellEdit {
            row: 0,
            col: 0,
            text: "typing".into(),
            caret: 6,
            anchor: None,
        });
        assert!(!super::can_open(&tab), "cell edited in place");
        tab.current_result.grid.editing_cell = None;

        tab.current_result.grid.changeset.deleted_rows.insert(0);
        assert!(!super::can_open(&tab), "deleted row");
    }
```

- [x] **Run:** `cargo test -p fastdb-app value_editor_opens_only`. Expect a compile failure: `can_open` does not exist.

- [x] **Implement `can_open`** above `impl Workspace` in `value_editor.rs`:

```rust
/// Whether the focused grid cell can be shown in the Value Editor
pub(super) fn can_open(tab: &TabState) -> bool {
    let grid = &tab.current_result.grid;
    let (Some(focus), Some(pager)) = (grid.selection.focus, grid.pager.as_ref()) else {
        return false;
    };
    if grid.editing_cell.is_some()
        || focus.row >= grid.row_count()
        || focus.col >= pager.columns.len()
    {
        return false;
    }
    let row = grid.changeset.resolve_row(focus.row);
    !matches!(row, RowRef::Fetched(row) if grid.changeset.is_deleted(row))
        && StagedCell::lookup(&grid.changeset, row, focus.col).is_some()
}
```

In `open_value_editor`: remove its `#[allow(dead_code)]`; after `let Some(tab) = self.tabs.get(index) else { return; };` add `if !can_open(tab) { return; }`; delete the now duplicate `editing_cell`/`row_count` check and the `is_deleted` check.

- [x] **Add the button.** In `render_value_panel`, before the toolbar is built:

```rust
        let can_open_editor = self
            .tabs
            .get(active_tab_idx)
            .is_some_and(super::value_editor::can_open)
            && !self.operations.is_running()
            && self.tab_session(active_tab_idx).driver.is_some();
```

and after the `btn-value-copy` child, in the same group:

```rust
                        .child({
                            let button =
                                toolbar_button("btn-value-editor", "Value editor", &theme)
                                    .w_auto()
                                    .flex_none()
                                    .px_1p5()
                                    .text_size(px(11.0));
                            if can_open_editor {
                                button.on_click(
                                    cx.listener(|this, _, _, cx| this.open_value_editor(cx)),
                                )
                            } else {
                                button.opacity(0.4).cursor_default()
                            }
                        }),
```

- [x] **Run:** `cargo test -p fastdb-app value_editor`: PASS. `cargo clippy -p fastdb-app --all-targets -- -D warnings`: exit 0.

- [x] Ready to commit: both files — "feat(app): open the value editor from the value panel"

### Task 4: Verification & Docs

**Progress (2026-12-22):** Tasks 1–3 are committed. After them, `cargo test -p fastdb-app` passed (536) and `cargo fmt --all --check` and workspace clippy were clean; the other crates are unchanged since a green baseline. The documentation steps and the full gate below are done. Still open: the end-to-end check in the app. The independent review of the whole branch asked for fixes (completion popup over the dialogs, a test for the menu's keys, guide text about Begin); its result is in the PR description. Live provider tests were skipped (no `FASTDB_TEST_*` variables). Outside the Bash sandbox only: one db-wire socket test and two updater tests fail inside it.

**Type:** docs · RED: n/a — no executable behavior, checked by diff review against the menu labels in Task 1

**Files:** `docs/guide/sql-editor.md`, `docs/guide/type-handling.md`, `docs/guide/not-built-yet.md`, `docs/ROADMAP.md` (P1-03 line).

- [x] **`sql-editor.md`:** — deviated: says Explain and Analyze depend on the provider, and that Escape first clears a selection in the Find field, then closes the dialog, as the code does
  - Editor action rail (line 3): say the rail holds Execute/Cancel, Explain, Analyze, Open plan JSON and **More… (⋯)**; the ⋯ menu lists Find / Replace, Comment / Uncomment, Indent, Outdent, Snippets, History, Execution log, Timeout, Database, Schema, Import SQL copy, Save SQL copy, Rename and Delete; unavailable entries are dimmed; Escape or a click outside closes it. Drop "current Timeout/Autocommit settings" from the hover sentence.
  - Snippets (line 6), External SQL files, Line editing, Database…/Schema…, History, Rename/Delete, Execution log: name the ⋯ menu as the place to open them where the text says toolbar.
  - Find / Replace: replace the "not reachable" text with: opened from the ⋯ menu or `Cmd/Ctrl + F` while the SQL editor has the keyboard; literal and case-sensitive; Next wraps; Replace changes the selected match; Replace All is one undo step; Escape closes.
  - Line editing: add `Cmd/Ctrl + /` for Comment / Uncomment.
  - Timeout: replace "cycles through" with "offers", and say the ⋯ menu marks the current choice.
- [x] **`type-handling.md`** (line 11; deviated: the page also says the button is dimmed while the tab is disconnected): "Select a loaded grid cell, open the **Panels** side panel and click **Value editor** in the Value toolbar." Add that the button is dimmed while a cell is edited in place, for a row marked for deletion, or while an operation runs.
- [x] **`not-built-yet.md`** (deviated: the new bullet names only what the tests cover; the button's running-operation and disconnected conditions have no test): in the menu bar bullet, change "Find/Replace, Undo/Redo" to "menu entries for Find/Replace and Undo/Redo"; add a bullet "**SQL editor command menu and Value Editor acceptance.** The ⋯ menu, `Cmd/Ctrl + F`, `Cmd/Ctrl + /` and the Value panel's **Value editor** button have automated coverage of their entries and enabled states; desktop acceptance is pending."
- [x] **`ROADMAP.md`** P1-03 (deviated: the same line now calls comment and indent ⋯ menu actions, not toolbar actions; `shortcuts.md` gained the two shortcuts, which this plan had left out): replace ", but nothing opens it in this build" with ", opened from the editor's ⋯ menu or `Cmd/Ctrl+F`".
- [x] **Full gate** (1,110 tests passed; 3 of them only outside the Bash sandbox; live provider tests skipped): run `cargo fmt --all`, then `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`; read the whole diff, this file included.
- [ ] **End-to-end check in the app** (`cargo run -p fastdb-app`, SQLite file with a table holding a text and a BLOB column; steps 4 and 8 also need a disposable PostgreSQL). Expected evidence per step; report every step that could not be observed as pending:
  1. ⋯ opens the menu beside the rail; Escape, an outside click, scrolling the rail and resizing the window close it. With text selected in the editor, Escape closes the menu and keeps the selection. While the menu is open, typing a letter and `Cmd/Ctrl+Enter` do nothing, and on macOS SQL Editor > Format SQL and File > Close Tab do nothing; after Escape they work again.
  2. Each entry acts: Find / Replace dialog, `-- ` toggled, four spaces added and removed, snippet inserted, history entry inserted at the caret, log panel shown and hidden, SQL file imported to a new script, copy saved, script renamed, script moved to `.trash`.
  3. Timeout 5 s stops a recursive CTE that runs longer; the menu marks "Timeout: 5 s" on reopening.
  4. On SQLite, Database… and Schema… are dimmed; on PostgreSQL or MySQL, Database… opens a tab in which Rename and Delete are dimmed.
  5. While a long statement runs, Timeout, Rename and Delete are dimmed.
  6. `Cmd/Ctrl+F` and `Cmd/Ctrl+/` work in the editor and do nothing in the result grid; `Cmd/Ctrl+Shift+F` still formats. After typing in the Connections search field, a click in the SQL editor moves typing and both shortcuts to the editor; opening Find / Replace from the ⋯ menu then types into the dialog. A click in the SQL editor also closes the search field's mode menu. Dragging a selection from the search field across the SQL editor leaves the keyboard in the search field.
  7. Value editor: edit a text cell, Apply, Save, and read the value back with a new query; same for the BLOB cell in hex; the button is dimmed for a row marked for deletion.
  8. PostgreSQL only: show History, use **Load editable result**, start editing a cell in place and type a new value, then click a History entry. The value is staged, the cell editor closes, the SQL is inserted at the caret and the next key goes to the SQL editor.
  - QA 1 at c3c37ad34aac8aea2064c965bcd69d603fedbe9d: PASS 0 / FAIL 0 / NOT RUNNABLE 8. All 8 steps are pending: nothing available could send mouse or keyboard input to the window, and steps 4 and 8 also need a PostgreSQL. The app started with an empty config directory and ran for 22 s without a panic. Not repeated after the review fixes for the same reason. Asked whether to test by hand or record the steps as pending, the user answered on 2026-12-22 to go on to the PR and the merge.
- [x] CI runs the new unit tests through `cargo test --workspace` (`.github/workflows/ci.yml`); the end-to-end steps are manual and the PR description says which were run.
- [x] Ready to commit: docs and this plan — "docs: describe the sql editor command menu and value editor button"
