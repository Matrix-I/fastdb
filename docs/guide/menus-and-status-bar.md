# Menus and status bar

## Menu bar

The menu bar is macOS-only for now: GPUI does not draw menus on Linux. All
shortcuts work on both platforms (see [Keyboard shortcuts](shortcuts.md)).

| Menu | Entries |
| :--- | :--- |
| FastDB | About FastDB, Check for Updates..., Services, Quit FastDB |
| File | Add Connection..., New SQL Script, Close Tab |
| Edit | Cut, Copy, Paste, Select All |
| SQL Editor | Execute SQL Statement, Execute SQL Script, Cancel Query, Format SQL |
| Window | Toggle Navigator, Toggle Theme, Zoom In (Editor), Zoom Out (Editor), Reset Zoom (Editor) |
| Help | Check for Updates..., About FastDB |

- Each File and SQL Editor entry that has a shortcut does what the shortcut
  does. Add Connection and Cancel Query have none. Edit entries act in the
  focused field.
- While a dialog or popup is open, or the navigator search field or an in-place
  cell edit has the keyboard, only Edit entries act. File and SQL Editor entries
  do nothing.
- While a native file panel is open, menu entries act on the workspace window,
  not on the panel. Use the panel's own shortcuts there.
- macOS adds its own items to the Window menu (the window list). It may also add
  items to Edit and Help.

## Status bar

A one-line bar under the workspace shows, from left to right:

- **Connection**: the active tab's connection name; with no tab, or a tab without a
  connection, the navigator's active connection. "No connection" when there is
  none.
- **Transaction**: "Transaction: Auto" or "Transaction: Manual" for the active
  tab.
- **Last result** (right-aligned) for the active tab:
  - "Running… N rows" while a run streams rows.
  - "N rows in X ms" (or "X.XXX s" from one second up). "N+" means more rows can
    be fetched.
  - "N rows affected in X ms" for a statement without a result set. When the
    provider reports no count, it reads "Done in X ms".
  - "Error: <first line>" in the theme's error color. Cancelled and timed-out
    runs show here too. This is the tab's latest error, so it also shows
    messages that are not from a run (for example "Save or Cancel result edits
    before switching results" or a failed session setting). It stays until an
    action on the tab clears it: the next run, a successful save, Commit or
    Rollback, a session setting that applies, or a new cell edit or paste.

After **Fetch next**, the time is that of the last chunk. An editable-result
load shows 0 ms.
