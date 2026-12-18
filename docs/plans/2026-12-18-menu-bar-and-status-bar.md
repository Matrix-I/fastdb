# Menu Bar and Status Bar Implementation Plan
> **For agentic workers:** REQUIRED SUB-SKILL: subagent-driven-strict or executing-plans-strict. Tasks are `### Task N: <name>`; steps use `- [ ]`.

**Goal:** Bring FastDB's window chrome closer to DBeaver's layout and behavior: (a) a fuller native application menu bar (File, Edit, SQL Editor, Window, Help next to the FastDB menu) whose entries run existing features, and (b) a bottom status bar showing the active connection, the transaction mode and the active tab's last result. Layout and behavior only: FastDB's own styling and theme tokens, no DBeaver assets.

**Architecture:** Menu entries dispatch GPUI actions to global handlers (same pattern as `about`/`toggle_theme` in `crates/app/src/main.rs`). Each handler maps its action to a `MenuCommand` through one tested function, then calls `Workspace::run_menu_command`. A command that already has a keyboard shortcut replays that keystroke through `Workspace::handle_key_down` (`crates/app/src/workspace/keyboard.rs:90`), the window's only key listener (`mod.rs:470`; no other `on_key_down` exists in `crates/`), so the menu entry and the key share one path. While a dialog or popup is open, or a field outside the editor holds the keyboard (navigator search field, in-place grid cell edit), only the Edit commands (Cut/Copy/Paste/Select All) replay into it. Every other menu command does nothing (Confirmed Requirement d). The status bar is a fourth cached pane (`panes.rs`) under the body. Its text comes from pure functions over `TabState`, and it is refreshed by workspace notifications and by `Workspace::notify_result`.

**Tech Stack:** Rust 2024, GPUI 0.2.2 (`Cargo.lock:2755`), crates `fastdb-app`, `ui-core`, `ui-editor`.

**Branch:** `feature/menu-bar-status-bar`

**Plan review:** Approved, round 3; rejected: round-1 I2 (part) "make `dialog_open` a flags struct with a pure predicate" → the predicate is a plain OR of `Workspace` fields; a forgotten field sits in reading those fields, which no test can construct without a GPUI `App` (`test-support` not enabled, `crates/app/Cargo.toml:12`), and a flags struct only moves that read into a constructor. Task 5 E2E steps 7–8 exercise it.

## Confirmed Requirements
- The scope is the menu bar and the status bar (user's message: "Menu bar + status bar").
- Layout and behavior should resemble DBeaver's. Use FastDB's own icons and styling and never copy DBeaver assets (stated by the orchestrator for the user).
- User-confirmed in chat on 2026-12-18:
  - (a) The native menu bar is macOS only. GPUI 0.2.2's Linux `set_menus` only stores the menus (`~/.cargo/registry/src/index.crates.io-*/gpui-0.2.2/src/platform/linux/platform.rs:474-478`), and `common.menus` is read only by `get_menus` (`:480-482`). Linux therefore shows no menu bar, while the keyboard shortcuts keep working. The in-window Linux menu is a Scope Map follow-up.
  - (b) Find/Replace is dropped from the menu: `open_script_search` has no caller. The menu contents are File: Add Connection..., New SQL Script, Close Tab. Edit: Cut, Copy, Paste, Select All. SQL Editor: Execute SQL Statement, Execute SQL Script, Cancel Query, Format SQL. Window: Toggle Navigator, Toggle Theme, Zoom In/Out/Reset (Editor). Help: Check for Updates..., About FastDB.
  - (c) The status bar shows the active connection name, the transaction mode ("Transaction: Auto"/"Transaction: Manual") and the active tab's last result. The result reads "Running… N rows", "N rows in X ms" (with "N+" when more can be fetched), "N rows affected in X ms" for DML, or "Error: <first line>". No timezone or locale.
  - (d) While a dialog or popup is open, only Edit entries act; every other File/SQL Editor entry does nothing. The same applies while the navigator search field or an in-place grid cell edit holds the keyboard (`navigator_filter.rs:402-445` swallows every key; `keyboard.rs:469-474,697` commits a cell on any Enter). Reason: a replayed Cmd+Enter would connect (`keyboard.rs:418-420`), open the object browser, or commit the cell instead of executing SQL. Consequence: with About open and a query running, SQL Editor > Cancel Query does nothing until About is closed.
- The remaining Technical Defaults stay pending user confirmation.

## Decision Log
- Scope "menu bar + status bar" → not posted: decided in the user's chat message, and there is no ticket.
- Layout/behavior only, no DBeaver assets → not posted: decided in the user's chat with the orchestrator, and there is no ticket.
- Confirmed Requirements (a)–(d) → not posted: no ticket system, decided in chat. Add one line each to the PR description.
- The Technical Defaults still marked "pending user confirmation" are not decisions yet.

## Scope Map
**Invariant:** every application-menu entry does exactly what its existing control or shortcut does in the current workspace state (and nothing while a dialog blocks it), and the status bar always shows the active tab's connection, transaction mode and latest result.

| Path | Decision |
| :--- | :--- |
| FastDB menu (About, Check for Updates..., Services, Quit) | in (Task 2): moved unchanged into `app_menu::app_menus()`, and a test pins its content |
| File > Add Connection... (`open_new_connection_dialog`, `connections.rs:671`) | in (Tasks 1, 2) |
| File > New SQL Script (Cmd+] path, `keyboard.rs:361-369` → `open_sql_script`, `script_tabs.rs:6`) | in (Tasks 1, 2) |
| File > Close Tab (Cmd+W path, `keyboard.rs:279-292`) | in (Tasks 1, 2) |
| File > Quit | out (Confirmed Requirement (b) lists the menus; Quit stays in the FastDB application menu, as macOS convention has it; that placement is still a pending Technical Default, see the 1–3 note) |
| Edit > Cut / Copy / Paste / Select All (key paths `keyboard.rs:431-468`, `560-599`; `TextCommand::from_key`, `ui-editor/src/text_edit.rs:21-39`) | in (Tasks 1, 2) |
| Edit > Undo / Redo | out (follow-up: replay `UndoKey` shortcuts the same way; outside the requested defaults) |
| Edit > Find/Replace | out (follow-up: `open_script_search` has no caller; `script_search.rs:2` is `#![allow(dead_code)]` and `:48` is its only definition). `docs/guide/sql-editor.md:9` still describes it; Task 5 corrects that |
| SQL Editor > Execute SQL Statement / Execute SQL Script / Format SQL (key paths `keyboard.rs:480-492`) | in (Tasks 1, 2) |
| SQL Editor > Cancel Query (`cancel_running_query`, `query.rs:455`) | in (Tasks 1, 2) |
| Window > Toggle Navigator, Toggle Theme, Zoom In/Out/Reset (existing global handlers, `main.rs:73-138`) | in (Task 2): the existing "View" menu is renamed "Window" |
| Help > Check for Updates..., About FastDB | in (Task 2): the existing actions, also listed in Help as DBeaver does |
| Navigate, Search, Database menus | out (follow-up: outside the requested defaults) |
| Linux in-window menu bar | out (follow-up: GPUI 0.2.2 on Linux only stores menus, see Confirmed Requirement (a)) |
| Key bindings / shortcut glyphs on the new menu entries | out (Technical Default 5: no new `KeyBinding`s) |
| Status bar: active connection (`header_connection_name`, `top_bar.rs:233`) | in (Tasks 3, 4) |
| Status bar: transaction mode (`TabState::manual_transactions`, `tab_state.rs:63`; label `transaction_menu.rs:32`) | in (Tasks 3, 4) |
| Status bar: last result: running rows, rows returned (with "+" when more can be fetched), rows affected for DML (`ResultState::affected_rows`, `tab_state.rs:83`, set only for statements without columns, e.g. `sqlite/mod.rs:186-194`, `postgres/mod.rs:888-891`), error | in (Tasks 3, 4) |
| Status bar: timezone, locale | out (Confirmed Requirement (c)) |
| Status bar refresh on workspace notify (tab switch, connection change, transaction toggle) | in (Task 4): the pane observes the workspace like the other panes (`panes.rs:53`) |
| Status bar refresh on streamed results: every `notify_result` caller (`query.rs:385,403`, `pinned_script.rs:188,210`, `table_transaction.rs:293,329,344`, `query_result_edit.rs:95,181`, `result_search.rs:255`, `diagram_panel.rs:227`) | in (Task 4) |
| Grid viewport height estimate (`data_panel.rs:166`, window height − 180) | in (Task 4): subtract the status bar height |
| Result footer summary (`table_view.rs:525-544`, already shows "N row(s) fetched - X s") | unchanged: it already shows the DBeaver-style summary. The orchestrator's screenshot showed no summary; not investigated |
| Window title (`top_bar.rs:50`) | unchanged (reads `header_connection_name`, whose behavior does not change) |

