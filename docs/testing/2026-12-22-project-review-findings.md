# Project review findings — 2026-12-22

Review of the whole workspace (quality, architecture, features, performance, data safety and security) at commit `84322a5`, version 0.3.0.
This file tracks the findings. Nothing listed here was fixed during the review.

- 86 findings: 12 high, 35 medium, 39 low.
- When a finding is fixed, set its **Status** to `Fixed in <commit>`; use `Won't fix` or `Deferred` with a short reason otherwise.
- Severity: high = wrong or lost data, or a large cost in realistic use; medium = real but narrower; low = maintainability, polish, or a path users cannot reach today.
- Effort: S = small, M = medium, L = large.

## Contents

- [Scope and method](#scope-and-method)
- [Automated checks](#automated-checks)
- [Assessment by area](#assessment-by-area)
- [Tracker](#tracker)
- [Suggested order](#suggested-order)
- [High findings](#high-findings)
- [Medium findings](#medium-findings)
- [Low findings](#low-findings)
- [Architecture figures](#architecture-figures)
- [Performance against the targets](#performance-against-the-targets)
- [Strengths to keep](#strengths-to-keep)
- [Not covered](#not-covered)

## Scope and method

1. Eight independent review passes, one per area, read the source and reported 95 findings.
2. Duplicates were merged into 80 groups. A second set of passes tried to refute each group: 64 were confirmed, 16 were only partly right and were narrowed, and none was refuted outright. Many severities were lowered.
3. A last pass read code that no earlier pass had covered and added 6 findings.

The **Evidence** column says how far a finding was checked:

| Value | Meaning |
| --- | --- |
| Reproduced | A temporary test showed the wrong output |
| Read + challenged | Traced in the source and confirmed by a second pass that tried to refute it |
| Read once | Traced in the source and checked against the code again, without a separate refuting pass |

The review itself was static: the app was not opened and no database server was used. Statements about server or GPUI behaviour come from their documentation or source and were not observed. Render costs are element counts derived from the code; no frame time was measured.

## Automated checks

macOS arm64, rustc 1.99.1, commit `84322a5`, with `--locked --offline`.

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | PASS |
| `cargo clippy --workspace --all-targets -- -D warnings` | PASS |
| `cargo build --workspace --all-targets` | PASS |
| `cargo test --workspace --no-fail-fast` | PASS: 1,110 tests. Three of them failed inside a command sandbox (socket binding and system network settings) and passed when run again outside it |

- No `FASTDB_TEST_*` variable was set, so tests that need PostgreSQL, MySQL, TLS, SSH or ODBC servers skipped and still count as passed. Their number was not established.
- The suite is green although the findings below exist, so no test covers those cases.

## Assessment by area

Scores are out of 10, given by the pass that reviewed the area, against the goal of everyday use.

| Area | Score | Summary |
| --- | --- | --- |
| Data safety of writes | 7.5 | Every row edit must hit exactly one row. Scored before H-01 was found |
| Security | 7 | TLS, SSH and update signatures are strict. Weak spots are local socket discovery and the missing dependency audit |
| Code quality and tests | 6.5 | About 1,100 tests and live databases in CI. No test builds a `Workspace` |
| Engine and data path | 6.5 | The paged store is sound. Export and transfer write the whole source to temporary disk |
| Drivers | 6 | Good session and cancel design. Several defects change results |
| Architecture | 5.5 | Clean crate graph. `Workspace` keeps growing |
| Features | 5.5 | Very broad. Core journeys still have surprising behaviour |
| UI performance | 4.5 | The grid is well built. The SQL editor and the navigator are not virtualized |

## Tracker

### High

| ID | Area | Finding | Effort | Evidence | Status |
| --- | --- | --- | --- | --- | --- |
| [H-01](#h-01) | Data | Leaving a NULL cell unchanged in the grid editor saves an empty string | S | Read once | Fixed in 00d990a (#73) |
| [H-02](#h-02) | Data | Numbered placeholder `?1` is only half replaced, so the wrong value is sent | S | Reproduced | Fixed in #75 |
| [H-03](#h-03) | Data | A PostgreSQL COMMIT that the server rolled back is reported as success | M | Read + challenged | Fixed in a6873e4 (#74) |
| [H-04](#h-04) | Data | MySQL and SQLite binary columns are treated as text | M | Read + challenged | Open |
| [H-05](#h-05) | Data | SQL export and Copy as SQL INSERT corrupt binary values without a warning | S | Reproduced | Open |
| [H-06](#h-06) | Connections | A MySQL localhost profile ignores its port and can reach another server | S | Read + challenged | Fixed on `main`, 2026-12-22 |
| [H-07](#h-07) | Connections | A connection saved with a blank database name is dropped at the next launch | S | Read + challenged | Fixed on `main`, 2026-12-22 |
| [H-08](#h-08) | UI performance | The SQL editor is not virtualized | L | Read + challenged | Open |
| [H-09](#h-09) | UI performance | The navigator tree is not virtualized | L | Read + challenged | Open |
| [H-10](#h-10) | Features | No input-method (IME) support | L | Read + challenged | Open |
| [H-11](#h-11) | Architecture | One operation slot for the whole application | L | Read + challenged | Open |
| [H-12](#h-12) | Features | SELECTs in SQL tabs run without a row limit, contrary to the guide | M | Read + challenged | Open |

### Medium

| ID | Area | Finding | Effort | Evidence | Status |
| --- | --- | --- | --- | --- | --- |
| [M-01](#m-01) | Data | Table pages use LIMIT/OFFSET without ORDER BY | M | Read + challenged | Open |
| [M-02](#m-02) | Transactions | Table tabs have a hidden 60-second limit that closes the session | S | Read + challenged | Open |
| [M-03](#m-03) | Transactions | Closing, quitting or disconnecting rolls back an open Manual transaction without a warning | M | Read + challenged | Open |
| [M-04](#m-04) | Data | Saving a row with a primary key can overwrite a concurrent change | M | Read + challenged | Open |
| [M-05](#m-05) | Data | On MySQL, one edit equal to the stored value fails the whole Save | S | Read + challenged | Open |
| [M-06](#m-06) | Drivers | MySQL reads only the first result set, and a later error hits the next statement | M | Read + challenged | Open |
| [M-07](#m-07) | Drivers | MySQL DDL over 15 seconds is reported as failed while the server may finish it | M | Read + challenged | Open |
| [M-08](#m-08) | Drivers | PostgreSQL types without a decoder appear as wire-format hex | M | Read + challenged | Open |
| [M-09](#m-09) | Data | Float parameters lose the decimal point and extra digits | S | Reproduced | Fixed in #75 |
| [M-10](#m-10) | Data | Changing a PostgreSQL column type resets its collation | S | Read once | Open |
| [M-11](#m-11) | Data | Administration statements run with a forced search_path | S | Read once | Open |
| [M-12](#m-12) | Scripts | A script that cannot be read at startup becomes an empty tab and is then overwritten | S | Read + challenged | Fixed in 00d990a (#73) |
| [M-13](#m-13) | Transfer | Transferring a BLOB fails or decodes wrong bytes when it is valid UTF-8 | S | Read + challenged | Open |
| [M-14](#m-14) | Transfer | SQLite INTEGER is limited to 32 bits in import, transfer and paste | S | Read + challenged | Open |
| [M-15](#m-15) | Transfer | Export All and Transfer write the whole source to temporary disk | M | Read + challenged | Open |
| [M-16](#m-16) | Transfer | Transfer fails when the source sends no row for 30 seconds | S | Read + challenged | Open |
| [M-17](#m-17) | Transfer | Export All (CSV) stops at any field over 256 KiB | S | Read + challenged | Open |
| [M-18](#m-18) | Transfer | Cancel export waits for the next row and does not stop the source query | M | Read + challenged | Open |
| [M-19](#m-19) | UI performance | Key presses, cell selection and column resizing re-render all four panes | S | Read + challenged | Open |
| [M-20](#m-20) | UI performance | The caret blink re-renders the whole table pane | M | Read + challenged | Open |
| [M-21](#m-21) | UI performance | Each grid frame copies the full value of every visible cell | M | Read + challenged | Open |
| [M-22](#m-22) | UI performance | The value panel is not virtualized | M | Read + challenged | Open |
| [M-23](#m-23) | UI performance | Cmd/Ctrl+C on a large selection blocks the window | S | Read + challenged | Open |
| [M-24](#m-24) | Engine | The 64 MiB page budget is per result, not per application | M | Read + challenged | Open |
| [M-25](#m-25) | SQL editor | Autocomplete stops after the first qualified name in a script | S | Reproduced | Fixed in #75 |
| [M-26](#m-26) | SQL editor | PostgreSQL SQL tabs refuse triggers, procedures and plain strings with a backslash | M | Read + challenged | Open |
| [M-27](#m-27) | Connections | Connecting fails when listing the tables takes too long | M | Read + challenged | Open |
| [M-28](#m-28) | Features | Backup, restore and maintenance never appear for MySQL and SQLite | S | Read + challenged | Open |
| [M-29](#m-29) | Connections | Deleting a saved connection has no confirmation | S | Read + challenged | Open |
| [M-30](#m-30) | Connections | TLS is either off or fully verified | M | Read + challenged | Open |
| [M-31](#m-31) | Security | New PostgreSQL and MySQL profiles start with TLS off | M | Read + challenged | Open |
| [M-32](#m-32) | Security | PostgreSQL restore does not check client versions | M | Read + challenged | Open |
| [M-33](#m-33) | Security | CI has no dependency audit | M | Read + challenged | Open |
| [M-34](#m-34) | Tests | CI never runs the live database tests of the app crate | M | Read + challenged | Open |
| [M-35](#m-35) | Tests | The legacy connection test fixture should use neutral values | S | Read + challenged | Open |

### Low

| ID | Area | Finding | Effort | Evidence | Status |
| --- | --- | --- | --- | --- | --- |
| [L-01](#l-01) | Transactions | A failed Auto save on a closed session leaves a transaction open | S | Read + challenged | Open |
| [L-02](#l-02) | Transactions | Transaction state is display text compared by literal | S | Read + challenged | Open |
| [L-03](#l-03) | Data | Deletes run after inserts, so replacing a row with the same key fails | S | Read + challenged | Open |
| [L-04](#l-04) | Data | Editing an untyped SQLite column turns numbers into text | M | Read + challenged | Open |
| [L-05](#l-05) | Data | Enter runs Drop, Truncate or Create at once in the schema dialog | S | Read + challenged | Open |
| [L-06](#l-06) | SQL editor | PostgreSQL jsonb operators `?`, `?\|` and `?&` are read as parameters | M | Read once | Open |
| [L-07](#l-07) | ODBC | A dead ODBC connection is not reopened for metadata calls | S | Read + challenged | Open |
| [L-08](#l-08) | ODBC | A SQL Server batch that starts with a row count drops a later SELECT | M | Read + challenged | Open |
| [L-09](#l-09) | ODBC | One invalid UTF-16 value fails the whole ODBC result | S | Read + challenged | Open |
| [L-10](#l-10) | Transfer | PostgreSQL import uses small INSERT batches instead of COPY | M | Read + challenged | Open |
| [L-11](#l-11) | Transfer | Export and import publish progress for every row | S | Read + challenged | Open |
| [L-12](#l-12) | UI performance | Each editor key press makes several passes over the whole document | M | Read + challenged | Open |
| [L-13](#l-13) | UI performance | The grid header builds every column on each frame | S | Read + challenged | Open |
| [L-14](#l-14) | UI performance | Column widths are measured on the UI thread for every column | M | Read + challenged | Open |
| [L-15](#l-15) | UI performance | The Text view is one element with up to 2,000 rows | M | Read + challenged | Open |
| [L-16](#l-16) | UI performance | The staged changeset is cloned on every grid render | S | Read + challenged | Open |
| [L-17](#l-17) | UI performance | The session file is written with fsync on the UI thread | S | Read + challenged | Open |
| [L-18](#l-18) | Engine | Benchmarks miss the published targets and do not cover the UI paths | M | Read + challenged | Open |
| [L-19](#l-19) | Docs | README lists four providers that the app disables | S | Read + challenged | Open |
| [L-20](#l-20) | Features | Indexes and constraints can be dropped but not created | M | Read + challenged | Open |
| [L-21](#l-21) | Features | Linux has no entry point for About and the manual update check | S | Read + challenged | Open |
| [L-22](#l-22) | Docs | The SQL editor guide does not match the app | S | Read + challenged | Open |
| [L-23](#l-23) | Docs | Maintainer docs contradict the code | S | Read + challenged | Open |
| [L-24](#l-24) | Scripts | A script that cannot be opened or created fails without a message | S | Read + challenged | Open |
| [L-25](#l-25) | Security | Socket discovery tries /tmp first, also on Linux | S | Read + challenged | Open |
| [L-26](#l-26) | Security | The signed update manifest is not bound to a version | M | Read + challenged | Open |
| [L-27](#l-27) | Security | History and scripts use default file permissions | S | Read + challenged | Open |
| [L-28](#l-28) | Security | CI actions use movable tags and most jobs declare no permissions | S | Read + challenged | Open |
| [L-29](#l-29) | Security | The macOS updater replaces the bundle in place and ignores a failed ZIP copy | M | Read + challenged | Open |
| [L-30](#l-30) | Architecture | Workspace keeps growing as one shared object | L | Read + challenged | Open |
| [L-31](#l-31) | Architecture | Provider capabilities are hard-coded lists in the app | M | Read + challenged | Open |
| [L-32](#l-32) | Architecture | Session, transaction and provider SQL logic lives in the UI crate | M | Read + challenged | Open |
| [L-33](#l-33) | Architecture | The older query path is unreachable but still maintained | M | Read + challenged | Open |
| [L-34](#l-34) | Architecture | The list of open overlays is kept by hand in three places | M | Read + challenged | Open |
| [L-35](#l-35) | Docs | The 2026-11-03 architecture plan has outdated figures | S | Read + challenged | Open |
| [L-36](#l-36) | Tests | No test builds a Workspace, and two session tests check nothing useful | M | Read + challenged | Open |
| [L-37](#l-37) | Tooling | The Rust toolchain is described as pinned but follows stable | S | Read + challenged | Open |
| [L-38](#l-38) | Architecture | Unused session dialogs are hidden by allow(dead_code) | S | Read + challenged | Open |
| [L-39](#l-39) | Architecture | Nine app functions are longer than 400 lines | L | Read + challenged | Open |

## Suggested order

1. **Small data fixes:** H-01, H-02, H-05, H-06, H-07, M-01, M-09, M-12, M-25.
2. **Transactions and types:** H-03, H-04, M-02, M-03, M-06.
3. **Editor and navigator:** H-08 together with H-10, because both change the text layout code; then H-09, M-19 and M-20.
4. **Architecture:** H-11, H-12, L-02, then move features out of `Workspace` one at a time (L-30).

Each defect needs a failing test before its fix. Steps 3 and 4 need their own plans.

## High findings

<a id="h-01"></a>

#### H-01 — Leaving a NULL cell unchanged in the grid editor saves an empty string

- Location: `crates/app/src/workspace/data_edit.rs:51`
- Behaviour: Opening a NULL cell in the grid editor and leaving it with Enter, Tab or a click on another cell stages an empty string, although nothing was typed. Save then writes `''` over the NULL. In a new row, a column that was only passed over sends `''` instead of using its default, so the insert can fail or lose the default.
- Evidence: `editor_seed` opens a NULL cell with "" through `unwrap_or_default` (`data_edit.rs:40-48`). `stage_cell_text` compares the text with `Some("")`, which is false for NULL, and treats a NULL original as changed (`:58`, `:71-80`); for a new row it always stores `Some(text)` (`:60-67`). Tab commits and opens the next column (`keyboard.rs:759-795`). `docs/guide/type-handling.md:25` promises that NULL, empty and default stay distinct. Existing tests cover only non-NULL originals.
- Fix: Remember that the editor was opened on NULL or on an unset default, and stage nothing while the text still equals the seed. Keep the empty string available through the explicit Empty value action. Test a fetched NULL cell, a cell staged as NULL, and an unset or explicit NULL cell in a new row.

<a id="h-02"></a>

#### H-02 — Numbered placeholder `?1` is only half replaced, so the wrong value is sent

- Location: `crates/sql-intel/src/params.rs:446`
- Behaviour: A numbered placeholder such as `?1` is only half replaced. `DELETE FROM orders WHERE id = ?1` with Integer 5 is sent as `DELETE FROM orders WHERE id = 51`. Repeated use of `?1` also becomes two separate prompts. The SQL preview shows the wrong statement; nothing else warns.
- Evidence: The `?` branch consumes one byte and names the parameter from a counter (`params.rs:445-458`), so the digit stays in the SQL when `substitute_parameters_with_dialect` replaces the range (`:750-753`). Reproduced with a temporary test: expected `id = 5`, got `id = 51`.
- Fix: Consume the ASCII digits after `?` and use the written number as the name, so the whole token is replaced and repeats share one binding. Decide how bare `?` numbering coexists with it. Test `?1`, `?12` and a repeated `?1`.

<a id="h-03"></a>

#### H-03 — A PostgreSQL COMMIT that the server rolled back is reported as success

- Location: `crates/app/src/workspace/table_session.rs:249`
- Behaviour: In a PostgreSQL table tab in Manual mode, if a read fails after Save (for example a filter with a misspelled column), the server aborts the transaction but the tab still shows "In transaction". Commit is then answered by the server with a rollback, which FastDB does not detect: it returns to Idle without a commit error and the saved edits are lost.
- Evidence: A failed table read changes the tab state only when it was cancelled (`table_transaction.rs:322-331`). State events come only from `in_transaction()` and `transaction_failed()` (`db-wire/src/script.rs:391-397`), and `PostgresScriptSession` overrides neither. `apply()` treats any COMMIT without an error as success (`table_session.rs:249-261`), and the driver forwards only `rows_affected()` (`postgres/mod.rs:889-893`), so the ROLLBACK command tag is lost. Script tabs do show the failed state, but a COMMIT there also completes as Idle (`pinned_script.rs:292-297`). The server reply is standard PostgreSQL behaviour and was not run.
- Fix: Expose the transaction status or the raw command tag from the PostgreSQL session. Treat COMMIT answered with ROLLBACK as an error, and implement `in_transaction`/`transaction_failed` for PostgreSQL so both tab types show the failed state. Add a live test: BEGIN, UPDATE, failing SELECT, COMMIT.

<a id="h-04"></a>

#### H-04 — MySQL and SQLite binary columns are treated as text

- Location: `crates/db-wire/src/mysql/mod.rs:442`
- Behaviour: MySQL BINARY, VARBINARY, BIT and GEOMETRY result columns, and SQLite columns whose declared type is not exactly BLOB, are treated as text. Binary values are shown garbled, rows keyed by a non-UTF-8 value such as a BINARY(16) UUID cannot be edited or deleted, and changing a VARBINARY cell in the inline editor saves U+FFFD bytes in place of every invalid original byte.
- Evidence: `mysql_column_data_type` checks the charset only for the BLOB wire types (`mysql/mod.rs:424-455`); SQLite maps only the exact name BLOB (`sqlite/mod.rs:212-220`). The guard that sends binary cells to the Value editor tests for Bytea only (`data_edit.rs:226-237`), and row keys go through `from_utf8(bytes)?` (`sql.rs:228-231`). An unchanged editor stages nothing. BINARY(n) usually outgrows its length and is rejected in strict mode, so silent corruption mainly concerns VARBINARY and SQLite.
- Fix: Treat VAR_STRING and STRING with charset 63 as Bytea, taking care with expressions the server labels binary. Render BIT as a number or bit string and GEOMETRY as hex. Add tests for display and for editing a row with a BINARY(16) key.

<a id="h-05"></a>

#### H-05 — SQL export and Copy as SQL INSERT corrupt binary values without a warning

- Location: `crates/db-wire/src/export.rs:122-126`
- Behaviour: For MySQL and SQLite results, Export SQL (loaded rows) and Copy as SQL INSERT replace every invalid UTF-8 sequence in a binary value with U+FFFD and give no warning, so replaying the INSERTs stores wrong data. The full-source SQL export writes such values as binary literals and does not have this problem; PostgreSQL bytea is also unaffected.
- Evidence: `export_to_sql_inserts_for_target` writes `from_utf8_lossy(cell)` as a literal with no type or validity check (`export.rs:122-126`); the clipboard path is lossy too (`grid_clipboard.rs:226-228`). Reproduced with a temporary test: bytes `DE AD 00 FF` were exported with U+FFFD in place of `FF`.
- Fix: Reuse the binary-literal path from transfer/export.rs in both places, chosen by column type (Bytea) as well as by UTF-8 validity. Add a round-trip test with bytes such as 0xDEAD00FF.

<a id="h-06"></a>

#### H-06 — A MySQL localhost profile ignores its port and can reach another server

- Location: `crates/platform-hal/src/socket.rs:21`
- Behaviour: For a new MySQL profile on localhost, 127.0.0.1 or ::1 without TLS or SSH, FastDB connects through the first existing well-known MySQL socket and ignores the configured port, and the dialog has no control to turn this off. A profile for 127.0.0.1:3307 can therefore reach the server that owns /tmp/mysql.sock (usually port 3306), and queries, edits or restores run there if the credentials are also valid on that server.
- Evidence: The MySQL candidates are fixed paths and `port` is not used (`socket.rs:21-25`). `get_opts` then sets only the socket, never host and port (`mysql/mod.rs:91-107`), and nothing checks `@@port` later. Native backup, restore and maintenance use the same discovery (`native_backup/mysql.rs:93-97`). TLS, SSH and older profiles without the setting are not affected; the PostgreSQL socket name contains the port.
- Fix: Use a MySQL socket only when the profile port is 3306, or confirm `SELECT @@port` after connecting and fall back to TCP on a mismatch. Treat `127.0.0.1` and `::1` as explicit TCP, as the mysql client does. Add a visible socket toggle or path field, and show the actual transport in the UI. Apply the same rule in native_backup/mysql.rs.

<a id="h-07"></a>

#### H-07 — A connection saved with a blank database name is dropped at the next launch

- Location: `crates/app/src/workspace/connection_config.rs:314`
- Behaviour: A PostgreSQL or MySQL connection saved with a blank database name works in the current session but is silently skipped when the app next starts. The next time any connection is saved or activated, connections.json is rewritten without it, so its host, TLS and SSH settings are lost and its password stays orphaned in the keychain.
- Evidence: The loader keeps an entry only if `!d.is_empty() || drv_str == "Sqlite"` and has no warning (`connection_config.rs:314`). `build_config` and the save path accept the empty name (`connection_state.rs:485`, `connections.rs:710-798`), and `save_config` later rewrites the whole file from the shorter list (`connections.rs:67-74`). The user must first clear the pre-filled default.
- Fix: Keep entries with an empty database for every driver, dropping only structurally invalid ones and with a visible warning. If a driver really needs a database, reject it in build_config. Add a round-trip test: serialize a MySQL profile with database "" and reload it.

<a id="h-08"></a>

#### H-08 — The SQL editor is not virtualized

- Location: `crates/ui-editor/src/editor_view.rs:428`
- Behaviour: The SQL editor (also used by the Value editor) builds about four elements per character for every line of the document, including off-screen lines, each time its view renders. An 80,000-character script therefore costs about 320,000 elements on every key press and caret blink; the resulting frame time has not been measured.
- Evidence: The render loop covers every line with no viewport check (`editor_view.rs:428-448`), and `render_line` adds a wrapper, a text child and two click targets per character (`:700-721`). `value_editor.rs:746` uses the same renderer for values up to 256 KiB.
- Fix: Render only the lines in the scroll viewport (uniform_list or manual line culling, since line height is fixed). Draw each line as one StyledText with highlight and selection runs, and map mouse x to a column with the cached glyph widths in EditorLayout instead of per-character hit targets. Cull very long lines horizontally.

<a id="h-09"></a>

#### H-09 — The navigator tree is not virtualized

- Location: `crates/app/src/workspace/navigator/schema.rs:173`
- Behaviour: The navigator tree is not virtualized, and connecting expands every schema's Tables folder, so each navigator render builds about 9 elements per loaded table. With 10,000 tables that is about 90,000 elements whenever the navigator is hovered or scrolled, or the workspace is notified; frame time was not measured.
- Evidence: `navigator/schema.rs:173-180` appends one node per table to a scrolling div, and `navigator/table.rs:33-190` builds about 9 elements per row. `connections.rs:345-353` expands every schema on connect. The navigator is a cached pane, so grid scrolling and streaming do not rebuild it. Hundreds of tables are a modest cost.
- Fix: Flatten the expanded tree into a cached Vec of row descriptors, rebuilt only when the schema tree, expansion state or filter changes, and render it with uniform_list (use one row height). Replace the ScrollAnchor reveal with scroll_to_item. Until then, do not auto-expand Tables folders above a size threshold.

<a id="h-10"></a>

#### H-10 — No input-method (IME) support

- Location: `crates/ui-editor/src/text_edit.rs:53`
- Behaviour: FastDB registers no input-method handler, so text composed by an IME (for example Vietnamese Telex, Chinese or Japanese) is dropped in the SQL editor and other text fields; pasting works. The project's Wayland test recorded this, and the GPUI source shows the same path on macOS, although that was not run. In a separate X11 test with IBus Unikey, the app crashed inside the zed-xim dependency.
- Evidence: No input handler is registered anywhere in `crates/`. Text enters only through a one-character key value (`text_edit.rs:52-58`). GPUI 0.2.2 delivers IME commits only to a registered handler, on macOS as well. The Wayland and X11 results are in `docs/testing/2026-11-22-full-feature-acceptance-results.md`.
- Fix: Implement GPUI's EntityInputHandler for the SQL editor and the shared line input, including marked-text display, and register it during paint. Add this gap to not-built-yet.md now.

<a id="h-11"></a>

#### H-11 — One operation slot for the whole application

- Location: `crates/app/src/workspace/operations.rs:41`
- Behaviour: FastDB runs only one SQL operation at a time across all tabs and connections, which the guide documents. While a long query runs, opening or paging a table, running SQL, saving row edits, and Commit or Rollback on any other connection are refused until it finishes or is cancelled; an open transaction elsewhere can only be ended by closing its tab or disconnecting, which rolls it back.
- Evidence: `Operations` holds a single `Option<Operation>` and `begin()` returns None while anything runs (`operations.rs:22-43`). Tabs already own separate sessions (`tab_state.rs:59`). Navigation, metadata refresh and loaded results are not blocked. Recorded as P1-02 in the 2026-11-03 architecture plan and in `docs/guide/sql-editor.md:52`.
- Fix: Key operations by tab id, since script and table runs already own a session and a ScriptControl for cancellation. Keep a per-driver limit only for runs that still use the shared driver. First write the same-connection cancellation and stale-completion tests that P1-02 lists.

<a id="h-12"></a>

#### H-12 — SELECTs in SQL tabs run without a row limit, contrary to the guide

- Location: `crates/app/src/workspace/tab_state.rs:541`
- Behaviour: A SELECT run from a SQL tab is never limited or paged: FastDB streams the entire result into its disk-backed store, although the guide (sql-editor.md:44) says plain SELECTs are fetched in chunks of the fetch size. Running `SELECT * FROM` a very large table therefore keeps reading and filling the spill file until it ends or is cancelled, and no other tab can run SQL meanwhile.
- Evidence: Script tabs go to `start_pinned_script` (`query.rs:118-142`), and `begin_session_statement` calls `begin_fetch(false, false)`, so the result is never paged (`tab_state.rs:534-545`). No row cap or spill quota exists. Cancel works, and the optional timeout is off by default.
- Fix: Apply a default row cap for ad hoc SELECTs in the pinned path, for example stop reading after the fetch size and keep a cursor for Fetch next. Offer an explicit 'fetch all'. Until then, correct sql-editor.md:44.

## Medium findings

<a id="m-01"></a>

#### M-01 — Table pages use LIMIT/OFFSET without ORDER BY

- Location: `crates/app/src/workspace/fetch_plan.rs:45`
- Behaviour: Table tabs page with LIMIT/OFFSET and add no ORDER BY unless the user sorts a column or writes one in the filter, even when the primary key is known. Row order between pages is therefore not guaranteed, so scrolling past the first 200 rows (most likely on a busy or large PostgreSQL table) can silently repeat or skip rows in the grid and in exports of the loaded rows.
- Evidence: The primary key is appended only when a header sort already exists (`fetch_plan.rs:44-59`). Scrolling to the end runs a new statement and appends its rows with no duplicate check (`data_panel.rs:175-186`). SQLite and InnoDB usually return key order, so PostgreSQL is the main exposure. Export all uses one statement and is not affected.
- Fix: When the primary key is known, always append it as the default order, and prefer keyset paging (`WHERE pk > last`) over OFFSET. For tables without a key, show that page order is not guaranteed.

<a id="m-02"></a>

#### M-02 — Table tabs have a hidden 60-second limit that closes the session

- Location: `crates/app/src/workspace/table_transaction.rs:211`
- Behaviour: Every table-tab read has a fixed, undocumented 60-second limit that no setting changes. When it expires FastDB closes the tab's session, so a slower sort, filter or view can never load, and in Manual mode any saved but uncommitted edits are rolled back.
- Evidence: The limit wraps the whole run, including streaming (`table_transaction.rs:210-240`). The Timeout menu exists only for script tabs (`script_menu.rs:166`). The message does not say that saved edits were rolled back.
- Fix: Apply no outer limit when the user's timeout is off, since Cancel already works. Otherwise make the limit a named, documented setting for table tabs. On expiry, cancel the statement first and keep the transaction if the server allows it.

<a id="m-03"></a>

#### M-03 — Closing, quitting or disconnecting rolls back an open Manual transaction without a warning

- Location: `crates/app/src/workspace/script_saves.rs:187`
- Behaviour: In Manual mode, closing a tab, quitting or disconnecting while a transaction is open rolls back edits already sent with Save, without a prompt or message. FastDB blocks these actions only for edits that have not been saved yet. The rollback is documented; the missing warning is the problem.
- Evidence: `pending_grid_edit` checks only staged edits (`script_saves.rs:186-189`), and a Manual save clears them. `drop_object_modal.rs:156` already uses the transaction state as a blocker, so the signal exists.
- Fix: In save_then, for Close/Quit/Restart/Disconnect/DeleteConnection, treat a tab whose transaction_state is neither 'Idle' nor 'Session closed' as blocking. Focus that tab and offer Commit, Rollback or Cancel. Cover both table and SQL tabs.

<a id="m-04"></a>

#### M-04 — Saving a row with a primary key can overwrite a concurrent change

- Location: `crates/db-wire/src/sql.rs:207`
- Behaviour: On tables with a primary key, grid Save identifies rows by key only and never compares the originally loaded value. If another client changed the same cell since loading, it is overwritten without warning, and a row changed since loading is still deleted. Concurrent changes to other columns of an updated row are preserved.
- Evidence: The WHERE clause compares only the key columns when a key exists (`sql.rs:207-243`), and the captured original value never reaches the SQL. The exactly-one-row check still passes. Only a change to the same cell is lost.
- Fix: Pass the original values of edited columns to plan_sql and add null-safe comparisons for them (IS NOT DISTINCT FROM, <=>, IS), skipping types with unreliable equality such as floats or json. Report zero affected rows as 'changed by someone else' and offer an explicit overwrite.

<a id="m-05"></a>

#### M-05 — On MySQL, one edit equal to the stored value fails the whole Save

- Location: `crates/app/src/workspace/table_session.rs:186`
- Behaviour: On MySQL/MariaDB, a staged edit that leaves the stored value unchanged (for example 10.00 retyped as 10, or a value another client already saved) reports 0 affected rows. The whole Save batch then rolls back with 'Edit affected Some(0) rows; expected exactly one'. The message does not say which edit caused it; the staged edits remain in the grid.
- Evidence: `get_opts` never sets `client_found_rows` (`mysql/mod.rs:79-124`), so an unchanged UPDATE reports 0 rows and `table_session.rs:186-193` requires exactly one. Server behaviour is documented, not run.
- Fix: Enable client_found_rows(true) on connections used for row saves (or globally, after checking the effect on displayed affected-row counts). Include the failing statement in the table-session error, as row_count_error does.

<a id="m-06"></a>

#### M-06 — MySQL reads only the first result set, and a later error hits the next statement

- Location: `crates/db-wire/src/mysql/mod.rs:401-419`
- Behaviour: On MySQL, only the first result set of a statement is read. If a procedure returns rows and then fails, FastDB shows the rows and reports success; the error is raised by the next statement run in that tab, which is not sent to the server. Further result sets are discarded without a notice.
- Evidence: `stream_result` calls `stream()` once and returns (`mysql/mod.rs:365-420`). mysql_async 0.34.2 stores the late error and returns it from the next command before sending that command. It needs a procedure or batch that returns rows first and then fails.
- Fix: After the first set, drain the remaining sets and return any error from them. Show later sets, or send a notice that they were discarded. Add a live MySQL test with a procedure that selects and then signals.

<a id="m-07"></a>

#### M-07 — MySQL DDL over 15 seconds is reported as failed while the server may finish it

- Location: `crates/app/src/workspace/schema_action_modal.rs:648`
- Behaviour: On MySQL, a schema change that takes longer than 15 seconds (a table rebuild or a wait for a metadata lock) is shown as "DDL execution timed out after 15 seconds", but FastDB does not cancel it on the server, so it can still complete. The message does not say the outcome is unknown, and the navigator is not refreshed.
- Evidence: `schema_action_modal.rs:647-669` wraps the call in a timeout and only sets a message. The MySQL driver sets no server limit and sends no KILL (`mysql/mod.rs:653-666`). PostgreSQL sets `statement_timeout` and is not affected.
- Fix: For MySQL, on timeout issue KILL QUERY for the connection id and report the outcome as unknown, then refresh metadata. Do not use a fixed 15 s for table rebuilds; offer an explicit Cancel instead. Ignore Escape while is_executing, and tag completions with a run id.

<a id="m-08"></a>

#### M-08 — PostgreSQL types without a decoder appear as wire-format hex

- Location: `crates/db-wire/src/postgres/binary_decoder.rs:112`
- Behaviour: PostgreSQL types without a decoder (such as bit, ranges, tsvector, pg_lsn, geometric types, hstore and composites) are shown, copied and exported as hex of the internal wire format, and regclass, regproc and regtype as OID numbers. Duplicating or transferring such a row sends that hex as text: most types reject it, but by PostgreSQL's input rules a short, plainly stored tsvector accepts it and would hold one meaningless lexeme (derived from code, not executed).
- Evidence: Unlisted types reach `format_unknown` (`binary_decoder.rs:112`, `375-388`). Documented for display in `docs/guide/type-handling.md:3`, not for duplicate and transfer. A tsvector filled by a trigger or generated column is recomputed or rejected.
- Fix: Request text format for result columns whose type has no binary decoder, or re-run with a ::text cast for those columns. Until then, mark such cells as undecoded and block them from SQL export.

<a id="m-09"></a>

#### M-09 — Float parameters lose the decimal point and extra digits

- Location: `crates/sql-intel/src/params.rs:679`
- Behaviour: Float parameters are parsed as f64 and printed back. `5.0` is sent as `5`, so `SELECT :t / 2` becomes an integer division on PostgreSQL and SQLite, and a value with more than about 17 significant digits is rounded before it is sent.
- Evidence: `format_param_value` calls `f.to_string()` on the parsed f64. Reproduced with a temporary test: `5.0` gave `SELECT 5 / 2`, and `12345678901234567.89` gave `12345678901234568`.
- Fix: Validate the number, then send the typed text, adding `.0` when it has neither a decimal point nor an exponent. Alternatively add a Decimal type that keeps the exact digits.

<a id="m-10"></a>

#### M-10 — Changing a PostgreSQL column type resets its collation

- Location: `crates/db-wire/src/column.rs:139`
- Behaviour: Changing the type of a PostgreSQL column in the column editor drops a non-default collation. The column and its indexes return to the default collation, which changes sort order and can make a case-insensitive unique constraint case-sensitive. No warning is shown.
- Evidence: `column_change_sql` emits `ALTER COLUMN … TYPE …` with an optional USING and never adds COLLATE (`column.rs:128-146`), although the definition loads the collation. That PostgreSQL applies the default collation when COLLATE is omitted is documented server behaviour and was not run.
- Fix: Append `COLLATE <original>` when the type changes, the original collation is not the default and the new type is collatable; otherwise show the loss in the preview. Compare the collation after apply. Add a unit test on `column_change_sql`.

<a id="m-11"></a>

#### M-11 — Administration statements run with a forced search_path

- Location: `crates/db-wire/src/postgres/administration.rs:121`
- Behaviour: The Administration dialog runs every statement with `search_path=pg_catalog,public`, which overrides the path of the role or database. An unqualified name in reviewed SQL, or in the body of a routine it calls, can resolve to a table in `public` instead of the intended schema. The dialog and the guide do not mention it.
- Evidence: `execute_statement` sends `SET search_path=pg_catalog,public` before the user statement on the same session. Built-in templates are schema-qualified; routine bodies and hand-written SQL need not be. Server behaviour was not run.
- Fix: Use the forced path only for FastDB's own catalog queries. If a fixed path is wanted for user statements, show it in the review text and never list `pg_catalog` first.

<a id="m-12"></a>

#### M-12 — A script that cannot be read at startup becomes an empty tab and is then overwritten

- Location: `crates/app/src/workspace/preferences.rs:335`
- Behaviour: If a script that was open and saved at the last exit cannot be read at startup, for example because it is no longer valid UTF-8, FastDB restores it as an empty tab with no error. The first edit in that tab triggers autosave after half a second and overwrites the original file.
- Evidence: `restore_session` uses `read_to_string(path).unwrap_or_default()` (`preferences.rs:329`, `335`) and keeps the real path, so autosave renames over the file (`script_saves.rs:19-38`). The normal open path reports the error instead. Tabs with unsaved text at exit are restored from the session.
- Fix: On a read error, skip the tab or open it read-only with the error in last_error and without a script_path. Never treat a failed read as empty text. Extract the tab-restoring logic into a function that takes the config directory, and test it with a non-UTF-8 file.

<a id="m-13"></a>

#### M-13 — Transferring a BLOB fails or decodes wrong bytes when it is valid UTF-8

- Location: `crates/db-wire/src/transfer/import.rs:63`
- Behaviour: When transferring from a SQLite BLOB (or MySQL BINARY/VARBINARY) column to a binary column, any value whose bytes are valid UTF-8, including an empty blob, is treated as hex text. It fails the transfer, or is rejected when skipping invalid values, unless it looks like \x hex, in which case the decoded (wrong) bytes are stored. Blobs that are not valid UTF-8 are unaffected.
- Evidence: Only the MySQL BLOB raw types are flagged as binary (`transfer/import.rs:53-75`). SQLite columns carry no raw type (`sqlite/mod.rs:139-149`). The existing test covers a MySQL BLOB source only.
- Fix: Carry an explicit binary-encoding flag from the driver on the pager or column (raw bytes versus hex text) instead of inferring it from raw_type, and set it for SQLite and MySQL VARBINARY/BINARY. Add a SQLite to SQLite blob transfer test with UTF-8-valid, empty and `\x`-prefixed blobs.

<a id="m-14"></a>

#### M-14 — SQLite INTEGER is limited to 32 bits in import, transfer and paste

- Location: `crates/db-wire/src/sqlite/mod.rs:214`
- Behaviour: FastDB treats SQLite INTEGER/INT columns as 32-bit. CSV import and transfer with the default Auto (or Integer) conversion, and grid paste, reject values outside the i32 range such as epoch milliseconds. For import, choosing Text or Decimal conversion avoids the check. Paste also rejects valid MySQL INT UNSIGNED values above 2,147,483,647.
- Evidence: INTEGER and INT map to Int4 (`sqlite/mod.rs:212-220`), and both the mapping and the paste check parse i32. Typing a value into a single cell is not affected.
- Fix: Map SQLite INTEGER/INT (and any declared type with INTEGER affinity) to Int8, and make the paste check use the destination metadata, including unsigned. Add a test with a value above i32::MAX.

<a id="m-15"></a>

#### M-15 — Export All and Transfer write the whole source to temporary disk

- Location: `crates/db-wire/src/stream.rs:95`
- Behaviour: Export All and Transfer pass the whole source through the result pager. Apart from the roughly 64 MiB kept in memory, every page is written LZ4-compressed to the temp directory and kept until the job ends, even after it has been consumed. Very large jobs can therefore fill the system disk and then fail with 'Cannot spill result pages to disk'.
- Evidence: `commit_row` always appends to the pager and never waits (`stream.rs:78-98`); evicted pages are spilled even when already consumed. The failure on a full disk is explicit and the space is freed afterwards.
- Fix: Give full export and transfer a consuming sink: a bounded channel of pages or row batches awaited by the driver loop, bypassing the pager. Alternatively add a pager mode that releases pages below a consumed watermark and makes the producer wait above a limit. Separately, cap spill size or check free space for interactive results.

<a id="m-16"></a>

#### M-16 — Transfer fails when the source sends no row for 30 seconds

- Location: `crates/db-wire/src/transfer/import.rs:623`
- Behaviour: Transfer fails with 'Import step timed out' whenever the source query goes more than 30 seconds without delivering a row, for example while the server sorts or aggregates before the first row. Export All has no such limit, and the message does not say that the source was the slow side.
- Evidence: `STEP_TIMEOUT` also wraps waiting for source records (`transfer/import.rs:623`). It applies to any gap, not only the first row.
- Fix: Do not apply the step timeout to waiting for source records. Rely on Cancel, or use a separate configurable source timeout. Keep the 30 s limit for destination steps, use a longer limit for COMMIT, and name the side that timed out.

<a id="m-17"></a>

#### M-17 — Export All (CSV) stops at any field over 256 KiB

- Location: `crates/db-wire/src/transfer/csv/writer.rs:53`
- Behaviour: Export All (CSV) aborts, and writes no file, as soon as one field exceeds 256 KiB of text (about 128 KiB of binary shown as hex) or one record exceeds 1 MiB. The error names neither the row nor the column. Export All (SQL) and the loaded-rows CSV export have no such limit.
- Evidence: The import limits `MAX_FIELD_BYTES` and `MAX_RECORD_BYTES` are enforced by the writer (`csv/writer.rs:53`, `csv.rs:10-12`).
- Fix: Remove the import-side limits from the writer for full export, since it already streams each field. If a limit must stay for re-import compatibility, make it an option and report the row and column.

<a id="m-18"></a>

#### M-18 — Cancel export waits for the next row and does not stop the source query

- Location: `crates/db-wire/src/transfer/export.rs:138`
- Behaviour: Cancel export is noticed only when the driver delivers its next event, so during a long server-side sort the status stays at 'Cancelling export...' until rows arrive. The source query is not cancelled either: on PostgreSQL it keeps the shared connection busy, so navigator refreshes can hit their 15-second timeout, and on SQLite the worker keeps the connection lock until the query ends.
- Evidence: The flag is read only after `recv_async` returns (`transfer/export.rs:138-141`), and nothing cancels the server query. MySQL uses a pool, so its other metadata calls are not blocked.
- Fix: Use tokio::select! on `cancel.changed()` and the event channel. Run the export on its own script session, so cancelling can close that session and stop the server query.

<a id="m-19"></a>

#### M-19 — Key presses, cell selection and column resizing re-render all four panes

- Location: `crates/app/src/workspace/keyboard.rs:634`
- Behaviour: Editor and filter key presses, cell edits, cell and drag selection, and column resizing notify the whole Workspace, which marks all four cached panes dirty. Each such event therefore also rebuilds the navigator, so typing cost grows with the number of tables shown in the tree.
- Evidence: `keyboard.rs:634` notifies the Workspace, and `panes.rs:57` forwards that to every pane. `notify_table` is used only by the blink timer and `notify_result`.
- Fix: Use panes.notify_table (plus notify_status_bar where the summary changes) for editor keys, filter and fetch-size input, cell edit, cell selection, drag selection and column resize. Keep the Workspace-wide notify for state that really spans panes.

<a id="m-20"></a>

#### M-20 — The caret blink re-renders the whole table pane

- Location: `crates/app/src/workspace/mod.rs:434`
- Behaviour: While an SQL tab or a grid input is focused, the caret blink re-renders the whole table pane (editor, result grid and value panel) every 530 ms, and there is no check that the window is active. With a large script this repeats the full editor rebuild about twice per second, even when FastDB is in the background but still visible; on macOS a fully covered window stops drawing.
- Evidence: A 530 ms loop calls `panes.notify_table` with no window-active check (`mod.rs:398-441`). Small scripts are cheap; the cost comes from H-08.
- Fix: Paint the caret in its own small view or canvas overlay so a blink invalidates only that, and stop the timer when the window is inactive. Give the editor and the result area separate cached panes so streaming does not redraw the editor.

<a id="m-21"></a>

#### M-21 — Each grid frame copies the full value of every visible cell

- Location: `crates/ui-grid/src/grid_element.rs:97`
- Behaviour: For each visible cell, every grid frame copies and UTF-8-validates the full value before cutting it to what the column can show (at most 193 characters at the 480 px auto-fit limit). Forty visible rows with a 1 MB cell copy about 40 MB per frame, and if the visible rows exceed the 64 MiB page budget (for example 40 rows of 2 MB), pages are read and decompressed from disk again on the UI thread each frame.
- Evidence: `from_utf8_lossy(b).into_owned()` runs on the full cell before clipping (`grid_element.rs:97`), and nothing is cached between frames. Only very large values matter.
- Fix: Add a bounded read, for example resolve_cell_prefix(max_chars), that slices the borrowed bytes at a char boundary inside with_cell before allocating, and use it for rendering and width sampling. Cache the clipped strings of the visible range by pager, row, column and changeset revision so repeated frames do not touch the pager.

<a id="m-22"></a>

#### M-22 — The value panel is not virtualized

- Location: `crates/app/src/workspace/value_panel.rs:671`
- Behaviour: With the value panel open, every render of the table pane rebuilds all lines of the selected value, up to 5,000 lines or about 25,000 elements, without virtualization. Scrolling the grid therefore repeats this work on each wheel event although the value has not changed; the panel is closed by default and small values are cheap.
- Evidence: Up to 5,000 lines are rebuilt on every table pane render (`value_panel.rs:671-717`). The panel is closed by default.
- Fix: Render the lines with uniform_list when wrap is off and gpui's variable-height list when it is on, storing lines as SharedString. Making the value panel its own cached pane would also isolate it from grid scrolling.

<a id="m-23"></a>

#### M-23 — Cmd/Ctrl+C on a large selection blocks the window

- Location: `crates/app/src/workspace/keyboard.rs:663`
- Behaviour: Cmd/Ctrl+C in the result grid builds the whole selection's text on the UI thread with no size limit, while the context-menu copy of the same selection runs in the background and stops at 16 MiB. Copying a very large selection, such as all of a 1M x 20 result, blocks the window until every cell is read and briefly holds the row strings and the joined text in memory together.
- Evidence: `selection_text()` runs in the key handler with one page lookup per cell (`keyboard.rs:661-666`, `ui-grid/src/grid_element/state.rs:286-307`). The context-menu copy is limited to 16 MiB and runs in the background.
- Fix: Route Cmd+C through the existing SelectionSnapshot TSV path on the background executor with the same limit and stale-request guard. Keep the synchronous path only for small selections if immediate feedback is wanted.

<a id="m-24"></a>

#### M-24 — The 64 MiB page budget is per result, not per application

- Location: `crates/app/src/workspace/tab_state.rs:73`
- Behaviour: The 64 MiB in-memory page budget applies to each result, not to the application, and hidden results keep their full budget. A script tab retains 20 results, so 20 result sets larger than 64 MiB each can hold about 1.25 GiB of page cache in one tab.
- Evidence: `QueryResultPager::new` always uses 64 MiB (`pager.rs:11-13`), and a script tab keeps 20 results (`tab_state.rs:73`).
- Fix: Share one process-wide page budget across pagers, or at least drop a result's budget to a few pages (evicting to spill) when it stops being the active result, and restore it on selection.

<a id="m-25"></a>

#### M-25 — Autocomplete stops after the first qualified name in a script

- Location: `crates/sql-intel/src/completion.rs:83`
- Behaviour: Once the SQL text before the caret contains a dot that follows an identifier or number (for example `u.id`, `public.users` or `1.5`), autocomplete treats everything after the last such dot as a column prefix and returns nothing. Keyword, function and table suggestions then stop for the rest of the script; only completion typed directly after a new `name.` still works.
- Evidence: `rfind('.')` searches the whole text before the caret (`completion.rs:83`). Reproduced with a temporary test: 1 suggestion without an earlier dot, 0 with `u.id` in the previous statement.
- Fix: Take the dot branch only when the text between the last dot and the caret consists of identifier characters; otherwise fall through to the keyword and table suggestions. Add a test with an earlier qualified name.

<a id="m-26"></a>

#### M-26 — PostgreSQL SQL tabs refuse triggers, procedures and plain strings with a backslash

- Location: `crates/sql-intel/src/script.rs:728-737`
- Behaviour: PostgreSQL SQL tabs refuse, in both Execute and Run script, any statement containing the unquoted words PROCEDURE, TRIGGER, DECLARE, GO or DELIMITER (for example CREATE TRIGGER, a function that RETURNS trigger, or DROP PROCEDURE) and any plain string literal containing a backslash. The error text suggests running the statement individually, which hits the same check; triggers and procedures can still be created through the Administration dialog.
- Evidence: `split_script_policy` rejects the words regardless of provider (`sql-intel/src/script.rs:728-737`), and `scan_tokens` rejects the backslash (`:139`). The error is visible and nothing is sent.
- Fix: For PostgreSQL drop the word blocklist, or limit it to the first word of a statement for DELIMITER and GO. For backslashes, read standard_conforming_strings from the session, or accept a literal when both readings give the same boundaries, as `backslash_run` already does for filters. Correct the error text.

<a id="m-27"></a>

#### M-27 — Connecting fails when listing the tables takes too long

- Location: `crates/app/src/workspace/connections.rs:212`
- Behaviour: Connecting fails with "Connected, but loading database metadata timed out" when the table list plus the optional metadata exceed a fixed 15 seconds. Because each optional reader is capped at 5 seconds and they run in parallel, this only happens when listing tables itself takes more than about 10 seconds. If only the column reader exceeds its 5 seconds, the connection opens without column or primary-key metadata, so column completion is missing and row edits match on all original values until a refresh succeeds.
- Evidence: A `list_tables` error or the 15-second limit drops a working connection (`connections.rs:212-219`). Optional readers run concurrently with a 5-second limit and only mark their data as unavailable (`metadata_state.rs:32-47`).
- Fix: Open the session as soon as ping and list_tables succeed. Load columns, indexes, constraints, sizes and foreign keys in the background with per-feature states, which MetadataStates already supports. Load DDL and sizes per table on demand when Properties opens. A metadata timeout should mark metadata unavailable, not fail the connection.

<a id="m-28"></a>

#### M-28 — Backup, restore and maintenance never appear for MySQL and SQLite

- Location: `crates/app/src/workspace/connections.rs:262`
- Behaviour: Backup, restore and maintenance never appear for MySQL or SQLite connections, because the app keeps the live connection config only for PostgreSQL and the menu check needs it. The guide and the ticked roadmap item P2-02 say all three providers have these actions, and the menu gives no explanation for their absence.
- Evidence: `connections.rs:262-263` is the only place that keeps the live config, and only for PostgreSQL. `native_backup_modal.rs:106-110` needs it. Already recorded as NAV-09 FAIL in `docs/testing/2026-11-23-test-findings.md`.
- Fix: Store the live config for every native provider. First check the other readers of connection_config (session_monitor.rs:133, drop_object_modal.rs:98, administration.rs:132), which may use Some as a PostgreSQL check. Add a workspace test that the entries exist per provider.

<a id="m-29"></a>

#### M-29 — Deleting a saved connection has no confirmation

- Location: `crates/app/src/workspace/connections.rs:682`
- Behaviour: Choosing Delete in a connection's context menu removes the saved profile, its stored passwords and its diagram layout at once, and closes the live session. There is no confirmation or undo; only unsaved grid or column edits stop it.
- Evidence: The menu action calls `delete_saved_connection` directly (`nav_context_menu.rs:742`). The save also deletes stored secrets and diagram positions (`connection_config.rs:616-626`).
- Fix: Show a confirmation that names the connection and says the stored credentials are removed. Optionally keep the last deleted profile for an undo.

<a id="m-30"></a>

#### M-30 — TLS is either off or fully verified

- Location: `crates/db-wire/src/postgres/mod.rs:136`
- Behaviour: TLS is either off or fully verified: there is no encrypted-without-verification mode and no field for the expected server name. A server that requires TLS cannot be reached if its certificate name does not match the host entered, or if its private CA or self-signed certificate is not available to supply as the root CA.
- Evidence: `tls_connector` always verifies the certificate and hostname (`postgres/mod.rs:137-157`). A custom root CA is supported. Strict verification is a documented default.
- Fix: Keep full verification as the default. Add explicit modes (verify-full, verify-ca, require without verification) with a clear warning on the weakest, and a separate field for the expected server name.

<a id="m-31"></a>

#### M-31 — New PostgreSQL and MySQL profiles start with TLS off

- Location: `crates/app/src/workspace/connection_state.rs:656`
- Behaviour: New PostgreSQL and MySQL profiles start with TLS off, and the PostgreSQL driver then disables TLS entirely instead of trying it first. A remote host used with the defaults carries queries and results in clear text, an active network attacker can obtain the password, and the app shows no warning beyond the unchecked TLS box.
- Evidence: The preset enables TLS only for SQL Server (`connection_state.rs:656`), and the PostgreSQL driver then uses `SslMode::Disable` (`postgres/mod.rs:306`). Servers that require TLS reject the connection.
- Fix: Turn TLS on by default for non-loopback hosts without an SSH tunnel. When it is off for such a host, show a warning in the dialog and an unencrypted marker on the connection. Refuse PostgreSQL cleartext password authentication without TLS unless the user explicitly allows it.

<a id="m-32"></a>

#### M-32 — PostgreSQL restore does not check client versions

- Location: `crates/app/src/native_backup/postgres.rs:260`
- Behaviour: PostgreSQL restore converts the archive to a script with pg_restore and runs it through psql, without checking client versions. With a pg_restore older than the August 2025 fixes for CVE-2025-8714 and CVE-2025-8715, a hostile archive could run psql meta-commands, including shell commands, as the desktop user. This is inferred from the code path and the advisories and was not reproduced.
- Evidence: The archive is converted by `pg_restore` and run by `psql` (`native_backup/postgres.rs:260-309`), and `Tool::resolve` has no version check (`tools.rs:36-65`). The guide already asks for a trusted backup.
- Fix: Check `pg_restore --version` and `psql --version` before a restore and refuse versions without the `\restrict` fix, with a clear message. Alternatively restore with `pg_restore --dbname`, which does not interpret meta-commands, and move the empty-target guard to a separate locking session. State the minimum client version in docs/PROVIDERS.md.

<a id="m-33"></a>

#### M-33 — CI has no dependency audit

- Location: `.github/workflows/ci.yml:1`
- Behaviour: CI has no dependency audit and no automated dependency updates, and the 14 vulnerability findings recorded in a plan document were never listed or triaged. The SSH library is locked at russh 0.46.0, which matches five published advisories; the one clearly reachable in this app is an unbounded decompression issue that only the already trusted jump host could trigger.
- Evidence: None of the three workflows runs an audit. A comparison of `Cargo.lock` with a RustSec copy from 2026-11-15 gave 13 vulnerability advisories, five of them for russh 0.46.0. Bundled SQLite also matches RUSTSEC-2026-0459, which needs a crafted database and WAL file.
- Fix: Upgrade to a current russh release (russh-keys is merged into it) and rerun the SSH tests. Set an explicit Preferred list without zlib. Add a scheduled and pull-request `cargo deny check advisories` job with documented ignores for unreachable findings, and enable Dependabot for cargo and github-actions.

<a id="m-34"></a>

#### M-34 — CI never runs the live database tests of the app crate

- Location: `.github/workflows/ci.yml:92`
- Behaviour: CI never runs the app crate's live PostgreSQL and MySQL tests, including those for the row-edit save path, because the database job covers only the other crates. The native backup and drop-object live tests also pass silently when unconfigured, even if FASTDB_REQUIRE_DB_TESTS is set.
- Evidence: The database job tests four library crates only (`ci.yml:91-92`). The native backup and drop-object tests return early without checking `FASTDB_REQUIRE_DB_TESTS`.
- Fix: Add `-p fastdb-app` with its system libraries to the db-integration job, or move those tests into db-wire. Route every live test through one shared helper that fails when the REQUIRE variable is set. Check in fixtures for the native backup tests.

<a id="m-35"></a>

#### M-35 — The legacy connection test fixture should use neutral values

- Location: `crates/app/src/workspace/connection_config.rs:757`
- Behaviour: The legacy connection test fixture does not use neutral placeholder values.
- Fix: Use neutral values such as `db.example.test`.

## Low findings

<a id="l-01"></a>

#### L-01 — A failed Auto save on a closed session leaves a transaction open

- Location: `crates/app/src/workspace/table_session.rs:214`
- Behaviour: After a table session was closed (reconnect, cancel or timeout), a failed Auto-mode save rolls back its batch but leaves the transaction open, with Commit and Rollback disabled in Auto mode. It ends when a later save succeeds, when the user switches to Manual and rolls back, or when the tab closes. PostgreSQL is most exposed, because reloading the table does not reset the state.
- Fix: Decide on whether apply() itself opened the transaction (a local `began` flag) instead of the initial state string, and roll back fully in that case for Boundary::Commit, including the SAVEPOINT failure path. Do not discard the ROLLBACK result; close the session if it fails. Add a test with initial_state 'Session closed'.

<a id="l-02"></a>

#### L-02 — Transaction state is display text compared by literal

- Location: `crates/app/src/workspace/pinned_script.rs:275`
- Behaviour: Transaction state is stored as display text and compared by literal across modules, and the failed state is already spelled two ways. The mismatch has no user-visible effect today: only the SQL Server session can report that state, SQL Server is disabled in the app, and its code path does not read the mismatched text. The risk is that rewording a label could silently break a transaction check.
- Fix: Replace the String with an enum (Idle, Active, Failed, Closed, Unknown) defined next to ScriptEvent in db-wire, with one label() function for display and one function that applies script events to it.

<a id="l-03"></a>

#### L-03 — Deletes run after inserts, so replacing a row with the same key fails

- Location: `crates/db-wire/src/sql.rs:303`
- Behaviour: Save runs staged deletes after updates and inserts. Deleting a row and inserting a replacement with the same primary or unique key in one Save therefore fails with a duplicate-key error and rolls back, unless the constraint is deferred. Saving the delete first works.
- Fix: Emit DELETEs first, then UPDATEs, then INSERTs. Check the case where a new child row and a deleted parent row are staged in one self-referencing table, and update the order asserted in writes_preserve_order_keys_null_and_escaping.

<a id="l-04"></a>

#### L-04 — Editing an untyped SQLite column turns numbers into text

- Location: `crates/db-wire/src/sql.rs:203`
- Behaviour: In a SQLite table with a typed primary key, editing a number in a column that has no declared type stores it as text, so later numeric comparisons and ordering treat it differently. In a table with no primary key, such as one made by CREATE TABLE AS SELECT, saving an edit to a row that holds a number in an untyped column is refused instead, because the row lookup compares it with a text literal.
- Fix: Keep the SQLite storage class of each original cell, or read typeof() for untyped columns. When the original was INTEGER or REAL and the new text parses as a number, write an unquoted numeric literal; compare keys the same way.

<a id="l-05"></a>

#### L-05 — Enter runs Drop, Truncate or Create at once in the schema dialog

- Location: `crates/app/src/workspace/schema_action_modal.rs:690`
- Behaviour: In the schema action dialog, Enter immediately executes any action, including Drop Table, Truncate and Drop Column, with no typed confirmation and no check for staged edits or open transactions. In Create Table, Enter creates the table without a column that is typed but not yet added. The dialog does show a red warning and the SQL preview first.
- Fix: For is_destructive() actions, do not bind Enter to execute; require a click or a typed name for DROP TABLE and TRUNCATE. Reuse drop_object_blocker for open transactions and staged edits. In Create Table, make Enter in a column field add the column.

<a id="l-06"></a>

#### L-06 — PostgreSQL jsonb operators `?`, `?|` and `?&` are read as parameters

- Location: `crates/sql-intel/src/params.rs:446`
- Behaviour: On PostgreSQL the jsonb operators `?`, `?|` and `?&` are read as bind parameters, so a query that uses them opens the parameter dialog and any normal value produces a syntax error.
- Fix: On PostgreSQL, do not treat `?|` and `?&` as parameters, and treat a lone `?` between two operands as an operator, or add a Run as written action. Document the behaviour.

<a id="l-07"></a>

#### L-07 — A dead ODBC connection is not reopened for metadata calls

- Location: `crates/db-wire/src/odbc.rs:210`
- Behaviour: The ODBC driver keeps its shared connection after a communication error and never reopens it, so navigator and metadata calls can keep failing until the user reconnects, unless the vendor driver restores the connection itself. ODBC providers are disabled in the current desktop app, so users cannot reach this today.
- Fix: After a failed operation, check whether the connection is dead and set the slot to None so the next call reconnects. Do not retry the failed statement automatically.

<a id="l-08"></a>

#### L-08 — A SQL Server batch that starts with a row count drops a later SELECT

- Location: `crates/db-wire/src/odbc.rs:472-490`
- Behaviour: On SQL Server, a batch whose first statement returns only a row count, such as INSERT followed by SELECT without SET NOCOUNT ON, shows the affected-row count and silently drops the SELECT's rows. SQL Server is disabled in the current desktop app.
- Fix: While advancing, stream the first result that has columns, and send a notice for any further sets that are discarded.

<a id="l-09"></a>

#### L-09 — One invalid UTF-16 value fails the whole ODBC result

- Location: `crates/db-wire/src/odbc.rs:449`
- Behaviour: In the ODBC driver, one value containing invalid UTF-16 (an unpaired surrogate) aborts the query at that row, so the remaining rows cannot be read. ODBC providers are disabled in the current desktop app.
- Fix: Decode with from_utf16_lossy for display and send one notice that some values contained invalid UTF-16. Mark affected results as not editable.

<a id="l-10"></a>

#### L-10 — PostgreSQL import uses small INSERT batches instead of COPY

- Location: `crates/db-wire/src/postgres/transfer.rs:66`
- Behaviour: PostgreSQL import and transfer send batches of at most 256 rows one at a time and prepare the INSERT again for each batch, so every batch costs at least two network round trips; COPY is not used. By calculation, not measurement, 10 million rows at 20 ms latency spend about 26 minutes on round trips alone, and commit per batch adds several more round trips per batch.
- Fix: Cache the prepared statement for full-size batches and pipeline prepare and execute as a first step. Then add a COPY FROM STDIN path for PostgreSQL for ordinary tables. For commit per batch, commit every N batches and validate the destination once per run. Add an import throughput benchmark.

<a id="l-11"></a>

#### L-11 — Export and import publish progress for every row

- Location: `crates/app/src/workspace/export.rs:319`
- Behaviour: Export all and CSV import/transfer publish progress for every row, and the UI loop that reads it has no throttle and notifies the whole workspace each time. Values are merged and drawing is per frame, so the confirmed cost is needless main-thread work and re-rendering of every pane during the transfer; a frozen window is possible when rows arrive faster than the loop runs, but this was not measured.
- Fix: Publish progress at most every 50-100 ms or every few thousand rows, plus once at the end. In the UI loop, wait on a background timer between updates and notify only the pane that shows the message.

<a id="l-12"></a>

#### L-12 — Each editor key press makes several passes over the whole document

- Location: `crates/ui-editor/src/editor_view.rs:200`
- Behaviour: Each text edit in the SQL editor copies the whole document twice and re-sums the glyph width of every character on the UI thread. While a word is typed, completion adds one more pass: either tokenizing the full text (if the text before the caret contains an identifier followed by a dot) or uppercasing everything before the caret, but not both.
- Fix: Read only the statement or a bounded window around the caret for completion, using rope slices for word_start and the dot check. Run lookup on the background executor with a revision guard. Keep glyph widths across revisions and re-measure only edited lines.

<a id="l-13"></a>

#### L-13 — The grid header builds every column on each frame

- Location: `crates/ui-grid/src/grid_element/header.rs:42`
- Behaviour: The grid header builds about 10 elements for every displayed column on each render, while body rows build only the visible columns. A 500-column result therefore creates about 5,000 header elements per scroll event; tables of ordinary width are barely affected.
- Fix: Reuse visible_columns in render_header with a leading spacer of cols_offset and a trailing spacer for the remaining width. Add a 500-column case to the benchmark.

<a id="l-14"></a>

#### L-14 — Column widths are measured on the UI thread for every column

- Location: `crates/ui-grid/src/grid_element/widths.rs:83`
- Behaviour: Column auto-fit shapes up to 100 sampled rows for every column, visible or not, on the UI thread during render, and starts again from the first row whenever more of those 100 rows arrive. A 500-column result needs up to 50,000 shaped strings in one frame; the cost ends once 100 rows are sampled, and its duration was not measured.
- Fix: Measure only the visible columns plus a small margin, and the others when first scrolled to. Continue from cell_widths_rows and fold into the existing maximum. Optionally cap the work done per frame.

<a id="l-15"></a>

#### L-15 — The Text view is one element with up to 2,000 rows

- Location: `crates/app/src/workspace/data_panel.rs:367`
- Behaviour: The Text result view formats up to 2,000 rows across all displayed columns on the UI thread and hands them to gpui as one text element. Formatting repeats whenever the row count changes, and every later render still walks all glyphs, visible or not. With the default 200-row fetch the cost is much smaller than the 200,000-cell worst case.
- Fix: Keep the formatted lines as a Vec<SharedString> and render them with uniform_list, clipping each line to the horizontal viewport. Build the text on the background executor and show a loading state on a cache miss.

<a id="l-16"></a>

#### L-16 — The staged changeset is cloned on every grid render

- Location: `crates/ui-grid/src/grid_element/rows.rs:29`
- Behaviour: The staged changeset is fully cloned on every grid render and before every staged change, and up to 500 full copies are kept for undo. This is negligible for normal edits and only matters after staging a very large number of rows, for example marking 200,000 loaded rows for deletion.
- Fix: Hold the changeset as Arc<Changeset>, clone the Arc in render and use Arc::make_mut in stage. Undo snapshots then share memory until they are modified.

<a id="l-17"></a>

#### L-17 — The session file is written with fsync on the UI thread

- Location: `crates/app/src/workspace/preferences.rs:362`
- Behaviour: Opening a table in a new tab, opening a script, closing a tab, finishing a panel resize or toggling the sidebar serializes the session and writes it with an fsync on the UI thread. For a new table tab this happens before the query starts, so a slow disk delays both the UI and the query for the length of that write.
- Fix: Snapshot the session on the UI thread and hand serialization and the atomic write to the existing SaveQueue or background executor, keeping only the latest pending snapshot. Keep a synchronous flush for quit.

<a id="l-18"></a>

#### L-18 — Benchmarks miss the published targets and do not cover the UI paths

- Location: `benchmarks/thresholds.json:5`
- Behaviour: The latest recorded benchmarks (2026-11-02 on macOS, 2026-11-17 on Linux) miss the published aspirational targets for startup, idle memory, million-row peak memory and scrolling; for example idle memory is 88-99 MiB against a 35 MB target. The benchmark is run manually, its absolute budgets are loose unless a baseline is supplied, it does not time live grid updates, export, import or catalog loading, and it has not been re-captured since the December pager changes.
- Fix: Put measured values next to the targets in performance-goals.md. Tighten absolute budgets to about 1.3x current medians per host. Extend the runner to stream through the real start_query path, add a 1M-row PostgreSQL case plus export, import and catalog-load cases, and re-capture on macOS and Linux after the December pager work.

<a id="l-19"></a>

#### L-19 — README lists four providers that the app disables

- Location: `README.md:19`
- Behaviour: The README highlights list MariaDB, Db2, Oracle and SQL Server as supported providers, but the app disables all four with 'Feature is coming'. The README's status note names only PostgreSQL, MySQL and SQLite as working, so the page contradicts itself.
- Fix: Reword the README highlight to the three enabled providers and list the others as planned. Consider enabling MariaDB first, since it shares the MySQL driver, after one live acceptance pass.

<a id="l-20"></a>

#### L-20 — Indexes and constraints can be dropped but not created

- Location: `crates/db-wire/src/sql/schema_ddl.rs:13`
- Behaviour: The navigator can drop indexes and constraints but has no action to create them, although roadmap item P1-02 is ticked for both. Users must write the DDL in the SQL editor, where a CREATE INDEX snippet exists. Changing an existing column's type or default through the column editor works only on PostgreSQL.
- Fix: Add CreateIndex and AddConstraint (unique, foreign key, check) actions using the existing preview, validate and execute modal. Until then, untick or split P1-02 and list the gap in not-built-yet.md.

<a id="l-21"></a>

#### L-21 — Linux has no entry point for About and the manual update check

- Location: `crates/app/src/app_menu.rs:1`
- Behaviour: On Linux there is no way to open About or start a manual update check, because both exist only in the macOS menu bar. The updates page still points to that menu without a Linux note. Automatic checks, at most once every 24 hours at launch, and the update badge still work.
- Fix: Add an in-window app menu or a small overflow button on Linux with About, Check for Updates and Quit. That also gives the other menu commands a Linux home. Add the platform note to updates.md.

<a id="l-22"></a>

#### L-22 — The SQL editor guide does not match the app

- Location: `docs/guide/sql-editor.md:9`
- Behaviour: The SQL editor guide says Find / Replace is unreachable although this branch adds it to the rail menu and Cmd/Ctrl+F, and it describes Isolation and Autocommit dialogs and a Begin button that the app does not show. The navigator guide says reopening a table keeps its results, but the app re-runs the query from the first chunk unless there are staged edits.
- Fix: Update sql-editor.md, shortcuts.md and not-built-yet.md. Describe the transaction mode menu as it is and delete the two unused dialogs. Either stop reloading on reselect or correct the navigator page.

<a id="l-23"></a>

#### L-23 — Maintainer docs contradict the code

- Location: `docs/development/architecture.md:48`
- Behaviour: Several maintainer docs contradict the code: architecture.md calls SSH an unused stub and omits the script-session execution path, CLAUDE.md and AGENTS.md say passwords are stored in plain text, building.md says the updater does not verify signatures, and installation.md still describes v0.1.0. ci/build-macos.sh, still offered in building.md, hard-codes version 0.2.0, so it would label a 0.3.0 build as 0.2.0.
- Fix: Correct the four files in one docs commit. Retire milestones.md in favour of the roadmap, so status lives in one place. Generate or check the release facts on the installation page during the release checklist.

<a id="l-24"></a>

#### L-24 — A script that cannot be opened or created fails without a message

- Location: `crates/app/src/workspace/script_tabs.rs:66`
- Behaviour: When a SQL script cannot be read or created, the '+ SQL' button and the script-opening actions do nothing visible; the error goes only to standard output, which is not visible when the app is launched from Finder. If a connection's newest script is unreadable, '+ SQL' keeps failing silently for that connection.
- Fix: Show these errors through an existing surface, such as last_error on the active tab, the status bar or the script chooser. Also write a rotating log file in the config directory so Finder launches leave diagnostics.

<a id="l-25"></a>

#### L-25 — Socket discovery tries /tmp first, also on Linux

- Location: `crates/platform-hal/src/socket.rs:17`
- Behaviour: Local socket discovery tries /tmp before the system directories on Linux as well as macOS and checks only that the path exists. On a shared Linux host, another local user could place a listening socket at /tmp/.s.PGSQL.5432 or /tmp/mysql.sock and receive the database password from a localhost profile that has sockets enabled.
- Fix: On Linux, try the system directories first and drop /tmp or make it opt-in. Before use, check with lstat that the path is a socket owned by root, the current user or the expected service account, and check peer credentials after connecting (like libpq `requirepeer`).

<a id="l-26"></a>

#### L-26 — The signed update manifest is not bound to a version

- Location: `crates/app/src/updater/verification.rs:195`
- Behaviour: The signed update manifest contains file names and hashes but no version, and the updater never compares the package version with the offered release tag. Someone able to publish GitHub releases without the signing key could re-publish an older signed build under a higher tag and have it installed as an update; they could not ship modified code this way.
- Fix: Put the version in the signed data, for example a `# version: X.Y.Z` line, a signed JSON manifest or a checked trusted comment. Require it to equal the offered tag and to be newer than the running version. Also compare CFBundleShortVersionString or the deb version before installing, and reject non-semver tags in the API path.

<a id="l-27"></a>

#### L-27 — History and scripts use default file permissions

- Location: `crates/app/src/workspace/script_saves.rs:27`
- Behaviour: Query history, scripts and connections.json are created with the default umask, typically 0644, and history and scripts stay on disk after their connection is deleted. History keeps the last 100 unique script statements per connection as plain text, including password literals such as in ALTER ROLE; other accounts can read them only where the home and config directories are accessible, mainly on some Linux setups.
- Fix: Create the config directory and its subfolders as 0700 and write these files as 0600 through one shared helper, tightening existing files at startup. Skip or mask statements with password clauses in persisted history, add a Clear history action, and offer to remove history when a connection is deleted.

<a id="l-28"></a>

#### L-28 — CI actions use movable tags and most jobs declare no permissions

- Location: `.github/workflows/ci.yml:84`
- Behaviour: Actions are referenced by movable tags, and three of the four ci.yml jobs do not declare token permissions, so they inherit the repository default. A compromised third-party action would run in CI with that token; whether it could write to the repository depends on settings that were not checked, and signed releases are separately gated by an environment approval.
- Fix: Add top-level `permissions: contents: read` to ci.yml and `persist-credentials: false` to checkouts. Pin every action to a full commit SHA with a version comment and let Dependabot update them. Pin the exact Rust version in rust-toolchain.toml.

<a id="l-29"></a>

#### L-29 — The macOS updater replaces the bundle in place and ignores a failed ZIP copy

- Location: `crates/app/src/updater.rs:695`
- Behaviour: When a macOS update is installed from the ZIP asset, the app ignores a failed copy and reports the update as complete. This path runs only if a release has no DMG, which the release workflow prevents. Both the ZIP and DMG paths overwrite the installed app in place, so a copy that fails part-way can leave a damaged bundle.
- Fix: Copy to a sibling path on the same volume, verify it with `codesign --verify` and a version check, then rename into place and keep the old bundle until that succeeds. Propagate every command failure. Stop re-signing, because the shipped bundle is already signed at build time.

<a id="l-30"></a>

#### L-30 — Workspace keeps growing as one shared object

- Location: `crates/app/src/workspace/mod.rs:190`
- Behaviour: The Workspace struct has 55 direct fields, and its implementation is spread over 71 files with about 370 methods that share mutable access to tabs, connections and operations. TabState has 52 fields and still mixes table, script and column-editor tabs. Both have grown since the November plan recorded 33 and 45 fields.
- Fix: Do not attempt one large rewrite. Move self-contained dialogs (schema action, import, native backup, administration, session monitor) into child entities that emit events, following UpdateController. Then split TabState into a shared part plus an enum of Table, Script and Column. Stop adding direct Workspace fields for new features.

<a id="l-31"></a>

#### L-31 — Provider capabilities are hard-coded lists in the app

- Location: `crates/app/src/workspace/catalog_panel.rs:60`
- Behaviour: Several features, such as native table DDL and table data search, are gated by hard-coded provider lists in the app, although the driver trait already reports lack of support by returning None. No enabled provider is affected. If MariaDB were enabled, table data search would be missing and the DDL pane would show only the generated preview, although the shared MySQL driver supports both.
- Fix: Add a capability struct returned by the driver, extending metadata_capabilities(), that covers relation DDL, data search, plans, actual plans, isolation levels, native backup, session monitor and object drop. Replace the matches! and == gates with it. Keep exhaustive matches only for connection form defaults.

<a id="l-32"></a>

#### L-32 — Session, transaction and provider SQL logic lives in the UI crate

- Location: `crates/app/src/workspace/table_session.rs:141`
- Behaviour: The transaction and savepoint protocol for saving row edits, the per-provider isolation SQL and the native backup code (about 1.8k lines) live in the UI crate rather than in db-wire. Each driver's apply_row_changes repeats the exactly-one-row rule but is bypassed in production, so the db-wire tests that call it do not exercise the save path users run.
- Fix: Move table_session, transaction_mode and the SQL half of session_controls into db-wire behind ScriptSession methods such as savepoint, set_isolation and apply_batch. Move native_backup into its own crate or into db-wire. They have few or no GPUI dependencies, so most of the move is mechanical.

<a id="l-33"></a>

#### L-33 — The older query path is unreachable but still maintained

- Location: `crates/app/src/workspace/query.rs:300`
- Behaviour: With any live connection the older query execution loop (query.rs:300-457) and the fallback save path in data_edit.rs cannot run, because every shipped driver supports script sessions and is routed to newer code. It is dead code that can absorb fixes by mistake. The callers in run_saved_query and the parameter dialog still handle disconnected tabs and must be kept or replaced.
- Fix: Decide that a script session is mandatory for a driver and remove the capability flag and the old path. Then merge the pinned-script and table loops into one runner with a small per-kind handler. Remove the file-wide allow(dead_code). Confirm reachability with the compiler, which was not run for this review.

<a id="l-34"></a>

#### L-34 — The list of open overlays is kept by hand in three places

- Location: `crates/app/src/workspace/menu_command.rs:101`
- Behaviour: The list of open dialogs and menus is maintained by hand in three places: rendering, key routing and the menu guard. The render and menu-guard lists match today, but a new dialog missed in the guard would let menu commands act on the tab hidden behind it.
- Fix: Hold one active-overlay enum, or an ordered overlay list, and derive rendering order, key target and the menu guard from it.

<a id="l-35"></a>

#### L-35 — The 2026-11-03 architecture plan has outdated figures

- Location: `docs/plans/2026-11-03-codebase-architecture-improvements.md:206`
- Behaviour: In the 2026-11-03 architecture plan, most data-pipeline items are done, while the editor element count, concurrent queries, typed tab state, keyboard routing and Workspace decomposition items remain open. Its baseline figures are out of date: Workspace now has 55 fields across 71 files, against the recorded 33 fields and 40 files.
- Fix: Record the transaction-state invariant under P3-04 as its evidence, refresh the baseline numbers, and schedule P1-02 and P1-03 before adding more tab features.

<a id="l-36"></a>

#### L-36 — No test builds a Workspace, and two session tests check nothing useful

- Location: `crates/app/src/workspace/preferences.rs:633`
- Behaviour: No automated test constructs the main Workspace, so session restore, connect-and-save and quit-with-unsaved-work are not tested as whole flows. Two tests in preferences.rs do not call the code they are named after: the session-restore test never calls restore_session, and the font-size test checks only the standard clamp function.
- Fix: Let Workspace::new take its config directory, credential store and SQL log, then add a small set of gpui tests for restore, autosave, quit with dirty tabs, and connect/save. Replace the two tautological tests with ones that call the real setter and restore_session.

<a id="l-37"></a>

#### L-37 — The Rust toolchain is described as pinned but follows stable

- Location: `rust-toolchain.toml:2`
- Behaviour: The Rust toolchain is described as pinned but follows the latest stable release, and CI treats clippy warnings as errors, so a new Rust release can fail unrelated pull requests. A release may be built with a newer compiler than the one CI used for that commit, although the release workflow reruns the workspace tests on it first, without the live-database tests.
- Fix: Pin an exact version in `rust-toolchain.toml`, bump it in its own commit, and add `--locked` to the ci.yml cargo commands.

<a id="l-38"></a>

#### L-38 — Unused session dialogs are hidden by allow(dead_code)

- Location: `crates/app/src/workspace/session_controls.rs:219`
- Behaviour: The SQL editor guide describes preview dialogs for Isolation and Autocommit that the app no longer opens; the transaction menu now applies these settings directly. The two old dialog functions remain as unused code hidden by allow(dead_code), and pinned_script.rs suppresses dead-code warnings for the whole file.
- Fix: Delete the two unused dialogs or wire them up, and correct the guide. Remove the file-level allow and the unused parameter so the compiler reports dead code again.

<a id="l-39"></a>

#### L-39 — Nine app functions are longer than 400 lines

- Location: `crates/app/src/workspace/schema_action_modal.rs:702`
- Behaviour: Nine render and key-handling functions in the app crate are longer than 400 lines, led by render_schema_action_modal at 803 lines and handle_workspace_key_down at 519. By an approximate count, about 24 non-test functions in that crate exceed 200 lines.
- Fix: Extract per-section render helpers and a shared tab-button widget, and split the key handler by focus target. Do it when each file is next touched rather than as one large refactor.

## Architecture figures

| Figure | 2026-11-03 plan | `84322a5` |
| --- | --- | --- |
| Lines in `crates/app` | 23,481 | 62,200 |
| Fields of `Workspace` | 33 | 55 |
| Fields of `TabState` | 45 | 52 |
| Files with an `impl Workspace` block | 40 | 71 |

- `crates/` holds 106,238 lines of Rust, tests included; `app` is 59% of it.
- The growth comes from new features, not from duplication. Each feature adds fields and methods to the same entity instead of owning its state.
- 171 production lines in 31 app files name a concrete provider (script count, accurate to a few percent).
- In the [2026-11-03 plan](../plans/2026-11-03-codebase-architecture-improvements.md), the data pipeline items are done. P1-01, P1-02, P1-03, P2-02, P2-06, P2-07, P3-03 and P3-04 are open.
- `software_update` is a working model for extracting a feature: its own entity, which `Workspace` only observes.

## Performance against the targets

Figures recorded earlier in [VALIDATION.md](../../benchmarks/VALIDATION.md) (macOS 2026-11-02, Linux 2026-11-17); they were not measured again. The [targets](../development/performance-goals.md) are described there as aspirational.

| Metric | Target | macOS | Linux |
| --- | --- | --- | --- |
| Startup | < 120 ms | 836 ms | 124–137 ms warm, 323 ms cold |
| Idle memory | < 35 MB | 99 MiB | 88–90 MiB |
| Peak memory, 1M rows | ~80 MB | 204 MiB | 182–184 MiB |
| Grid scroll, p95 | 120 FPS (8.3 ms) | 19.6 ms | 33.5 ms |

The benchmarks scroll a finished SQLite result. They do not exercise the SQL editor (H-08) or the navigator (H-09).

## Strengths to keep

- Each tab owns a physical session, and cancel ends that session, so a late cancel cannot hit a later statement (`crates/db-wire/src/script.rs`).
- Every row edit must affect exactly one row or the batch rolls back (`crates/app/src/workspace/table_session.rs:186`).
- An unreadable spilled page is an error, never NULL (`crates/db-wire/src/sql.rs:207-245`).
- PostgreSQL NUMERIC is decoded exactly, without floats (`crates/db-wire/src/postgres/binary_decoder.rs`).
- Crate dependencies point one way, and no library depends on the app.
- TLS always verifies when it is on, SSH requires a pinned host key, and updates are checked with minisign and SHA-256.
- Native backup tools receive passwords through 0600 temporary files, not through arguments.

## Not covered

- Behaviour in the running app and against live databases, except for the four reproduced findings.
- `crates/db-wire/src/sql/schema_ddl.rs`, `postgres/query_edit.rs` and `postgres/objects.rs`, the query plan parsers, most of the ER diagram code and `xtask` were searched but not read in full.
- The patched crates in `vendor/` were not compared with upstream.
- Read-only mode allows a SELECT that calls a function with effects outside the transaction. Whether that is intended was not decided.
