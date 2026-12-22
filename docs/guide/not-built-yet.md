# Not built yet

- **Software update acceptance.** Desktop verification of signed package installation and manual installer actions is pending on Linux and macOS. See [Software updates](updates.md).

- **Navigator bulk actions.** Shift+click range selection and Escape clearing are implemented; the user accepted the selection behavior. Context-menu actions still apply only to the clicked target; bulk context-menu actions are not implemented.

- **Transaction log acceptance.** The transaction toolbar controls (`T`/arrow for the mode menu, `Auto`/`Manual` box and clock button for the session-only Transaction log) and bounded disk-backed log modal have automated coverage; manual GUI acceptance is pending.

- **Workflow acceptance.** The SQLite, PostgreSQL and MySQL data paths have automated coverage. The PostgreSQL Linux X11 smoke verified the staged-edit guards, script autosave, and GUI save-failure recovery. Native macOS Quit and About cases and the full PostgreSQL release acceptance remain pending. See the [desktop case record](../WORKFLOW_ACCEPTANCE.md#postgresql-desktop-smoke-follow-up-2026-11-23).

- **Copy failure acceptance.** `Cmd/Ctrl + C`, Edit > Copy and the text view's **Copy** fail on an unreadable spilled page with a footer message; desktop acceptance is pending.

- **Table transactions acceptance.** Table tabs own dedicated physical sessions with Auto-Commit and Manual modes, Save/Commit/Rollback transaction boundaries, read-your-writes, and batch savepoint recovery; manual GUI verification is pending.

- **Workspace header acceptance.** Separate title/toolbar/tab rows, always-visible transaction controls (Commit/Rollback disabled in Auto-Commit) and button-anchored menus are implemented; native dragging/zoom, narrow-window scrolling and popup placement await manual GUI acceptance. Smart commit remains unavailable.
- **Menu bar and status bar acceptance.** File, Edit, SQL Editor, Window and Help menus (macOS) and the bottom status bar have automated coverage of their command routing and texts; GUI acceptance is pending. Linux has no menu bar yet; menu entries for Find/Replace and Undo/Redo, and the Navigate, Search and Database menus are not built.

- **Navigator context menu acceptance.** Manual verification of menu placement, node-specific actions and metadata refresh is pending. Retest **Refresh** from the **Views** folder and from a view on PostgreSQL, MySQL, and SQLite. PostgreSQL schema and database deletion dialogs also await desktop acceptance.

- **Navigator session restore acceptance.** Manual verification of the hidden state and visible width after relaunch is pending.

- **Navigator search acceptance.** The single search field, mode menu, tooltips and mode-specific results are implemented; manual acceptance of connection, schema/object, saved-file filtering and selection remains pending. Retest the **Browse catalog objects…** row and the Enter shortcut with a connected PostgreSQL profile. Retest **Reveal active object** with a search that hides the target and from a tab owned by another connection.

- **Scoped database search.** The Connections panel omits definition search and multi-table data search. Search table data is available above the open table’s Data grid. Retest the control at the default window width with Navigator open. Retest cancellation while a separate SQLite connection holds an exclusive lock.

- **Query plan coverage.** PostgreSQL, MySQL and SQLite estimated plans, PostgreSQL/MySQL/MariaDB actual-plan adapters, expensive-node navigation and versioned Save/Open JSON comparison are wired with automated coverage. MariaDB desktop connections remain disabled. SQL Server estimated plans await live ODBC acceptance. Oracle and Db2 plan adapters remain outside the completed PostgreSQL/MySQL/SQLite P2-05 scope; the user accepted its GUI checklist on 2026-11-13.

- **Transfer formats and analysis.** HTML, Markdown and JSON export of loaded results and focused ER SVG export are wired; desktop acceptance is pending. JSON import and full-source export, spreadsheet transfer, format options and result aggregates/charts remain open.


- **Record presentation acceptance.** Record now combines with Grid/Text in both table and SQL results; transposed grid/text layout, Tab toggling, Escape handling, inline editing and the Value panel in the table grid row preview, switching and scrolling await manual GUI acceptance.

- **Plain-text result acceptance.** Table tabs and SQL query results share a monospace text table; visual alignment and horizontal scrolling await manual GUI acceptance.

The [audited roadmap](../ROADMAP.md) separates working paths, partial features, UI-only controls and missing workflows. Major gaps include:

- **Title bar zoom acceptance.** Double-clicking the title or empty top bar toggles window maximize/restore; manual desktop acceptance, including tab and button click isolation, remains pending.

- **Deferred desktop providers for v0.2.0.** MariaDB, Oracle, SQL Server and Db2 connection choices are disabled with **Feature is coming**; existing profiles cannot Test/Connect. PostgreSQL is the current release acceptance gate; MySQL and SQLite remain selectable.
- **Data transfer limits.** Transfer and import write only into existing tables (no create-table-from-source). The destination picker lists tables whose columns were loaded when the connection opened; refresh the connection after creating a table. Mapping choices are not saved between runs. MySQL-to-SQLite BLOB fidelity passed on a Linux development build. Packaged desktop acceptance for CSV import, transfer and export remains pending, including PostgreSQL transfer cancellation cleanup. Retest **Browse…** in CSV import with the Linux file portal unavailable.
- **Additional Properties mutations.** Virtual keys/relationships are not implemented. Properties catalog sections remain read-only. PostgreSQL's separate [Administration dialog](navigator-and-tables.md#postgresql-administration) provides catalog browsing and reviewed SQL templates for routines, sequences, triggers, rules, policies, partitions, roles and privileges; manual desktop acceptance is pending. Dedicated form editors and administration on other providers are not implemented.
- **Advanced column editing.** PostgreSQL ordinary-column drafts, preview/Persist and Revert are implemented; identity/generated/storage/collation/permissions transitions and other-provider mutation support remain open. The [GUI/business analysis](../DBEAVER_WORKFLOWS.md) specifies this workflow and broader screen coverage.
- **Core DBeaver workflows.** ER diagram desktop acceptance (including SVG heading fit in an external viewer) and schema-aware XML editing remain open (CSV data import, streaming table transfer, full-source export, workspace session restoration and preferences are implemented; desktop acceptance pending). See the roadmap for scope and acceptance criteria.
- **Native backup and restore.** PostgreSQL, MySQL and SQLite have navigator actions for backup, restore and maintenance. SQLite virtual tables require a full-image backup. Desktop acceptance and additional connection-transport verification are pending. See [Backup, restore and maintenance](navigator-and-tables.md#backup-restore-and-maintenance).
- **Advanced grid productivity.** Loaded-result Find, Record, column display controls, multiple sort keys, validated plain TSV paste, and explicit NULL/default actions are available. FK navigation opens referenced or referencing rows in a filtered tab. PostgreSQL supports scalar non-key updates through Load editable result for a verified direct SELECT with a complete primary key. Broader SQL forms/providers, query-result row insertion/deletion and desktop acceptance remain open.
- **Execution feedback limits.** Execution logs and timeout choices live only in open SQL tabs. ODBC informational notices and structured error positions are not exposed; MySQL/MariaDB positions are limited to native error text. Desktop acceptance of Execution log/Timeout is pending manual verification.
- **Advanced script execution.** Transaction chaining remains unsupported for PostgreSQL. Dedicated ODBC tabs, supported database/schema selectors and vendor batch delimiters are implemented with automated fixtures. Live ODBC parity, separate MariaDB validation and desktop acceptance remain open.
- **SSH coverage.** PostgreSQL, MySQL, and MariaDB have fingerprint-verified SSH forwarding. Separate MariaDB validation and desktop acceptance remain to be verified.
- **Properties/DDL layout acceptance.** The reference layout has a left category list with separators/selection marker and a right SQL pane with line numbers and cached token colors. The user accepted visual, scrolling and clipboard behavior on 2026-11-13.
- **Additional metadata coverage.** PostgreSQL Properties includes materialized-view columns, native types, details and structural DDL with no data; typed tables retain their composite type dependency. Inherited DDL reports an explicit reason when conflicting defaults or column order prevent faithful replay. Foreign table DDL preserves the server dependency and native options. Temporary structural source is available for objects visible to the metadata connection. Original ON COMMIT behavior is unavailable and omitted with a warning; replay defaults to PRESERVE ROWS. PostgreSQL row counts are estimates, and partition-parent sizes are unavailable rather than a misleading zero or a sum of partitions. MySQL/SQLite have native scoped DDL and column readers. SQLite also has native index details, primary/unique/foreign-key summaries and stored row estimates. SQLite Foreign Keys shows native update/delete actions. SQLite Constraints shows ordered key columns when available. CHECK and declared constraint names remain in DDL. MySQL base-table statistics show the stored row estimate, data/index sizes and table comment. MySQL Indexes shows native key details and optimizer visibility. MySQL Constraints includes ordered key columns, CHECK source/enforcement and FK actions. Native full definitions remain in DDL. Index/constraint validation status is unavailable. Other providers label unsupported fields as unavailable or retain a partial preview.
- **Theme and preferences.** Light theme toggle (Window menu / `Cmd+Shift+T`), configurable editor font zoom (`Cmd+=` / `Cmd+-` / `Cmd+0`), and persistent panel/grid preferences are implemented; desktop acceptance belongs to the user.
- **Performance target validation.** Automated Linux X11 / PostgreSQL acceptance passed under the user-approved Linux policy, including system cold-cache startup, live-driver metadata and mixed-width/LOB measurements, a million-row stream, memory and scrolling budgets, and same-host comparison. See the [release evidence](../../benchmarks/VALIDATION.md#final-linux-acceptance--2026-11-17). Navigator tree rendering and value-viewer GUI acceptance remain deferred. Wayland stalls, current macOS acceptance and the original aspirational target claims remain open.

- **Value editing limits.** Text/JSON/XML source and binary hex editing, bounded background viewing, strict UTF-8/UTF-16 file load/save and timezone-aware UTC display are implemented. Editing/viewing is limited to 256 KiB; larger LOB streaming, XML schema validation, broader query-result types and restart persistence of value preferences remain open. Live ODBC validation stays deferred to Linux, and GUI acceptance belongs to the user.

- **Credential storage preferences.** Local development can opt into plaintext file credentials with `FASTDB_LOCAL_CREDENTIALS=1` (see [Connections](connections.md#local-development-without-keychain-prompts)); an in-app toggle and automatic migration between Keychain and local files are not implemented. Manual desktop acceptance is pending.

- **Credential notification acceptance.** Missing saved credentials at startup are logged without a persistent workspace banner; manual desktop acceptance of this presentation change remains pending. Save failures still expose a retry action.

- **Result tab close acceptance.** Each script result tab has a × button; closing results and selecting the adjacent result have automated coverage. Manual desktop acceptance remains pending.

- **PostgreSQL Unix socket acceptance.** Retest desktop Test Connection and Connect with a local PostgreSQL server on a non-default port, then enable TLS and verify TCP transport.

- **Two-step connection dialog acceptance.** Database selection and tabbed configuration share a fixed-size frame with no scrolling form; manual desktop acceptance of spacing, all tab contents and footer visibility remains pending.

- **Execute boundary acceptance.** Automatic whole-script syntax warnings are disabled. Selected SQL and caret-based statement boundaries have automated coverage; manual desktop acceptance remains pending.

- **Provider logo desktop acceptance.** PostgreSQL, MySQL and SQLite now use SVG artwork instead of 16px PNGs. Native SVG rendering and Retina appearance in the picker/navigator await manual GUI acceptance.

- **SQL action rail acceptance.** Vertical icon buttons beside the line numbers, hover explanations, independent scrolling and Execute/Cancel presentation await manual desktop acceptance.

- **SQL editor command menu and Value Editor acceptance.** The ⋯ menu's entries and enabled states, the key mapping of `Cmd/Ctrl + F` and `Cmd/Ctrl + /`, and the rule for which cells the **Value editor** button opens have automated coverage; desktop acceptance is pending.

- **Result rail label and icon acceptance.** Explicit label sizing, unmirrored glyph coordinates, left/right reading directions and the grid-and-gear Panels asset have automated coverage; the user confirmed the labels and Panels icon during desktop acceptance.

- **Script result panel acceptance.** Initial result hiding and bounded per-tab vertical resizing have automated coverage; the user confirmed initial hiding, vertical resizing and closing the last result during desktop acceptance.

- **Navigator folder and number column acceptance.** Folder visibility and loading, reloading after a metadata refresh and the choice of which columns are right-aligned have automated coverage; how the aligned cells are drawn was checked by hand only. Narrowing a number column by dragging its edge, **Refresh** while a Triggers folder is open, and the PostgreSQL and MySQL navigator trees with the new folders await manual desktop acceptance.