## Impact Map
| Changed shared symbol | Caller / consumer | Before → after | Verdict |
| :--- | :--- | :--- | :--- |
| `cx.set_menus(...)` contents (`main.rs:210-233`) | macOS menu bar | FastDB + View → FastDB, File, Edit, SQL Editor, Window, Help. "View" becomes "Window" (macOS then treats it as the windows menu, `gpui-0.2.2/src/platform/mac/platform.rs:270-272`) and "Toggle Sidebar" becomes "Toggle Navigator" | intended (Task 2, `menu_bar_lists_menus_in_dbeaver_order`, `every_entry_dispatches_its_action`) |
| `cx.set_menus(...)` on Linux | Linux platform | stored, not drawn → same | unchanged (GPUI `platform/linux/platform.rs:474-482`) |
| `ui_core::actions` (`actions.rs`) | `main.rs:12`, `workspace/mod.rs:121` | new actions added, existing ones untouched | unchanged for existing callers (additive) |
| `Workspace::notify_result` (`mod.rs:729-735`) | the ten callers in the Scope Map | re-renders the table pane → also re-renders the status bar pane | intended (Task 4). Pane notification needs a GPUI `App`, so no unit test; Task 5 E2E step 10 checks it |
| `Panes::new` (`panes.rs:46`) | `mod.rs:445` | three panes → four | intended (Task 4); Task 5 E2E step 10 |
| `Workspace::header_connection_name` visibility (private → `pub(super)`) | `top_bar.rs:50`, `top_bar.rs:260`; new `status_bar.rs` | same behavior | unchanged (visibility only) |
| `transaction_mode_label` visibility (private → `pub(super)`) | `transaction_menu.rs:213`, test `transaction_menu.rs:475-476`; new `status_bar.rs` | same behavior | unchanged (visibility only) |
| Grid viewport height (`data_panel.rs:166`) | `VirtualDataGrid::update_viewport_height`, auto-fetch `is_scrolled_to_bottom` (`data_panel.rs:603`) | window − 180 → window − 180 − 22 | intended (Task 4, `grid_viewport_leaves_room_for_the_status_bar`) |
| `Workspace::render` layout (`mod.rs:600-605`) | modals and menus drawn after the body (`mod.rs:607-693`) | body fills the window → body, then a 22 px status bar | intended (Task 4). Overlays stay absolutely positioned; Task 5 E2E step 10 |

## Existing Data & States
| Pre-existing case | Intended behavior | Task / test |
| :--- | :--- | :--- |
| Restored session tabs (no result yet) | Result summary empty (Idle) | Task 3 `fresh_tab_has_no_result_summary` |
| No saved connections, no tabs | "No connection", no transaction label, empty result | Task 3 `no_connection_and_no_tab_show_placeholders` |
| Tab whose saved connection was deleted (`header_connection_name` returns "") | "No connection" | Task 3 `no_connection_and_no_tab_show_placeholders` (empty name input) |
| Query running in another tab, or a Save/Administration operation on this tab (`operations.rs:41`, `OperationKind`) | Active tab shows its own last result, not "Running" | Task 3 `only_this_tabs_query_or_script_counts_as_running`, `running_flag_shows_live_row_count` |
| Earlier success, then a failed run | Error wins over the old timing | Task 3 `error_replaces_previous_timing` |
| Failed run, then a new run starts (`begin_fetch` clears `last_error`, `tab_state.rs:533`) | Running, then Done | Task 3 `new_run_clears_previous_error` |
| Cancelled or timed-out run (it ends with a stream error, `fail_fetch`, `tab_state.rs:627`) | Shown as "Error: <driver message>" in the error color (default 11) | Task 3 `error_replaces_previous_timing` (same path) |
| DML statement (`CommandComplete { affected_rows: Some(n) }`) | "N rows affected in X ms"; an unknown count shows "Done in X ms" | Task 3 `dml_reports_affected_rows` |
| Paged result with more rows available (`fetch.has_more`) | "200+ rows in X ms", matching the footer's "+" (`table_view.rs:531-535`) | Task 3 `paged_result_marks_more_rows` |
| Fetch next (append run: `begin_fetch(true, true)` resets the time, `tab_state.rs:524`) | Total loaded rows with the last chunk's driver time (default 11) | Task 3 `fetch_next_reports_total_rows_and_last_chunk_time` |
| Editable result load (synthetic `elapsed_ms: 0`, `query_result_edit.rs:85`) | "N rows in 0 ms" (default 11) | Task 3 `completed_run_reports_rows_and_driver_time` covers the formatting; the 0 comes from the caller |
| Table or script tab in Manual mode | "Transaction: Manual" | Task 3 `transaction_label_follows_tab_mode` |
| Dialog or popup open when a menu entry is chosen | Edit commands act in the focused field. Every other command does nothing (Confirmed Requirement d) | Task 1 `edit_commands_replay_inside_dialogs`, `workspace_commands_are_ignored_while_the_workspace_is_blocked`; E2E steps 7–8 |
| Navigator search field focused (`navigator_filter.field_focused`, no popup) | Edit commands act in the field. Every other command does nothing (without this, Cmd+Enter would open the object browser or search, `navigator_filter.rs:413-423`) | Task 1 route tests (blocked = true); `menu_blocked` predicate; E2E step 12 |
| In-place grid cell edit (`grid.editing_cell` on the Data sub-tab, as `keyboard.rs:469-474` routes it) | Edit commands act in the cell. Every other command does nothing (without this, Cmd+Enter commits the cell, `keyboard.rs:697`) | Task 1 route tests; `menu_blocked` predicate; E2E step 13 |
| Column-editor tab open (`tab.column_editor`): `handle_column_key` returns `true` for every key (`column_editor.rs:415-437`) and runs before Cmd+] and Cmd+Enter (`keyboard.rs:349-357`) | New SQL Script, Execute SQL Statement/Script and Format SQL replay into the column editor and do nothing, exactly like the real keys (intended: the same key path) | Task 1 route tests (Keystroke routes); E2E step 15 |
| Typing in the result filter bar (filter suggestions open) or Value-panel format menu open | Not blocking: all menu commands act as their keys do (SQL Editor > Execute re-runs with the filter, like Enter in the bar) | `menu_blocked` predicate excludes them; E2E step 14 |
| SQL editor completion popup open (`ui-editor/src/editor_view.rs:35`, `show_completions`) | Not blocking: the popup ignores Cmd keys (`editor_view.rs:284`), so menu commands act as their keys do (recorded after the execution review, round 1, finding 7) | none: same key path; GUI acceptance |
| Persisted files (`connections.json`, preferences, session) | No format change | none: nothing persisted is added or read |

## Global Constraints
- Project rules: `/Users/dev/Desktop/fastdb/CLAUDE.md` (conventions, user preferences, Implementing, Committing) and `/Users/dev/.claude/CLAUDE.md` (Coding Rules). Do not copy them here; follow them.
- GUI checks: the working-tree `CLAUDE.md` (uncommitted edit, User preferences) now allows Computer Use for GUI checks with the background `app_*` tools. Request access only for FastDB, enter no credentials and touch no real connection data, release the app when done, and report unobserved steps as pending. The committed version still forbids it, so **the orchestrator must confirm with the user which rule applies before Task 5.** If the new rule does not apply, all Task 5 E2E steps stay pending for the user.
- Keep `render` cheap: the status bar formats a few short strings from in-memory state. No I/O, locks or allocation that grows with the data in render (project CLAUDE.md, Conventions).
- No new `KeyBinding`s for menu entries. In GPUI 0.2.2, matched bindings dispatch before key-down listeners (`gpui-0.2.2/src/window.rs:3815-3829`), so a binding would bypass the guards in `keyboard.rs`.
- No DBeaver assets; use `ui_core::theme::Theme` tokens (`bg_surface`, `border`, `text_muted`, `text_error`).
- Per-task commands: `cargo test -p fastdb-app <filter>`, `cargo test -p ui-core`. Per-task gate: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` (CI runs clippy with `-D warnings`, per `docs/plans/2026-11-23-full-feature-test-plan.md` §1).
- Commit policy: commit only when the user asks (both CLAUDE.md files). Each task ends with a `Ready to commit` line and does not run `git commit`. The project wants the plan committed on its own first (`docs: add menu bar and status bar implementation plan`), when the user asks.
- Clean up temporary debug/build artifacts after verification. Keep the runnable binary and the dependency builds (project CLAUDE.md).

## Technical Defaults
1–3. Moved to Confirmed Requirements (a)–(c). Cut is added to Edit (`text_edit.rs:35`; `docs/guide/shortcuts.md` lists Cmd+X), and Quit stays only in the FastDB menu (macOS convention); both are pending user confirmation.
4. Shortcut commands replay the keystroke built with GPUI's `secondary-` prefix (Cmd on macOS, Ctrl elsewhere, `gpui-0.2.2/src/platform/keystroke.rs:143-149`). Reason: one guarded path, so a menu entry can never act differently from its key.
5. New menu entries show no shortcut glyph, because there are no key bindings (see Global Constraints). `docs/guide/shortcuts.md` lists the keys.
6. Edit entries act like their shortcut in whatever area has the keyboard (editor, grid, form field, dialog field). Where the shortcut does nothing, the entry does nothing.
7. The status bar stays visible in the expanded ("focus data") layout. Height 22 px, 11 px text, matching the result footer's text size (`table_view.rs:553`).
8. The elapsed time is the driver-reported `execution_time_ms` (`tab_state.rs:586`), which is deterministic in tests. It shows "X ms" under one second and "X.XXX s" from one second up.
9. The status bar shows "Running" only for `OperationKind::Query | Script` on the active tab. Save/Administration runs are not a result fetch.
10. Moved to Confirmed Requirement (d).
11. **Edge result texts (default pending user confirmation):** a cancelled or timed-out run shows its driver message as an error. Fetch next shows the total loaded rows with the last chunk's time, as the footer does. An editable-result load shows "N rows in 0 ms", because its caller reports a synthetic 0 (`query_result_edit.rs:85`).

## Risks & Rollback
| Risk | Mitigation | Revert |
| :--- | :--- | :--- |
| A future key listener added outside `handle_key_down` makes the menu replay differ from a real key press | Module doc comment in `menu_command.rs` states the contract; Task 1 tests pin each route | Revert Task 1–2 commits; menus return to FastDB + View |
| macOS adds its own items: the "Window" menu becomes NSApp's windows menu (window list, tiling; `mac/platform.rs:270-272`), "Edit" may get Dictation/Emoji, and "Help" may get a search field (macOS behavior, not verified) | Documented in the guide; Task 5 E2E step 1 | Rename the menu |
| Limitation: while a native file panel (Save/Import SQL copy) is key, Edit > Paste and the other entries still dispatch to the Workspace, not to the panel's text field. GPUI menu items without an `os_action` use the `handleGPUIMenuItem:` selector (`gpui-0.2.2/src/platform/mac/platform.rs:342-351`), and `dispatch` targets the workspace window | Documented in the guide; the panel's keyboard shortcuts still work | Revert Task 2 |
| Status bar takes 22 px; grid height estimate drifts | `grid_viewport_height` subtracts it, with a test | Revert Task 4 |
| Status pane re-renders on each streamed batch (benchmarks, million-row streams) | Cached pane with a constant-size render; Task 5 E2E step 10 during a long stream | Revert Task 4 |
| Linux users see no menu bar | Documented (Confirmed Requirement (a)); shortcuts unchanged | none needed |
| Renamed menu "View" → "Window" breaks user habit | Documented in guide pages | Restore the name in `app_menus()` |
| Persisted data / APIs / formats | none: no persisted, public API or file format changes | n/a |

### Task 1: Route menu commands through the workspace key router
**Type:** feature · **Test level:** unit
**Files:**
- Create `crates/app/src/workspace/menu_command.rs`
- Modify `crates/app/src/workspace/mod.rs` (module list lines 11-104; re-exports lines 107-120)

**Interfaces:**
- Consumes: `Workspace::handle_key_down(&mut self, &KeyDownEvent, &mut Context<Self>)` (`keyboard.rs:90`), `Workspace::open_new_connection_dialog(&mut self)` (`connections.rs:671`), `Workspace::cancel_running_query(&mut self, &mut Context<Self>)` (`query.rs:455`), `ui_editor::text_edit::TextCommand::from_key(&Keystroke, bool) -> Option<TextCommand>`
- Produces: `pub enum MenuCommand { AddConnection, NewSqlScript, CloseTab, Cut, Copy, Paste, SelectAll, RunStatement, RunScript, FormatSql, CancelQuery }` (derives `Debug, Clone, Copy, PartialEq, Eq`); `pub(super) enum MenuRoute { Keystroke(&'static str), OpenConnectionDialog, CancelQuery, Ignore }`; `impl MenuCommand { #[cfg(test)] pub const ALL: [MenuCommand; 11]; pub(super) fn route(self, blocked: bool) -> MenuRoute }`; `impl Workspace { pub fn run_menu_command(&mut self, command: MenuCommand, cx: &mut Context<Self>); fn menu_blocked(&self, cx: &App) -> bool }`

- [x] **RED: write the failing tests.** Create `crates/app/src/workspace/menu_command.rs` with only this test module, and add `mod menu_command;` to `crates/app/src/workspace/mod.rs` after `mod keyboard;` (line 44):

```rust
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
        assert_eq!(MenuCommand::CancelQuery.route(false), MenuRoute::CancelQuery);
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
```

- [x] **Run, expect FAIL:** `cargo test -p fastdb-app menu_command` fails to compile with `cannot find type MenuCommand` / `MenuRoute` in `super` (the types do not exist yet).
- [x] **GREEN: implement.** Put this above the test module in `crates/app/src/workspace/menu_command.rs`:

```rust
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
```

Add `pub use menu_command::MenuCommand;` to the re-export block in `crates/app/src/workspace/mod.rs` (after `pub use filter_suggest::FilterSuggest;`, line 109).

- [x] **Run, expect PASS:** `cargo test -p fastdb-app menu_command`: 6 tests pass. `cargo build -p fastdb-app` warns that `run_menu_command` and `menu_blocked` are never used (`ALL` is `#[cfg(test)]`, as the project does for test-only items at `workspace/mod.rs:117-118`). That warning is expected until Task 2 wires them, so run the clippy `-D warnings` gate at the end of Task 2, not here. Run `cargo fmt --all`.
- [x] **Ready to commit:** `crates/app/src/workspace/menu_command.rs crates/app/src/workspace/mod.rs` — "feat(app): route menu commands through the workspace key router" — committed 24fe4e7

### Task 2: Build the application menu bar
**Type:** feature · **Test level:** unit (menu structure, action→command mapping), end-to-end (handler registration; Task 5)
**Files:**
- Modify `crates/ui-core/src/actions.rs` (the `actions!` list)
- Create `crates/app/src/app_menu.rs`
- Modify `crates/app/src/main.rs` (module list lines 5-10; inside the `app.run` closure that starts at line 178: `on_action` calls lines 186-193, `set_menus` lines 210-233)

**Interfaces:**
- Consumes: `MenuCommand` (incl. the test-only `MenuCommand::ALL`), `Workspace::run_menu_command` (Task 1); existing actions `About, CheckForUpdates, Quit, ToggleTheme, ToggleSidebar, ZoomIn, ZoomOut, ResetZoom, RunQuery, CancelQuery, CloseTab` (`actions.rs`)
- Produces: actions `AddConnection, NewSqlScript, CutSelection, CopySelection, PasteClipboard, SelectAllText, RunScript, FormatSql`; `pub fn app_menus() -> Vec<Menu>`; `fn command_for(action: &dyn Action) -> Option<MenuCommand>`; `pub fn register_menu_commands(cx: &mut App)`

- [x] **RED: write the failing tests.** Create `crates/app/src/app_menu.rs` with only this test module, and add `mod app_menu;` to `crates/app/src/main.rs` before `mod assets;` (line 5):

```rust
#[cfg(test)]
mod tests {
    use super::{app_menus, command_for};
    use crate::workspace::MenuCommand;
    use gpui::{Action, Menu, MenuItem};
    use ui_core::actions::{
        About, AddConnection, CancelQuery, CheckForUpdates, CloseTab, CopySelection,
        CutSelection, FormatSql, NewSqlScript, PasteClipboard, Quit, ResetZoom, RunQuery,
        RunScript, SelectAllText, ToggleSidebar, ToggleTheme, ZoomIn, ZoomOut,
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
            assert_eq!(command_for(action.as_ref()), Some(*command), "{}", action.name());
        }
        // Every workspace command is reachable from exactly one action
        for command in MenuCommand::ALL {
            assert_eq!(cases.iter().filter(|(_, c)| *c == command).count(), 1, "{command:?}");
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
                    || app_level.iter().any(|known| action.partial_eq(known.as_ref())),
                "{menu} > {label} has no handler"
            );
        }
    }
}
```

- [x] **Run, expect FAIL:** `cargo test -p fastdb-app app_menu` fails to compile: `cannot find function app_menus` / `command_for` and the unresolved imports `AddConnection`, `NewSqlScript`, `CutSelection`, `CopySelection`, `PasteClipboard`, `SelectAllText`, `RunScript`, `FormatSql` in `ui_core::actions`.
- [x] **GREEN: implement.** In `crates/ui-core/src/actions.rs`, extend the list so it reads:

```rust
use gpui::actions;

actions!(
    fastdb,
    [
        Quit,
        About,
        RunQuery,
        CancelQuery,
        SaveChanges,
        DiscardChanges,
        NewTab,
        CloseTab,
        NextTab,
        PrevTab,
        FocusEditor,
        FocusGrid,
        CommandPalette,
        ToggleSidebar,
        ToggleTheme,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ExportCsv,
        ExportSql,
        CheckForUpdates,
        AddConnection,
        NewSqlScript,
        CutSelection,
        CopySelection,
        PasteClipboard,
        SelectAllText,
        RunScript,
        FormatSql,
    ]
);
```

Put this above the test module in `crates/app/src/app_menu.rs`:

```rust
//! The native application menu bar. GPUI 0.2.2 draws it on macOS only; on Linux
//! `set_menus` stores the menus without showing them.
use crate::workspace::{MenuCommand, Workspace};
use gpui::{Action, App, Menu, MenuItem, SystemMenuType};
use ui_core::actions::{
    About, AddConnection, CancelQuery, CheckForUpdates, CloseTab, CopySelection, CutSelection,
    FormatSql, NewSqlScript, PasteClipboard, Quit, ResetZoom, RunQuery, RunScript,
    SelectAllText, ToggleSidebar, ToggleTheme, ZoomIn, ZoomOut,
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
```

In `crates/app/src/main.rs`, insert `app_menu::register_menu_commands(cx);` right after `cx.on_action(reset_zoom);` (line 193). Replace the whole `cx.set_menus(vec![ ... ]);` statement (lines 210-233) with:

```rust
        cx.set_menus(app_menu::app_menus());
```

Leave the existing `bind_keys` list (lines 194-209) and the free-function handlers unchanged.
- [x] **Run, expect PASS:** `cargo test -p fastdb-app app_menu`: 5 tests pass. `cargo test -p fastdb-app menu_command`: still 6 pass. `cargo test -p ui-core` passes. `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings` is clean: the Task 1 dead-code warnings are gone, and `ALL` is compiled only for tests.
- [x] **Wiring check (cannot be unit-tested):** the mapping is tested (`command_for`), but whether each `on_command::<A>` line is registered on the `App` needs a live GPUI `App`. The crate does not enable GPUI's `test-support` feature, and enabling it is a dependency change that needs the user's approval. Task 5 E2E steps 2–8 click every entry.
- [x] **Ready to commit:** `crates/ui-core/src/actions.rs crates/app/src/app_menu.rs crates/app/src/main.rs` — "feat(app): add File, Edit, SQL Editor, Window and Help menus" — committed aa5a555

### Task 3: Compute the status bar text
**Type:** feature · **Test level:** unit
**Files:**
- Create `crates/app/src/workspace/status_bar.rs`
- Modify `crates/app/src/workspace/mod.rs` (module list: add `mod status_bar;` after `mod staged_cell;`, line 87)
- Modify `crates/app/src/workspace/transaction_menu.rs:32` (visibility only)

**Interfaces:**
- Consumes: `TabState::loaded_rows(&self) -> u64` (`tab_state.rs:497`), `ResultState::{last_error, execution_time_ms, affected_rows}` (`tab_state.rs:81-83`), `FetchState::has_more` (`tab_state.rs:124`), `group_thousands(u64) -> String` (`tab_state.rs:205`), `transaction_mode_label(bool) -> &'static str` (`transaction_menu.rs:32`), `OperationKind` (`operations.rs:5`)
- Produces: `pub(super) const STATUS_BAR_HEIGHT: f32`; `pub(super) enum RowCount { Returned { rows: u64, more: bool }, Affected(u64), Unknown }`; `pub(super) enum ResultSummary { Idle, Running { rows: u64 }, Done { rows: RowCount, elapsed_ms: u64 }, Failed(String) }`; `pub(super) fn owns_result_run(active: Option<(u64, OperationKind)>, tab_id: u64) -> bool`; `pub(super) fn tab_result_summary(tab: &TabState, running: bool) -> ResultSummary`; `pub(super) struct StatusBarText { pub connection: String, pub transaction: Option<String>, pub result: String, pub result_is_error: bool }`; `pub(super) fn status_bar_text(connection: &str, manual_transactions: Option<bool>, result: &ResultSummary) -> StatusBarText`

- [x] **RED: write the failing tests.** Create `crates/app/src/workspace/status_bar.rs` with only this test module, and add `mod status_bar;` to `crates/app/src/workspace/mod.rs` after `mod staged_cell;`:

```rust
#[cfg(test)]
mod tests {
    use super::{ResultSummary, RowCount, owns_result_run, status_bar_text, tab_result_summary};
    use crate::workspace::TabState;
    use crate::workspace::operations::OperationKind;
    use db_wire::{ColumnMeta, DataType, QueryResultPager, StreamEvent};
    use std::sync::Arc;
    use ui_core::theme::Theme;

    fn table_tab() -> TabState {
        let cache = Arc::new(sql_intel::SchemaCache::new().unwrap());
        TabState::table(7, "public", "users", Theme::dark(), cache)
    }

    fn pager() -> Arc<QueryResultPager> {
        Arc::new(QueryResultPager::new(vec![ColumnMeta::new("id", DataType::Int4)]).unwrap())
    }

    /// Streams `rows` single-column rows into a new (non-append) run without completing it
    fn stream_rows(tab: &mut TabState, rows: u64) {
        let pager = pager();
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&pager)));
        for _ in 0..rows {
            pager.append_row(vec![Some(&b"1"[..])]).unwrap();
        }
        tab.apply_stream_event(StreamEvent::PageAppended { total_rows: rows });
    }

    fn complete(tab: &mut TabState, rows: u64, elapsed_ms: u64) {
        stream_rows(tab, rows);
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: rows,
            elapsed_ms,
        });
    }

    fn returned(rows: u64) -> RowCount {
        RowCount::Returned { rows, more: false }
    }

    #[test]
    fn fresh_tab_has_no_result_summary() {
        let tab = table_tab();
        assert_eq!(tab_result_summary(&tab, false), ResultSummary::Idle);
        assert_eq!(status_bar_text("local", Some(false), &ResultSummary::Idle).result, "");
    }

    #[test]
    fn completed_run_reports_rows_and_driver_time() {
        let mut tab = table_tab();
        complete(&mut tab, 2, 15);
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Done {
                rows: returned(2),
                elapsed_ms: 15
            }
        );
        let text = status_bar_text("local", Some(false), &summary);
        assert_eq!(text.result, "2 rows in 15 ms");
        assert!(!text.result_is_error);
    }

    #[test]
    fn running_flag_shows_live_row_count() {
        let mut tab = table_tab();
        stream_rows(&mut tab, 2);
        assert_eq!(
            tab_result_summary(&tab, true),
            ResultSummary::Running { rows: 2 }
        );
        assert_eq!(
            status_bar_text("local", None, &ResultSummary::Running { rows: 2 }).result,
            "Running… 2 rows"
        );
        // Another tab owns the running operation: this tab has no completed result yet
        assert_eq!(tab_result_summary(&tab, false), ResultSummary::Idle);
    }

    #[test]
    fn only_this_tabs_query_or_script_counts_as_running() {
        assert!(owns_result_run(Some((7, OperationKind::Query)), 7));
        assert!(owns_result_run(Some((7, OperationKind::Script)), 7));
        assert!(!owns_result_run(Some((8, OperationKind::Query)), 7));
        assert!(!owns_result_run(Some((7, OperationKind::Save)), 7));
        assert!(!owns_result_run(Some((7, OperationKind::Administration)), 7));
        assert!(!owns_result_run(None, 7));
    }

    #[test]
    fn error_replaces_previous_timing() {
        let mut tab = table_tab();
        complete(&mut tab, 2, 15);
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::Error(
            "relation \"x\" does not exist\nLINE 1: SELECT * FROM x".into(),
        ));
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Failed("relation \"x\" does not exist\nLINE 1: SELECT * FROM x".into())
        );
        let text = status_bar_text("local", Some(false), &summary);
        assert_eq!(text.result, "Error: relation \"x\" does not exist");
        assert!(text.result_is_error);
    }

    #[test]
    fn new_run_clears_previous_error() {
        let mut tab = table_tab();
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::Error("boom".into()));
        complete(&mut tab, 3, 4);
        assert_eq!(
            tab_result_summary(&tab, false),
            ResultSummary::Done {
                rows: returned(3),
                elapsed_ms: 4
            }
        );
    }

    #[test]
    fn dml_reports_affected_rows() {
        let mut tab = table_tab();
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::CommandComplete {
            affected_rows: Some(500),
        });
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 0,
            elapsed_ms: 12,
        });
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Done {
                rows: RowCount::Affected(500),
                elapsed_ms: 12
            }
        );
        assert_eq!(
            status_bar_text("local", None, &summary).result,
            "500 rows affected in 12 ms"
        );
        let one = ResultSummary::Done {
            rows: RowCount::Affected(1),
            elapsed_ms: 3,
        };
        assert_eq!(status_bar_text("local", None, &one).result, "1 row affected in 3 ms");
        let unknown = ResultSummary::Done {
            rows: RowCount::Unknown,
            elapsed_ms: 3,
        };
        assert_eq!(status_bar_text("local", None, &unknown).result, "Done in 3 ms");
    }

    #[test]
    fn paged_result_marks_more_rows() {
        let mut tab = table_tab();
        tab.current_result.fetch.size = 2;
        let pager = pager();
        tab.begin_fetch(true, false);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&pager)));
        pager.append_row(vec![Some(&b"1"[..])]).unwrap();
        pager.append_row(vec![Some(&b"2"[..])]).unwrap();
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 2,
            elapsed_ms: 5,
        });
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Done {
                rows: RowCount::Returned { rows: 2, more: true },
                elapsed_ms: 5
            }
        );
        assert_eq!(status_bar_text("local", None, &summary).result, "2+ rows in 5 ms");
    }

    #[test]
    fn fetch_next_reports_total_rows_and_last_chunk_time() {
        let mut tab = table_tab();
        tab.current_result.fetch.size = 2;
        let first = pager();
        tab.begin_fetch(true, false);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&first)));
        first.append_row(vec![Some(&b"1"[..])]).unwrap();
        first.append_row(vec![Some(&b"2"[..])]).unwrap();
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 2,
            elapsed_ms: 30,
        });
        let next = pager();
        tab.begin_fetch(true, true);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&next)));
        next.append_row(vec![Some(&b"3"[..])]).unwrap();
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 1,
            elapsed_ms: 7,
        });
        assert_eq!(
            tab_result_summary(&tab, false),
            ResultSummary::Done {
                rows: returned(3),
                elapsed_ms: 7
            }
        );
    }

    #[test]
    fn row_counts_and_times_are_readable() {
        let done = |rows, elapsed_ms| {
            status_bar_text(
                "local",
                None,
                &ResultSummary::Done {
                    rows: returned(rows),
                    elapsed_ms,
                },
            )
            .result
        };
        assert_eq!(done(1, 999), "1 row in 999 ms");
        assert_eq!(done(1_234, 1_500), "1,234 rows in 1.500 s");
        assert_eq!(done(0, 0), "0 rows in 0 ms");
    }

    #[test]
    fn no_connection_and_no_tab_show_placeholders() {
        let text = status_bar_text("", None, &ResultSummary::Idle);
        assert_eq!(text.connection, "No connection");
        assert_eq!(text.transaction, None);
        assert_eq!(text.result, "");
        assert!(!text.result_is_error);
    }

    #[test]
    fn transaction_label_follows_tab_mode() {
        let label = |manual| status_bar_text("local", Some(manual), &ResultSummary::Idle).transaction;
        assert_eq!(label(false).as_deref(), Some("Transaction: Auto"));
        assert_eq!(label(true).as_deref(), Some("Transaction: Manual"));
        assert_eq!(status_bar_text("local", None, &ResultSummary::Idle).connection, "local");
    }
}
```

- [x] **Run, expect FAIL:** `cargo test -p fastdb-app status_bar` fails to compile: `cannot find type ResultSummary` / `RowCount` and the functions `status_bar_text` / `tab_result_summary` / `owns_result_run` in `super`.
- [x] **GREEN: implement.** In `crates/app/src/workspace/transaction_menu.rs:32` change `fn transaction_mode_label(manual: bool) -> &'static str {` to `pub(super) fn transaction_mode_label(manual: bool) -> &'static str {`. Put this above the test module in `crates/app/src/workspace/status_bar.rs`:

```rust
//! Bottom status bar: active connection, transaction mode and the active tab's last
//! result, in the place DBeaver shows its status line
use super::*;

pub(super) const STATUS_BAR_HEIGHT: f32 = 22.0;
const MILLIS_PER_SECOND: u64 = 1_000;

/// Rows a finished run produced
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowCount {
    /// Rows a query returned; `more` when another chunk can be fetched
    Returned { rows: u64, more: bool },
    /// Rows a statement without a result set changed
    Affected(u64),
    /// The provider could not report the affected count
    Unknown,
}

/// The active tab's latest result as the status bar reports it
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ResultSummary {
    Idle,
    Running { rows: u64 },
    Done { rows: RowCount, elapsed_ms: u64 },
    Failed(String),
}

/// Whether the active operation (its tab id and kind) is a result fetch of `tab_id`
pub(super) fn owns_result_run(active: Option<(u64, OperationKind)>, tab_id: u64) -> bool {
    active.is_some_and(|(owner, kind)| {
        owner == tab_id && matches!(kind, OperationKind::Query | OperationKind::Script)
    })
}

/// What the status bar reports about `tab`'s current result; `running` is true while
/// `tab` owns the active query or script operation
pub(super) fn tab_result_summary(tab: &TabState, running: bool) -> ResultSummary {
    if running {
        return ResultSummary::Running {
            rows: tab.loaded_rows(),
        };
    }
    let result = &tab.current_result;
    if let Some(error) = &result.last_error {
        return ResultSummary::Failed(error.clone());
    }
    let Some(elapsed_ms) = result.execution_time_ms else {
        return ResultSummary::Idle;
    };
    let rows = match result.affected_rows {
        Some(Some(affected)) => RowCount::Affected(affected),
        Some(None) => RowCount::Unknown,
        None => RowCount::Returned {
            rows: tab.loaded_rows(),
            more: result.fetch.has_more,
        },
    };
    ResultSummary::Done { rows, elapsed_ms }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StatusBarText {
    pub connection: String,
    pub transaction: Option<String>,
    pub result: String,
    pub result_is_error: bool,
}

/// Status bar texts; `manual_transactions` is `None` when no tab is open
pub(super) fn status_bar_text(
    connection: &str,
    manual_transactions: Option<bool>,
    result: &ResultSummary,
) -> StatusBarText {
    StatusBarText {
        connection: if connection.is_empty() {
            "No connection".into()
        } else {
            connection.into()
        },
        transaction: manual_transactions.map(|manual| {
            format!(
                "Transaction: {}",
                super::transaction_menu::transaction_mode_label(manual)
            )
        }),
        result: match result {
            ResultSummary::Idle => String::new(),
            ResultSummary::Running { rows } => format!("Running… {}", row_count(*rows, false)),
            ResultSummary::Done { rows, elapsed_ms } => {
                format!("{} in {}", done_rows(*rows), elapsed_text(*elapsed_ms))
            }
            ResultSummary::Failed(error) => {
                format!("Error: {}", error.lines().next().unwrap_or_default())
            }
        },
        result_is_error: matches!(result, ResultSummary::Failed(_)),
    }
}

fn done_rows(rows: RowCount) -> String {
    match rows {
        RowCount::Returned { rows, more } => row_count(rows, more),
        RowCount::Affected(rows) => format!("{} affected", row_count(rows, false)),
        RowCount::Unknown => "Done".into(),
    }
}

fn row_count(rows: u64, more: bool) -> String {
    let noun = if rows == 1 && !more { "row" } else { "rows" };
    let more = if more { "+" } else { "" };
    format!("{}{more} {noun}", group_thousands(rows))
}

fn elapsed_text(elapsed_ms: u64) -> String {
    if elapsed_ms < MILLIS_PER_SECOND {
        format!("{elapsed_ms} ms")
    } else {
        format!("{:.3} s", elapsed_ms as f64 / MILLIS_PER_SECOND as f64)
    }
}
```

The test path `crate::workspace::operations::OperationKind` resolves because `tests` is a descendant of `workspace` and `OperationKind` is `pub(super)` (`operations.rs:5`).

- [x] **Run, expect PASS:** `cargo test -p fastdb-app status_bar`: 12 tests pass. `cargo test -p fastdb-app transaction_menu` still passes. `cargo build -p fastdb-app` warns that the new status bar items are unused outside tests. That warning is expected until Task 4, so run the clippy `-D warnings` gate at the end of Task 4. Run `cargo fmt --all`.
- [x] **Ready to commit:** `crates/app/src/workspace/status_bar.rs crates/app/src/workspace/mod.rs crates/app/src/workspace/transaction_menu.rs` — "feat(app): summarize connection, transaction mode and last result for a status bar" — committed d4e4e17

### Task 4: Show the status bar under the workspace
**Type:** feature · **Test level:** unit (grid height), end-to-end (pane wiring; Task 5)
**Files:**
- Modify `crates/app/src/workspace/status_bar.rs` (add rendering)
- Modify `crates/app/src/workspace/panes.rs` (whole file, 94 lines)
- Modify `crates/app/src/workspace/mod.rs:600-605` (render body) and `mod.rs:729-735` (`notify_result`)
- Modify `crates/app/src/workspace/top_bar.rs:233` (visibility only)
- Modify `crates/app/src/workspace/data_panel.rs:166` and its test module (`data_panel.rs:610`)

**Interfaces:**
- Consumes: Task 3 functions (`owns_result_run`, `tab_result_summary`, `status_bar_text`, `STATUS_BAR_HEIGHT`); `Workspace::header_connection_name(&self) -> String` (`top_bar.rs:233`); `Operations::active(&self) -> Option<&Operation>` (`operations.rs:31`) with `Operation { tab_id, kind, .. }`
- Produces: `impl Workspace { fn status_bar_state(&self) -> StatusBarText; pub(super) fn render_status_bar(&self) -> gpui::Stateful<gpui::Div> }`; `Panes::status_bar(&self) -> AnyView`; `Panes::notify_status_bar(&self, cx: &mut App)`; `pub(super) fn grid_viewport_height(window_height: f32) -> f32` in `data_panel.rs`

- [x] **RED: write the failing test.** In `crates/app/src/workspace/data_panel.rs`, add to the existing `mod tests` (line 611):

```rust
    #[test]
    fn grid_viewport_leaves_room_for_the_status_bar() {
        // 800 px window: 180 px of chrome above the grid and the 22 px status bar below it
        assert_eq!(super::grid_viewport_height(800.0), 598.0);
        assert_eq!(super::grid_viewport_height(300.0), 200.0);
    }
```

- [x] **Run, expect FAIL:** `cargo test -p fastdb-app grid_viewport_leaves_room` fails to compile: `cannot find function grid_viewport_height in super`.
- [x] **GREEN: implement.**
  1. `crates/app/src/workspace/data_panel.rs`: add near `auto_fetch_allowed` (line 591):

```rust
/// Estimated height of the window chrome above the grid (top bar, tabs, filter, footer)
const GRID_CHROME_HEIGHT: f32 = 180.0;
const MIN_GRID_VIEWPORT: f32 = 200.0;

/// Height the result grid may use in a window of `window_height`
pub(super) fn grid_viewport_height(window_height: f32) -> f32 {
    (window_height - GRID_CHROME_HEIGHT - super::status_bar::STATUS_BAR_HEIGHT)
        .max(MIN_GRID_VIEWPORT)
}
```

     and replace line 166 with:

```rust
                            let available_viewport_h = grid_viewport_height(f32::from(window.viewport_size().height));
```

  2. `crates/app/src/workspace/top_bar.rs:233`: change `fn header_connection_name(&self) -> String {` to `pub(super) fn header_connection_name(&self) -> String {`.
  3. `crates/app/src/workspace/status_bar.rs`: add `use gpui::prelude::FluentBuilder;` below `use super::*;`, and this impl after `elapsed_text`:

```rust
impl Workspace {
    fn status_bar_state(&self) -> StatusBarText {
        let tab = self.tabs.get(self.active_tab);
        let active = self.operations.active().map(|op| (op.tab_id, op.kind));
        let result = tab.map_or(ResultSummary::Idle, |tab| {
            tab_result_summary(tab, owns_result_run(active, tab.id))
        });
        status_bar_text(
            &self.header_connection_name(),
            tab.map(|tab| tab.manual_transactions),
            &result,
        )
    }

    /// One-line bar under the workspace body
    pub(super) fn render_status_bar(&self) -> gpui::Stateful<gpui::Div> {
        let theme = &self.theme;
        let text = self.status_bar_state();
        let error_color = theme.text_error;
        div()
            .id("workspace-status-bar")
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .px_2()
            .bg(theme.bg_surface)
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .child(div().flex_none().child(text.connection))
            .children(text.transaction.map(|label| div().flex_none().child(label)))
            .child(
                div()
                    .ml_auto()
                    .min_w_0()
                    .truncate()
                    .when(text.result_is_error, |result| result.text_color(error_color))
                    .child(text.result),
            )
    }
}
```

  4. `crates/app/src/workspace/panes.rs`:
     - add `use super::status_bar::STATUS_BAR_HEIGHT;` under the `TOP_BAR_HEIGHT` import;
     - add `StatusBar` to `enum PaneKind`;
     - add the render arm `PaneKind::StatusBar => workspace.render_status_bar().into_any_element(),`;
     - add the field `status_bar: Entity<Pane>,` to `Panes` and `status_bar: pane(PaneKind::StatusBar),` to `Panes::new`;
     - update the module doc's first paragraph to say "the navigator, top bar and status bar panes are not dirty";
     - add to the first `impl Panes` block:

```rust
    pub fn status_bar(&self) -> AnyView {
        AnyView::from(self.status_bar.clone()).cached(
            StyleRefinement::default()
                .flex_none()
                .w_full()
                .h(px(STATUS_BAR_HEIGHT)),
        )
    }
```

     and to the second `impl Panes` block:

```rust
    pub(super) fn notify_status_bar(&self, cx: &mut App) {
        self.status_bar.update(cx, |_, cx| cx.notify());
    }
```

  5. `crates/app/src/workspace/mod.rs`: after `root = root.child(body.child(panes.table_view()));` (line 605) add:

```rust
        // 3. Status bar: connection, transaction mode and the last result
        root = root.child(panes.status_bar());
```

     and change `notify_result` (lines 729-735) to:

```rust
    fn notify_result(&self, cx: &mut Context<Self>) {
        if let Some(panes) = &self.panes {
            panes.notify_table(cx);
            // Streamed rows and run outcomes change the status bar's result summary
            panes.notify_status_bar(cx);
        } else {
            cx.notify();
        }
    }
```

- [x] **Run, expect PASS:** `cargo test -p fastdb-app grid_viewport_leaves_room` passes; `cargo test -p fastdb-app` passes (the full app crate, including Tasks 1–3); `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings` is clean (the Task 3 dead-code warnings are gone).
- [x] **Wiring check (cannot be unit-tested):** constructing panes and notifying entities needs a live GPUI `App` (see Task 2). The decisions the pane makes are pure functions tested in Task 3. Task 5 E2E steps 9–10 check placement and refresh after workspace notifications and streamed results.
- [x] **Ready to commit:** `crates/app/src/workspace/status_bar.rs crates/app/src/workspace/panes.rs crates/app/src/workspace/mod.rs crates/app/src/workspace/top_bar.rs crates/app/src/workspace/data_panel.rs` — "feat(app): show a status bar with connection, transaction mode and last result" — committed 0d44679

### Task 5: Verification & Docs
**Type:** docs · **Test level:** full suite + end-to-end (GUI)
**Files:**
- Create `docs/guide/menus-and-status-bar.md`
- Modify `docs/guide/shortcuts.md` (intro lines 1-5)
- Modify `docs/guide/sql-editor.md:9` (Find / Replace bullet)
- Modify `docs/guide/not-built-yet.md` ("Theme and preferences" bullet; new acceptance bullet next to "Workspace header acceptance")
- Modify `README.md:47-54` (documentation index row)

- [x] **RED: n/a.** No executable behavior. Checked by a stated diff review: every menu label and status text in the docs matches `app_menus()` and the Task 3 test strings, and every relative link resolves to an existing file (`ls` each target).
- [x] **Docs.**
  - Create `docs/guide/menus-and-status-bar.md` with:
    - a "Menu bar" section: the six menus and their entries exactly as in `app_menus()`.
      - Each File/SQL Editor entry with a shortcut does what that shortcut does. Edit entries act in the focused field.
      - While a dialog or popup is open, or the navigator search field or an in-place cell edit has the keyboard, only Edit entries act; File and SQL Editor entries do nothing.
      - While a native file panel is open, menu entries act on the workspace window, not the panel (use the panel's shortcuts).
      - macOS adds its own items to the Window menu (window list); it may also add items to Edit and Help.
      - The menu bar is macOS-only for now (GPUI does not draw menus on Linux), while all shortcuts work on both platforms.
    - a "Status bar" section: connection name ("No connection" when none), "Transaction: Auto/Manual" for the active tab, and the result forms:
      - "Running… N rows";
      - "N rows in X ms" / "X.XXX s", with "N+" when more rows can be fetched;
      - "N rows affected in X ms" for statements without a result set ("Done in X ms" when the provider reports no count);
      - "Error: <first line>" in the theme's error color (cancelled and timed-out runs included).
      - Note that after Fetch next the time is the last chunk's time, and that an editable-result load shows 0 ms.
  - `docs/guide/shortcuts.md`: after the intro paragraph add "The same commands are in the macOS menu bar; see [Menus and status bar](menus-and-status-bar.md)."
  - `docs/guide/sql-editor.md:9`: replace the Find / Replace bullet with "- **Find / Replace**: not reachable in this build; the dialog code exists but no toolbar button or menu entry opens it (see [Not built yet](not-built-yet.md))."
  - `docs/guide/not-built-yet.md`: in "Theme and preferences" change "(View menu / `Cmd+Shift+T`)" to "(Window menu / `Cmd+Shift+T`)". After "Workspace header acceptance", add a bullet: "**Menu bar and status bar acceptance.** File, Edit, SQL Editor, Window and Help menus (macOS) and the bottom status bar have automated coverage of their command routing and texts; GUI acceptance is pending. Linux has no menu bar yet; Find/Replace, Undo/Redo and the Navigate, Search and Database menus are not built."
  - `README.md`: add the row `| [Menus and status bar](docs/guide/menus-and-status-bar.md) | macOS menu bar entries and the bottom status bar |` after the Keyboard shortcuts row.
- [x] **Final gate (project and global CLAUDE.md):** — deviated (2026-12-18 execution): step 2 on HEAD a79a138: fmt --check clean, clippy -D warnings clean, `cargo test --workspace` 895 passed / 0 failed, `cargo build` ok. Step 4: the user asked for `./bundle_macos.sh --no-install` instead of `cargo run`; the bundle build was not completed (GUI unreachable), so the debug binary `target/debug/fastdb` ran 8 s with `FASTDB_CONFIG_DIR` in a scratch dir: started, 0 panic/warn/error lines. Step 5: code-review-strict round 1, verdict Needs fixes with 0 Critical, 1 Important (GPUI wiring has no failing test; the plan rejected `test-support`, so it is open for the user and rests on the E2E steps) and 7 Minor (left open for the user). Superseded: the user then approved fixing all round-1 findings (3e3132b, 0c70dcf, see Execution review below). Re-run on 0c70dcf: fmt --check clean, clippy -D warnings clean, `cargo test --workspace` 896 passed / 0 failed. Round 2: Approved with 2 Minor findings left open (this record, which is now fixed, and the guide sentence on when the Error line clears). Step 6: scratch files removed; `dist/` predates this run and holds a running FastDB.app, so it was left in place.
  1. Read the full diff with untracked files (`git status`, `git diff`, and the new files). Check: nothing unrelated, no debug output, TODOs, commented-out code or secrets. `CLAUDE.md`'s pre-existing working-tree edit is not part of this change; do not stage it.
  2. Run and quote the results of `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build`.
  3. CI note: `.github/workflows` runs `cargo test --workspace` on macOS and Ubuntu (per `docs/plans/2026-11-23-full-feature-test-plan.md` §1), so the new unit tests run in CI. No GUI automation exists. Say so in the PR.
  4. Run the app: `cargo run -p fastdb-app`. Confirm that it starts and logs no new warnings or panics.
  5. Self-review per `/Users/dev/.claude/CLAUDE.md` "Before reporting done" step 3, then `code-review-strict` (non-trivial change), then address its findings.
  6. Clean up temporary build/debug artifacts. Keep the runnable binary.
- [ ] **End-to-end check.** — PENDING (2026-12-18): the user allowed Computer Use, but the `request_access` grant for FastDB cannot be approved while the user works over Remote Control. Steps 1–10 and 12–15 were not run and await GUI acceptance; step 11 needs Linux. Who runs it depends on the user's answer (see Global Constraints):
  - If the user confirms the working-tree CLAUDE.md rule, a `qa` agent runs these steps with Computer Use `app_*` tools on FastDB only, with the SQLite sample connection (no credentials). It records what it observed and reports any step it could not observe as pending.
  - Otherwise every step is manual GUI acceptance for the user, reported as pending.

  Steps (macOS):
  1. The menu bar shows FastDB, File, Edit, SQL Editor, Window, Help. macOS adds its window list to Window; note any items it adds to Edit or Help.
  2. File > Add Connection... opens the provider picker.
  3. File > New SQL Script opens or chooses a script (with no connection it opens the connection dialog).
  4. File > Close Tab closes the active tab.
  5. Edit > Cut/Copy/Paste/Select All work in the SQL editor, a connection form field and the grid (copy/paste) exactly as the shortcuts do.
  6. SQL Editor > Execute SQL Statement and Execute SQL Script run like Cmd+Enter and Cmd+Shift+Enter. Cancel Query stops a long query. Format SQL formats.
  7. With the connection dialog open: Execute SQL Statement, Close Tab, Add Connection and Cancel Query do nothing (the dialog stays, no connect attempt), and Edit > Paste pastes into the focused field.
  8. With About open, File > Close Tab leaves both About and the tab as they are. Window entries toggle the navigator and theme and zoom the editor. Help entries open the update check and About.
  9. The status bar sits under the body in dark and light themes and shows the connection and "Transaction: Auto". It switches to "Transaction: Manual" after changing the mode. A DML statement shows "N rows affected". An error shows in red. Switching tabs updates it.
  10. During a long query the status bar shows "Running… N rows" growing, then "N rows in X ms" (or "N+ rows" when paged). The last grid rows stay reachable at the bottom, and auto-fetch still triggers at the end. Context menus and dialogs still draw above the status bar.
  11. On Linux: no menu bar, status bar present, shortcuts unchanged.
  12. With the navigator search field focused (no popup): SQL Editor > Execute SQL Statement, Close Tab and Format SQL do nothing (no object browser opens). Edit > Paste pastes into the field.
  13. While editing a grid cell in place: Execute SQL Statement does nothing (the cell stays in edit). Edit > Copy copies from the cell.
  14. While typing in the result filter bar with suggestions shown: Execute SQL Statement re-runs the query with the filter, like pressing Enter.
  15. With a column-editor tab active: SQL Editor > Execute SQL Statement does nothing, the same as pressing Cmd+Enter there.
- [x] **Ready to commit:** `docs/guide/menus-and-status-bar.md docs/guide/shortcuts.md docs/guide/sql-editor.md docs/guide/not-built-yet.md README.md` — "docs: describe the menu bar and status bar" — committed a79a138 (before the E2E step, which is pending)

## Plan review notes
- Self-review: each requirement maps to a task (menus: Tasks 1–2; status bar: Tasks 3–4; docs: Task 5). Every Scope Map path is in, out with a follow-up, or unchanged with a reason. Every changed Impact Map caller has a test or a named end-to-end step with the reason (GPUI `App` required). Every Existing Data case has a test or a stated default.
- Round 1 (reviewer, opus): Changes required. Findings and fixes:
  - C1 (dialog rule not marked pending) → Technical Default 10 changes the rule so that only Edit commands act behind a dialog. It is marked pending, Task 1 tests are updated, and E2E steps 7–8 cover it.
  - I1 (DML) → `RowCount::Affected`, with a test.
  - I2 → `owns_result_run` and `command_for` are extracted and tested; the `dialog_open` part is rejected (see header).
  - I3 → Default 11, plus tests for fetch next, paged results and errors.
  - I4 → Global Constraints and Task 5 updated; the orchestrator must confirm the rule with the user.
  - M1 → Risks, E2E step 1 and the guide.
  - M2 → `sql-editor.md` fix in Task 5.
  - M3 → Decision Log.
  - M4 → three popups added to `dialog_open`.
  - M5 → "+" marker.
  - M6 → Risks.
  - M7 → line reference fixed.
- Round 2 (reviewer, opus) findings and fixes:
  - The user confirmed defaults 1–3 and 10, which moved to Confirmed Requirements (a)–(d).
  - I1 → `ALL` is `#[cfg(test)]`.
  - I2 → `menu_blocked` adds the navigator search field and in-place cell edit, with Existing Data rows and E2E steps 12–13.
  - I3 → `filter_suggest` and `show_format_menu` removed, with E2E step 14.
  - m1 → the native-panel risk is restated as a limitation.
  - m2 → the Help/Edit text is softened.
  - m3 → the visibility note is shortened.
- Merged to `main` as bac6628 (#43, squash). Follow-up on branch `docs/menu-status-bar-followups`: the round-2 Minor (guide sentence on when the Error line clears) now lists the clearing actions found by `grep -n "last_error = None" crates/app/src` (run, save, Commit/Rollback, session setting, cell edit/paste). Still open: GUI E2E steps 1–15 and the pending Technical Defaults (Cut in Edit, Quit placement, default 11).
- Round 3 (reviewer, opus): Approved; its three Minor findings were applied (stale default references, `menu_command.rs` docs, column-editor Existing Data row).
- Execution review (code-review-strict, reviewer opus), round 1: Needs fixes, 0 Critical, 1 Important, 7 Minor. The user approved fixing all of them. I1 (GPUI wiring could drift): `TabState::cell_edit_holds_keyboard` is now shared by `keyboard.rs` and `menu_blocked`, with a test, and the `workspace_commands!` macro now generates `command_for` and `register_menu_commands` from one table (3e3132b). m2–m5 (guide and ROADMAP wording, plus the non-run `last_error` shown as Error) are in 0c70dcf. m6 (long connection name truncates) and m8 (test placement) are in 3e3132b. m7 (completion popup) is now an Existing Data row.
