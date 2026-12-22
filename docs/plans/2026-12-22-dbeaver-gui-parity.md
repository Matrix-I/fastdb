# DBeaver GUI Parity Implementation Plan
> **For agentic workers:** REQUIRED SUB-SKILL: subagent-driven-strict or executing-plans-strict. Tasks are `### Task N: <name>`; steps use `- [ ]`.

**Goal:** Close the five differences found when FastDB and DBeaver were compared side by side on the same SQLite data (2026-12-22): numeric columns, SQL error display, the crowded result footer, the deep SQLite navigator tree, and SQLite triggers.

**Architecture:** Two reader changes in `db-wire` (column types, trigger catalog), one alignment rule in `ui-grid`, one optional underline range in `ui-editor`, and the rest in `crates/app/src/workspace`. Every decision sits in a function that unit tests can call, because GPUI windows cannot be built in this project's tests (`test-support` is not enabled). Views only draw the result.

**Tech Stack:** Rust 2024, GPUI 0.2.2, rusqlite; crates `db-wire`, `ui-grid`, `ui-editor`, `fastdb-app`. No new dependency.

**Branch:** `feature/dbeaver-gui-parity`

**Plan review:** Approved, round 2; rejected: none

## Confirmed Requirements
The user was offered options for each point, was told that asking for execution would be read as accepting every recommendation, and replied "plan xong giao cho implementor làm, xong thì QA vô test" (2026-12-22). Items 1–6 are therefore `(delegated)`.

1. SQLite columns declared `NUMERIC` or `DECIMAL`, with or without `(p,s)`, are numeric. Non-numeric text is refused in grid paste and transfer/import, as it is for `INTEGER` columns.
2. Every numeric column is right-aligned in the grid, keys included, for every provider.
3. A SQL error is shown in full, once, in the result area, with **Go to Error** and **Show log**. The failed statement is underlined in red until the text is edited or SQL runs again. The status bar keeps its one-line summary.
4. The result footer has one **Export ▾** menu holding the seven export entries, Transfer… and Import CSV…, in table and SQL tabs.
5. The SQLite navigator tree is connection → Tables, Views. Groups that do not apply are dropped. Commands of the removed levels stay available on the connection and the folders. Other providers keep their tree.
6. SQLite gets a trigger reader. The six navigator folders (Dependencies, References, Partitions, Triggers, Rules, Policies) show the same real data as Properties, and a folder the provider does not support is hidden.

DBeaver is a reference for layout and behavior only. No DBeaver asset is copied.

## Decision Log
- Requirements 1–6 → not posted: decided in chat, the project has no ticket for this work.
- 2026-12-22, after Task 9, on the user's request to match DBeaver's transaction button and the look of its grid. This overrides requirement 2 and the Scope Map row about `INTEGER(11)`:
  - Primary and foreign key number columns are left-aligned, other number columns right-aligned, as observed in DBeaver 26.3.0. SQL results have no key information, so their numbers are right-aligned, except a column named `id`.
  - SQLite number declarations are typed by their base name whatever their arguments (`SMALLINT`, `INT(11)`, `DOUBLE PRECISION`); `TINYINT(1)`, `BOOL` and `BOOLEAN` stay text.
  - The transaction controls are Commit, Rollback, a borderless mode icon, the Auto/Manual box and a Transaction log button.

## Scope Map
**Invariant:** what the grid, editor, footer and navigator show about a column, a failed statement or a catalog folder is what the database reported, shown once, and no existing command becomes unreachable.

| Path | Decision |
| :--- | :--- |
| SQLite declared types of tables: `sqlite/metadata.rs:519`; of query results: `sqlite/mod.rs:148` | in (Task 1): both call `sqlite_decl_data_type` |
| Grid paste and key lookup validation, `grid_paste.rs:93,331` | in (Task 1): behavior follows the type, pinned by a test |
| Transfer/import conversion, `transfer/mapping.rs:155` | in (Task 1): pinned by a test |
| JSON export, `export/json.rs:69-81` | in (Task 1): numeric tokens of these columns become JSON numbers, any other text stays a string |
| Type badge, `ui-grid/src/grid_element.rs:186` | in (Task 1): changes to `123` through the type |
| Other SQLite declarations with arguments, such as `INTEGER(11)` | out: requirement 1 names NUMERIC/DECIMAL only, and typing them as 32-bit integers would newly refuse large values in paste |
| Grid data cells, NULL and DEFAULT included | in (Task 2) |
| Grid header, cell editor, Record view, Text view | out: requirement 2 is about grid columns; DBeaver keeps the header left-aligned |
| Properties → Triggers for SQLite | in (Task 3) |
| Navigator folders, all providers | in (Task 4) |
| Navigator tree for SQLite, its Shift+click range, filtered view | in (Task 5) |
| Catalogs-and-schemas search results on SQLite, `navigator_filter.rs:657-713` | out: a click still opens the connection node, which is where the tree now starts |
| Reveal active object, `navigator_reveal.rs:15-25` | in (Task 5): works unchanged because the relation folder keys stay the same; the range test covers the folder gate |
| Footer export buttons in table and SQL tabs | in (Task 6) |
| SQL-tab errors from Execute, Run script, Explain and parameterised runs | in (Tasks 7, 8) |
| Statement timeouts | in (Task 8): the timed-out statement is marked like any failed one |
| Runs cancelled by the user | in (Task 8): shown once like an error, but nothing is underlined, because no statement is wrong |
| Errors that are not from a statement (edit guards, save, export, session settings) | in (Task 8): same banner, no Go to Error |
| Table-tab errors | in (Task 8): the banner wraps and scrolls; there is no SQL editor, so no buttons |
| Runs on a driver without script sessions (`query.rs:153,215`) | out: every driver returns `supports_script_session() == true`, so the path is not reachable from a SQL tab |

## Impact Map
| Symbol | Callers / consumers | Change |
| :--- | :--- | :--- |
| `sqlite_decl_data_type` | `sqlite/mod.rs:148`, `sqlite/metadata.rs:519` | intended: NUMERIC/DECIMAL → `DataType::Numeric`; consumers listed in the Scope Map |
| `SqliteDriver::metadata_capabilities` | `catalog_panel.rs`, `connections.rs` metadata notices, Task 4 | intended: Triggers becomes Available |
| `CatalogState` loading in `catalog_panel.rs:145-215` | Properties sections | none: the request moves into a shared function |
| Displayed type names of SQLite NUMERIC columns: `details.rs:92`, completion `connections.rs:967`, `import_view.rs:426`, filter suggestions, Record view badge | through `ColumnMeta.data_type` | intended: they read as numeric |
| MySQL, MariaDB and ODBC navigator folders | tree under a table | intended: Rules and Policies disappear on MySQL/MariaDB (Unsupported). Folders whose reader is not implemented say so instead of "(No …)" |
| `visible_relations` | `visible_navigator_relations`, tests | intended: gains the `flat` argument |
| `script_menu_key` | `keyboard.rs:241`, its test | intended: becomes `popup_menu_key<T>` with the same behavior |
| `SqlEditorView::active_statement` | `query.rs`, `query_plan.rs`, `query_result_edit.rs:60`, tests | none: now derived from `active_statement_range` |
| `render_error_banner` | `script_view.rs:379`, `table_view.rs:486` | intended: takes the tab index and `cx` |
| `tab.script_status` after a failed run | status line `script_view.rs:263`, footer summary `table_view.rs:537` | intended: `None`, so the banner is the only full copy |

## Existing Data & States
- Text stored in a NUMERIC column (SQLite allows it): shown as is and right-aligned; JSON export writes it as a string; transfer reports the row as invalid.
- An empty CSV field for a NUMERIC column is refused unless it matches the NULL token, as for INTEGER. The guide says so.
- A trigger created with other letter case than its table (`ON Orders` for `orders`): matched, because SQLite names ignore ASCII case.
- A table dropped after the tree was loaded: the trigger reader returns an error, not an empty list.
- A folder that is still expanded when metadata is refreshed: its data is loaded again for the new metadata generation.
- An empty SQLite database: Tables and Views are shown, both empty.
- The text is edited while SQL runs, or the same result is shown after an edit: no underline and no Go to Error.
- The run fails before any statement starts (the session cannot open): banner only.

## Global Constraints
- English for code, comments, UI text and docs. Match the surrounding style; `cargo fmt`.
- No commits: leave changes in the working tree. The orchestrator records checkpoints.
- No new dependency, no change to public file formats or saved configuration.
- SQL is parameterized. Never log or show unredacted bound values: use the text already passed through `control.redact_*`.
- Nothing slow in `render`; database work runs on the shared runtime with a timeout.
- Never weaken or delete an existing test.
- `cargo clippy --workspace --all-targets -- -D warnings` stays clean.

## Technical Defaults
- NULL and DEFAULT placeholders in a numeric column are right-aligned with the column.
- A folder whose reader is not implemented stays visible and says "This metadata reader is not implemented for this provider yet.", as Properties does. Only `Unsupported` hides a folder.
- A navigator folder lists at most 200 names, then "… N more in Properties".
- A failed folder load is retried when the folder is opened again.
- The error text area is at most 160 px high and scrolls.
- The "Earlier committed/autocommit statements may remain applied" warning stays in the single error text.
- While an export runs, the footer shows **Cancel export** in place of the menu, and the progress text appears once, in the footer summary.
- The mark belongs to the result that shows the error: another result tab hides it, and going back shows it again.
- Comments directly before a statement are part of it, so the underline and Go to Error can start at a comment.

## Risks & Rollback
- No persisted data, schema or format changes. Rollback is reverting the change.
- JSON exports of SQLite NUMERIC columns now hold numbers instead of strings. The guide says so.
- Right alignment and underline drawing depend on GPUI layout, which unit tests cannot see. The end-to-end check in the last task covers them.

### Task 1: Type SQLite NUMERIC and DECIMAL columns as numeric
**Type:** Feature. **Test level:** unit and integration (real in-memory SQLite).

**Files:**
- Modify: `crates/db-wire/src/sqlite/mod.rs:211-220`
- Test: `crates/db-wire/tests/relation_metadata_test.rs`, `crates/app/src/workspace/grid_paste.rs` (tests), `crates/db-wire/src/transfer/mapping_tests.rs`

**Interfaces:** Consumes: none. Produces: `sqlite_decl_data_type(&str) -> DataType` returns `DataType::Numeric` for NUMERIC/DECIMAL.

- [x] Add the failing test to `relation_metadata_test.rs`:

```rust
#[tokio::test]
async fn sqlite_numeric_declarations_are_numeric_in_metadata_and_results() {
    use db_wire::DataType;
    let driver = SqliteDriver::new_memory();
    driver
        .execute_schema_ddl(
            "CREATE TABLE prices (a NUMERIC(10,2), b decimal(12, 4), c NUMERIC, d DECIMAL (5), \
             e INTEGER(11), f VARCHAR(10), g NUMERICAL);
             INSERT INTO prices VALUES (12.5, 1, 2, 3, 4, 'x', 'y')",
        )
        .await
        .unwrap();
    let expected = [
        DataType::Numeric,
        DataType::Numeric,
        DataType::Numeric,
        DataType::Numeric,
        DataType::Text,
        DataType::Text,
        DataType::Text,
    ];
    let columns = driver.list_columns("main", "prices").await.unwrap();
    assert_eq!(
        columns.iter().map(|c| c.data_type).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(columns[0].raw_type.as_deref(), Some("NUMERIC(10,2)"));
    let (pager, _, _) = driver.execute_query("SELECT * FROM prices").await.unwrap();
    assert_eq!(
        pager.columns.iter().map(|c| c.data_type).collect::<Vec<_>>(),
        expected
    );
    assert_eq!(pager.get_cell(0, 0).as_deref(), Some(b"12.5".as_slice()));
}
```

- [x] Run `cargo test -p db-wire --test relation_metadata_test sqlite_numeric`. Expected: FAIL, the first four columns are `Text`.
- [x] Implement:

```rust
/// Maps a declared column type to the engine's DataType
fn sqlite_decl_data_type(decl_type: &str) -> DataType {
    let declared = decl_type.to_uppercase();
    // Precision and scale do not change how SQLite stores the value
    let base = declared.split('(').next().unwrap_or_default().trim();
    if matches!(base, "NUMERIC" | "DECIMAL") {
        return DataType::Numeric;
    }
    match declared.as_str() {
        "INTEGER" | "INT" => DataType::Int4,
        "BIGINT" => DataType::Int8,
        "REAL" | "FLOAT" | "DOUBLE" => DataType::Float8,
        "BLOB" => DataType::Bytea,
        _ => DataType::Text,
    }
}
```

- [x] Run the same command. Expected: PASS.
- [x] Add characterization tests for the consumers (RED: n/a — the consumers do not change; these pin what the new type means). In `grid_paste.rs` tests:

```rust
    #[test]
    fn numeric_columns_refuse_text_that_is_not_a_number() {
        for value in ["12.50", "-3", "+0.1", "7"] {
            assert!(super::valid_text(DataType::Numeric, value), "{value}");
        }
        for value in ["abc", "", "1.2.3", "12,5", "-"] {
            assert!(!super::valid_text(DataType::Numeric, value), "{value}");
        }
    }
```

  In `mapping_tests.rs`, after line 86 (`(DataType::Numeric, "+0.1234…e-40", "1e"),`) add the refusal of plain text:

```rust
        (DataType::Numeric, "7", "abc"),
```

- [x] Run `cargo test -p db-wire` and `cargo test -p fastdb-app grid_paste`. Expected: PASS.
- [x] Checkpoint: Ready to commit: the four files — "feat(db-wire): type sqlite numeric and decimal columns as numeric"

### Task 2: Right-align numeric columns in the grid
**Type:** Feature. **Test level:** unit; drawing is checked end-to-end in the last task.

**Files:**
- Modify: `crates/ui-grid/src/grid_element.rs` (after `dbeaver_type_badge`, line ~208), `crates/ui-grid/src/grid_element/rows.rs:153-232`
- Test: `crates/ui-grid/src/grid_element/tests.rs`

**Interfaces:** Consumes: `DataType::Numeric` for SQLite (Task 1). Produces: `pub fn is_right_aligned(data_type: mem_engine::DataType) -> bool`.

- [x] Add the failing test in `mod state_and_width_tests`:

```rust
    #[test]
    fn only_number_columns_are_right_aligned() {
        use DataType::*;
        for kind in [Int2, Int4, Int8, Float4, Float8, Numeric] {
            assert!(is_right_aligned(kind), "{kind:?}");
        }
        for kind in [
            Bool, Text, Varchar, Date, Time, Timestamp, TimestampTz, Uuid, Json, Bytea, Unknown,
        ] {
            assert!(!is_right_aligned(kind), "{kind:?}");
        }
    }
```

- [x] Run `cargo test -p ui-grid only_number_columns`. Expected: FAIL, `is_right_aligned` not found.
- [x] Implement in `grid_element.rs`:

```rust
/// Whether a column's cells are drawn against the right edge, so digits line up
pub fn is_right_aligned(data_type: mem_engine::DataType) -> bool {
    use mem_engine::DataType::*;
    matches!(data_type, Int2 | Int4 | Int8 | Float4 | Float8 | Numeric)
}
```

  In `rows.rs`, directly before `cell_div = cell_div.child(display_text);` (after the cell-editor branch, so the editor keeps its layout):

```rust
                                if pager_clone.as_ref().is_some_and(|p| {
                                    p.columns.get(c).is_some_and(|column| is_right_aligned(column.data_type))
                                }) {
                                    // Takes the free space on the left. `justify_end` would push a
                                    // number wider than its column out on the left and hide its
                                    // leading digits.
                                    cell_div = cell_div.child(div().flex_1());
                                }
```

- [x] Run `cargo test -p ui-grid`. Expected: PASS.
- [x] Checkpoint: Ready to commit: the three files — "feat(ui-grid): right-align numeric columns"

### Task 3: Read SQLite triggers
**Type:** Feature. **Test level:** integration (real in-memory SQLite).

**Files:**
- Modify: `crates/db-wire/src/sqlite/metadata.rs` (after `relation_ddl`), `crates/db-wire/src/sqlite/mod.rs:298-316` and after `load_relation_ddl` (line ~436)
- Test: `crates/db-wire/tests/catalog_test.rs`, `crates/db-wire/tests/metadata_capabilities_test.rs`

**Interfaces:** Consumes: `CatalogRow`, `CatalogSection`. Produces: SQLite `load_catalog_section(schema, table, Triggers) -> Ok(Some(rows))`; other sections still `Ok(None)`.

- [x] Add the failing tests. In `catalog_test.rs`:

```rust
#[tokio::test]
async fn sqlite_triggers_belong_to_their_relation_and_keep_their_source() {
    let driver = SqliteDriver::new_memory();
    driver
        .execute_schema_ddl(
            "CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT);
             CREATE TABLE \"odd ' name\" (id INTEGER);
             CREATE VIEW recent AS SELECT * FROM orders;
             CREATE TRIGGER trg_b AFTER INSERT ON Orders BEGIN SELECT 1; END;
             CREATE TRIGGER trg_a BEFORE DELETE ON orders BEGIN SELECT 2; END;
             CREATE TRIGGER trg_view INSTEAD OF INSERT ON recent BEGIN SELECT 3; END;",
        )
        .await
        .unwrap();
    let triggers = async |table: &str| {
        driver
            .load_catalog_section("main", table, CatalogSection::Triggers)
            .await
    };
    let rows = triggers("orders").await.unwrap().unwrap();
    assert_eq!(
        rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["trg_a", "trg_b"]
    );
    assert_eq!(rows[0].kind, "Trigger");
    assert_eq!(
        rows[0].definition,
        "CREATE TRIGGER trg_a BEFORE DELETE ON orders BEGIN SELECT 2; END"
    );
    assert_eq!(rows[0].relation, None);
    let rows = triggers("recent").await.unwrap().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "trg_view");
    assert_eq!(triggers("odd ' name").await.unwrap(), Some(vec![]));
    let error = triggers("missing").await.unwrap_err();
    assert!(error.to_string().contains("no longer exists"), "{error}");
    let error = driver
        .load_catalog_section("temp", "orders", CatalogSection::Triggers)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("main schema"), "{error}");
}

#[tokio::test]
async fn sqlite_trigger_reader_reports_its_limits() {
    let driver = SqliteDriver::new_memory();
    let mut ddl = String::from("CREATE TABLE busy (id INTEGER);");
    for index in 0..257 {
        ddl.push_str(&format!(
            "CREATE TRIGGER t{index} AFTER INSERT ON busy BEGIN SELECT 1; END;"
        ));
    }
    driver.execute_schema_ddl(&ddl).await.unwrap();
    let error = driver
        .load_catalog_section("main", "busy", CatalogSection::Triggers)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("256 triggers"), "{error}");
}
```

  In `metadata_capabilities_test.rs`, after the `sqlite.support(F::Constraints)` assertion:

```rust
    assert_eq!(
        sqlite.support(F::Catalog(CatalogSection::Triggers)),
        S::Available
    );
    assert_eq!(
        sqlite.support(F::Catalog(CatalogSection::Dependencies)),
        S::NotImplemented
    );
```

- [x] Run `cargo test -p db-wire --test catalog_test --test metadata_capabilities_test`. Expected: FAIL, the reader returns `None` and the capability is `NotImplemented`.
- [x] Implement in `metadata.rs`:

```rust
const RELATION_EXISTS: &str = "SELECT EXISTS(SELECT 1 FROM main.sqlite_schema \
     WHERE type IN ('table', 'view') AND name = ?1 COLLATE NOCASE)";

// tbl_name keeps the letter case of the CREATE TRIGGER statement
const TRIGGERS: &str = r#"
SELECT name, CASE WHEN length(CAST(sql AS BLOB)) <= ?2 THEN sql END
FROM main.sqlite_schema
WHERE type = 'trigger' AND tbl_name = ?1 COLLATE NOCASE
ORDER BY name
LIMIT ?3
"#;

/// Triggers of a table or view with their source, bounded like the relation DDL reader
pub(super) fn triggers(conn: &Connection, table: &str) -> Result<Vec<CatalogRow>> {
    const MAX_TRIGGERS: usize = 256;
    const MAX_BYTES: usize = 1024 * 1024;
    let exists: bool = crate::sql_observer::observe!("SQLite", RELATION_EXISTS, |query| {
        conn.query_row(query, [table], |row| row.get(0))
    })?;
    anyhow::ensure!(exists, "Relation {table} no longer exists; refresh the connection");
    crate::sql_observer::observe!(
        "SQLite",
        TRIGGERS,
        |query| {
            let mut statement = conn.prepare(query)?;
            let mut rows =
                statement.query(rusqlite::params![table, MAX_BYTES, MAX_TRIGGERS + 1])?;
            let mut triggers = Vec::new();
            let mut bytes = 0;
            while let Some(row) = rows.next()? {
                anyhow::ensure!(
                    triggers.len() < MAX_TRIGGERS,
                    "Relation has more than {MAX_TRIGGERS} triggers"
                );
                let definition: String = row
                    .get::<_, Option<String>>(1)?
                    .context("Trigger source exceeds 1 MiB")?;
                bytes += definition.len();
                anyhow::ensure!(bytes <= MAX_BYTES, "Trigger source exceeds 1 MiB");
                triggers.push(CatalogRow {
                    name: row.get(0)?,
                    kind: "Trigger".into(),
                    definition,
                    relation: None,
                });
            }
            Ok(triggers)
        },
        |rows| Some(rows.len() as u64)
    )
}
```

  with `use crate::catalog::CatalogRow;` at the top. In `mod.rs` add `F::Catalog(C::Triggers)` to the available list and:

```rust
    async fn load_catalog_section(
        &self,
        schema: &str,
        table: &str,
        section: crate::catalog::CatalogSection,
    ) -> Result<Option<Vec<crate::catalog::CatalogRow>>> {
        if section != crate::catalog::CatalogSection::Triggers {
            return Ok(None);
        }
        anyhow::ensure!(
            schema == "main",
            "SQLite triggers are available for the main schema"
        );
        let table = table.to_owned();
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || metadata::triggers(&conn.lock(), &table))
            .await
            .context("SQLite trigger metadata worker failed")?
            .map(Some)
    }
```

- [x] Run `cargo test -p db-wire`. Expected: PASS. The existing `Policies`/`Permissions` → `None` tests stay green.
- [x] Checkpoint: Ready to commit: the four files — "feat(db-wire): read sqlite triggers"

### Task 4: Load real data into the navigator's catalog folders
**Type:** Feature. **Test level:** unit; the loader's database side is Task 3's integration test.

**Files:**
- Create: `crates/app/src/workspace/navigator/catalog.rs`
- Modify: `crates/app/src/workspace/navigator.rs` (module list; top of `render_navigator`), `navigator/details.rs:514-596`, `navigator/table.rs:112-134`, `catalog_panel.rs:145-215`, `connection_state.rs:281-312`

**Interfaces:**
- Consumes: `CatalogState` (`catalog_panel.rs`), `metadata_capabilities()`.
- Produces: `NavCatalog` (field `nav_catalog` of `ConnectionSession`), `Workspace::load_expanded_catalog_folders(&mut self, &mut Context<Self>)`, `catalog_panel::fetch_catalog_section(driver, schema, table, section) -> CatalogState`.

- [x] Create `navigator/catalog.rs` with the tests first:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    // `super::*` brings in `gpui::test`, which would shadow the built-in attribute
    use core::prelude::v1::test;
    use db_wire::catalog::CatalogRow;
    use db_wire::metadata::MetadataCapabilities;

    const CAPABILITIES: MetadataCapabilities = MetadataCapabilities::new(
        &[
            MetadataFeature::Catalog(CatalogSection::Triggers),
            MetadataFeature::Catalog(CatalogSection::References),
        ],
        &[MetadataFeature::Catalog(CatalogSection::Rules)],
    );

    fn table(name: &str) -> TableSummary {
        TableSummary {
            schema: "main".into(),
            name: name.into(),
            table_type: "table".into(),
            estimated_rows: None,
        }
    }

    fn key(name: &str, section: CatalogSection) -> CatalogKey {
        ("main".into(), name.into(), section)
    }

    fn row(name: String) -> CatalogRow {
        CatalogRow {
            name,
            kind: "Trigger".into(),
            definition: String::new(),
            relation: None,
        }
    }

    #[test]
    fn only_open_supported_folders_without_data_are_loaded() {
        let tables = [table("orders"), table("customers")];
        let mut nav = NavigatorState::default();
        let mut catalog = NavCatalog::default();
        nav.nav_subfolder_expanded.insert("main.orders.triggers".into());
        nav.nav_subfolder_expanded.insert("main.orders.rules".into());
        nav.nav_subfolder_expanded.insert("main.orders.policies".into());
        nav.nav_subfolder_expanded.insert("main.customers.references".into());
        // Folders of a closed table are not on screen
        assert!(missing_sections(&nav, &tables, &catalog, CAPABILITIES).is_empty());
        nav.nav_table_expanded.insert("main.orders".into());
        assert_eq!(
            missing_sections(&nav, &tables, &catalog, CAPABILITIES),
            [key("orders", CatalogSection::Triggers)]
        );
        nav.nav_table_expanded.insert("main.customers".into());
        catalog
            .sections
            .insert(key("orders", CatalogSection::Triggers), CatalogState::Loading);
        assert_eq!(
            missing_sections(&nav, &tables, &catalog, CAPABILITIES),
            [key("customers", CatalogSection::References)]
        );
    }

    #[test]
    fn refreshed_metadata_drops_loaded_folders() {
        let mut catalog = NavCatalog::default();
        assert!(!catalog.is_current(0));
        catalog.advance(0);
        catalog
            .sections
            .insert(key("orders", CatalogSection::Triggers), CatalogState::Loading);
        catalog.advance(0);
        assert_eq!(catalog.sections.len(), 1);
        catalog.advance(1);
        assert!(catalog.is_current(1));
        assert!(catalog.sections.is_empty());
    }

    #[test]
    fn only_a_failed_folder_is_forgotten_for_a_retry() {
        let mut catalog = NavCatalog::default();
        let failed = key("orders", CatalogSection::Triggers);
        let ready = key("orders", CatalogSection::References);
        catalog.sections.insert(
            failed.clone(),
            CatalogState::Failed(MetadataState::Failed("locked".into())),
        );
        catalog
            .sections
            .insert(ready.clone(), CatalogState::Ready(Arc::new(Vec::new())));
        catalog.forget_failed(&failed);
        catalog.forget_failed(&ready);
        assert!(!catalog.sections.contains_key(&failed));
        assert!(catalog.sections.contains_key(&ready));
    }

    #[test]
    fn unsupported_folders_are_hidden_and_others_say_what_is_known() {
        use MetadataSupport::*;
        let lines = |state: Option<&CatalogState>, support| folder_lines(state, support, "(none)");
        assert_eq!(lines(None, Unsupported), None);
        assert_eq!(
            lines(None, NotImplemented),
            Some(vec![NotImplemented.explanation().unwrap().to_string()])
        );
        assert_eq!(lines(None, Available), Some(vec!["Loading…".into()]));
        assert_eq!(
            lines(Some(&CatalogState::Loading), Available),
            Some(vec!["Loading…".into()])
        );
        let ready = |count: usize| {
            CatalogState::Ready(Arc::new((0..count).map(|i| row(format!("t{i}"))).collect()))
        };
        assert_eq!(lines(Some(&ready(0)), Available), Some(vec!["(none)".into()]));
        assert_eq!(
            lines(Some(&ready(2)), Available),
            Some(vec!["t0".into(), "t1".into()])
        );
        let many = lines(Some(&ready(MAX_FOLDER_ROWS + 3)), Available).unwrap();
        assert_eq!(many.len(), MAX_FOLDER_ROWS + 1);
        assert_eq!(many.last().unwrap(), "… 3 more in Properties");
        assert_eq!(
            lines(
                Some(&CatalogState::Failed(MetadataState::Failed(
                    "database is locked\ndetail".into()
                ))),
                Available
            ),
            Some(vec!["Metadata load failed. database is locked".into()])
        );
    }
}
```

- [x] Add `mod catalog;` and `pub(super) use catalog::NavCatalog;` to `navigator.rs`, then run `cargo test -p fastdb-app navigator::catalog`. Expected: FAIL to compile, the items do not exist.
- [x] Implement above the tests:

```rust
//! Catalog folders under a table (Dependencies … Policies): the same data as Properties,
//! loaded when a folder is opened and kept until the connection's metadata is refreshed.
use super::super::catalog_panel::{CatalogState, fetch_catalog_section};
#[cfg(test)]
use super::super::metadata_state::MetadataState;
use super::*;
use crate::workspace::connection_state::NavigatorState;
use db_wire::catalog::CatalogSection;
use db_wire::metadata::{MetadataCapabilities, MetadataFeature, MetadataSupport};

/// Names listed in one folder; Properties shows the full list
const MAX_FOLDER_ROWS: usize = 200;

/// Schema, relation and section of one folder
pub(super) type CatalogKey = (String, String, CatalogSection);

pub(super) struct CatalogFolder {
    pub section: CatalogSection,
    /// Last part of the folder's expansion key
    pub id: &'static str,
    /// Shown when the section loaded without rows
    pub empty: &'static str,
}

pub(super) const FOLDERS: [CatalogFolder; 6] = [
    CatalogFolder {
        section: CatalogSection::Dependencies,
        id: "dependencies",
        empty: "(No dependencies)",
    },
    CatalogFolder {
        section: CatalogSection::References,
        id: "references",
        empty: "(No references)",
    },
    CatalogFolder {
        section: CatalogSection::Partitions,
        id: "partitions",
        empty: "(No partitions)",
    },
    CatalogFolder {
        section: CatalogSection::Triggers,
        id: "triggers",
        empty: "(No triggers)",
    },
    CatalogFolder {
        section: CatalogSection::Rules,
        id: "rules",
        empty: "(No rules)",
    },
    CatalogFolder {
        section: CatalogSection::Policies,
        id: "policies",
        empty: "(No policies)",
    },
];

/// Loaded folders of one connection, valid for one metadata generation
#[derive(Default)]
pub(in crate::workspace) struct NavCatalog {
    generation: Option<u64>,
    sections: HashMap<CatalogKey, CatalogState>,
}

impl NavCatalog {
    fn is_current(&self, generation: u64) -> bool {
        self.generation == Some(generation)
    }

    fn advance(&mut self, generation: u64) {
        if !self.is_current(generation) {
            self.generation = Some(generation);
            self.sections.clear();
        }
    }

    pub(super) fn state(&self, key: &CatalogKey) -> Option<&CatalogState> {
        self.sections.get(key)
    }

    /// Lets the next opening of a folder load it again
    pub(super) fn forget_failed(&mut self, key: &CatalogKey) {
        if matches!(self.sections.get(key), Some(CatalogState::Failed(_))) {
            self.sections.remove(key);
        }
    }
}

/// Folders on screen that have no data yet
fn missing_sections(
    nav: &NavigatorState,
    tables: &[TableSummary],
    catalog: &NavCatalog,
    capabilities: MetadataCapabilities,
) -> Vec<CatalogKey> {
    if nav.nav_table_expanded.is_empty() {
        return Vec::new();
    }
    let mut missing = Vec::new();
    for table in tables {
        let table_key = format!("{}.{}", table.schema, table.name);
        if !nav.nav_table_expanded.contains(&table_key) {
            continue;
        }
        for folder in &FOLDERS {
            let key = (table.schema.clone(), table.name.clone(), folder.section);
            if capabilities.support(MetadataFeature::Catalog(folder.section))
                == MetadataSupport::Available
                && nav
                    .nav_subfolder_expanded
                    .contains(&format!("{table_key}.{}", folder.id))
                && !catalog.sections.contains_key(&key)
            {
                missing.push(key);
            }
        }
    }
    missing
}

/// Lines under an open folder, or `None` when the provider has no such objects
pub(super) fn folder_lines(
    state: Option<&CatalogState>,
    support: MetadataSupport,
    empty: &str,
) -> Option<Vec<String>> {
    let explain = |support: MetadataSupport| {
        vec![support.explanation().unwrap_or("Metadata unavailable").to_string()]
    };
    match support {
        MetadataSupport::Unsupported => return None,
        MetadataSupport::NotImplemented => return Some(explain(support)),
        MetadataSupport::Available => {}
    }
    Some(match state {
        None | Some(CatalogState::Loading) => vec!["Loading…".into()],
        Some(CatalogState::Unavailable(support)) => explain(*support),
        Some(CatalogState::Failed(error)) => {
            let message = error.message().unwrap_or_default();
            vec![message.lines().next().unwrap_or("Metadata unavailable").to_string()]
        }
        Some(CatalogState::Ready(rows)) if rows.is_empty() => vec![empty.to_string()],
        Some(CatalogState::Ready(rows)) => {
            let mut lines: Vec<_> = rows
                .iter()
                .take(MAX_FOLDER_ROWS)
                .map(|row| row.name.clone())
                .collect();
            if rows.len() > MAX_FOLDER_ROWS {
                lines.push(format!("… {} more in Properties", rows.len() - MAX_FOLDER_ROWS));
            }
            lines
        }
    })
}

impl Workspace {
    /// Whether open folders must be loaded again because the metadata was refreshed
    pub(super) fn navigator_catalog_is_stale(&self) -> bool {
        let session = self.connections.active();
        session.driver.is_some() && !session.nav_catalog.is_current(session.metadata_generation)
    }

    /// Loads the open catalog folders that have no data yet, one after the other
    pub(super) fn load_expanded_catalog_folders(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.connections.active_connection_id.clone() else {
            return;
        };
        let Some(driver) = self.connections.active().driver.clone() else {
            return;
        };
        let generation = self.connections.active().metadata_generation;
        self.connections
            .session_mut(&owner)
            .nav_catalog
            .advance(generation);
        let session = self.connections.active();
        let missing = missing_sections(
            self.connections.navigator(),
            &session.tables,
            &session.nav_catalog,
            driver.metadata_capabilities(),
        );
        if missing.is_empty() {
            return;
        }
        let catalog = &mut self.connections.session_mut(&owner).nav_catalog;
        for key in &missing {
            catalog.sections.insert(key.clone(), CatalogState::Loading);
        }
        cx.spawn(async move |this, cx| {
            for key in missing {
                let state =
                    fetch_catalog_section(driver.clone(), key.0.clone(), key.1.clone(), key.2)
                        .await;
                let current = this.update(cx, |this, cx| {
                    let session = this.connections.session_mut(&owner);
                    if !session.nav_catalog.is_current(generation)
                        || session.metadata_generation != generation
                        || !session
                            .driver
                            .as_ref()
                            .is_some_and(|current| Arc::ptr_eq(current, &driver))
                    {
                        return false;
                    }
                    session.nav_catalog.sections.insert(key, state);
                    cx.notify();
                    true
                });
                if !matches!(current, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }
}
```

  In `catalog_panel.rs` add the shared request and use it in `load_catalog_section` in place of the inline `run_on_shared_runtime` call and the `match result`:

```rust
/// Reads one section; every outcome, a timeout included, becomes a state to show
pub(super) async fn fetch_catalog_section(
    driver: Arc<dyn DatabaseDriver>,
    schema: String,
    table: String,
    section: CatalogSection,
) -> CatalogState {
    let result = db_wire::run_on_shared_runtime(async move {
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            driver.load_catalog_section(&schema, &table, section),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Catalog load timed out"))?
    })
    .await;
    match result {
        Ok(Some(rows)) => CatalogState::Ready(Arc::new(rows)),
        Ok(None) => CatalogState::Unavailable(MetadataSupport::NotImplemented),
        Err(error) => CatalogState::Failed(MetadataState::from_error(&error)),
    }
}
```

  In `connection_state.rs` add `pub nav_catalog: super::navigator::NavCatalog,` to `ConnectionSession` and `nav_catalog: Default::default(),` to its `Default`.

  At the top of `render_navigator`, before `let theme`:

```rust
        // Folders stay open across a refresh or reconnect; load them once per generation
        if self.navigator_catalog_is_stale() {
            self.load_expanded_catalog_folders(cx);
        }
```

  In `table.rs`, change the chevron closure to `move |this, cx|` and call `this.load_expanded_catalog_folders(cx);` after the expansion `insert` calls (a folder left open inside a closed table loads now).

  In `details.rs`, replace `other_folders` and its loop header with:

```rust
        // Remaining categories: Dependencies, References, Partitions, Triggers, Rules, Policies
        let session = self.connections.active();
        let capabilities = session
            .driver
            .as_ref()
            .map(|driver| driver.metadata_capabilities())
            .unwrap_or_default();

        for folder in &super::catalog::FOLDERS {
            let section = folder.section;
            let catalog_key = (table_schema.clone(), table_name.clone(), section);
            let Some(lines) = super::catalog::folder_lines(
                session.nav_catalog.state(&catalog_key),
                capabilities.support(MetadataFeature::Catalog(section)),
                folder.empty,
            ) else {
                continue;
            };
            let f_id = folder.id;
            let is_partition = section == CatalogSection::Partitions;
```

  Keep the existing row markup, with `f_label` replaced by `section.label()`. The chevron closure becomes:

```rust
                                move |this, cx| {
                                    let owner = this.connections.active_connection_id.clone();
                                    if let Some(owner) = owner {
                                        this.connections
                                            .session_mut(&owner)
                                            .nav_catalog
                                            .forget_failed(&catalog_key);
                                    }
                                    toggle_key(
                                        &mut this
                                            .connections
                                            .navigator_mut()
                                            .nav_subfolder_expanded,
                                        &cat_key_toggle,
                                    );
                                    this.load_expanded_catalog_folders(cx);
                                },
```

  and the expanded body draws one muted row per line, with the row markup that is there now, `.whitespace_nowrap()` added and `.child(line)` in place of `.child(f_empty)`. Import `CatalogSection` and `MetadataFeature` in `details.rs`.
- [x] Run `cargo test -p fastdb-app navigator` and `cargo test -p fastdb-app catalog_panel`. Expected: PASS.
- [x] Checkpoint: Ready to commit: the six files — "feat(app): show real catalog data in the navigator folders"

### Task 5: Flatten the SQLite navigator tree
**Type:** Feature. **Test level:** unit; layout is checked end-to-end in the last task.

**Files:**
- Modify: `crates/db-wire/src/traits.rs:60` (new method on `DbDriverKind`), `crates/app/src/workspace/navigator.rs`, `navigator/connection.rs:150-328`, `navigator/schema.rs`, `navigator/table.rs:40`, `navigator/details.rs` (every `.pl(px(86.0))` and `.pl(px(98.0))`)

**Interfaces:** Consumes: Task 4's `details.rs`. Produces: `DbDriverKind::has_schema_levels(self) -> bool`, `RelationGroup::shown(flat: bool) -> &'static [RelationGroup]`, `tree_indent(depth_px: f32, flat: bool) -> Pixels`, `visible_relations(state, schemas, flat, filtering, matches)`.

- [x] Write the failing tests in `schema.rs` (existing calls of `visible_relations` gain `false` as the third argument):

```rust
    #[test]
    fn a_flat_tree_ignores_schema_expansion_and_shows_tables_and_views() {
        use crate::workspace::connection_state::NavigatorState;
        use db_wire::{DbDriverKind, TableSummary};
        assert!(!DbDriverKind::Sqlite.has_schema_levels());
        for kind in [
            DbDriverKind::Postgres,
            DbDriverKind::MySql,
            DbDriverKind::MariaDb,
            DbDriverKind::SqlServer,
            DbDriverKind::Oracle,
            DbDriverKind::Db2,
        ] {
            assert!(kind.has_schema_levels(), "{kind:?}");
        }
        assert_eq!(
            RelationGroup::shown(true),
            [RelationGroup::Tables, RelationGroup::Views]
        );
        assert_eq!(RelationGroup::shown(false), RelationGroup::ALL);
        let table = |name: &str, kind: &str| TableSummary {
            schema: "main".into(),
            name: name.into(),
            table_type: kind.into(),
            estimated_rows: None,
        };
        let schemas = [(
            "main".to_string(),
            vec![table("v", "view"), table("a", "table")],
        )]
        .into();
        let mut state = NavigatorState::default();
        state
            .nav_tables_expanded
            .insert(RelationGroup::Tables.expansion_key("main"));
        // "main" is not in nav_schema_expanded: a flat tree has no schema row to expand
        assert!(super::visible_relations(&state, &schemas, false, false, |_, _| true).is_empty());
        assert_eq!(
            super::visible_relations(&state, &schemas, true, false, |_, _| true),
            [("main".to_string(), "a".to_string())]
        );
        state
            .nav_tables_expanded
            .insert(RelationGroup::Views.expansion_key("main"));
        assert_eq!(
            super::visible_relations(&state, &schemas, true, false, |_, _| true),
            [
                ("main".to_string(), "a".to_string()),
                ("main".to_string(), "v".to_string())
            ]
        );
    }

    #[test]
    fn a_flat_tree_starts_right_under_the_connection() {
        use crate::workspace::navigator::tree_indent;
        use gpui::px;
        assert_eq!(tree_indent(62.0, false), px(62.0));
        // The Tables folder takes the place of the Databases folder
        assert_eq!(tree_indent(62.0, true), px(14.0));
        assert_eq!(tree_indent(74.0, true), px(26.0));
    }
```

- [x] Run `cargo test -p fastdb-app navigator::schema`. Expected: FAIL to compile, the items do not exist.
- [x] Implement. In `traits.rs`, next to `supports_ssh`:

```rust
    /// Whether objects are browsed through databases and schemas. A SQLite connection is one
    /// file with one schema, so its tables sit directly under the connection.
    pub fn has_schema_levels(self) -> bool {
        self != Self::Sqlite
    }
```

  In `navigator.rs`:

```rust
/// Width of the Databases, database, Schemas and schema levels a flat tree leaves out
const FLAT_TREE_SHIFT: f32 = 48.0;

/// Left padding of a row, from its padding in the full tree
fn tree_indent(depth_px: f32, flat: bool) -> Pixels {
    px(if flat { depth_px - FLAT_TREE_SHIFT } else { depth_px })
}

impl Workspace {
    /// Whether the active connection's tree has no database and schema levels
    fn navigator_is_flat(&self) -> bool {
        !self.connections.active().kind.has_schema_levels()
    }
}
```

  In `schema.rs`:
  - `RelationGroup::shown`:

```rust
    /// Folders of a schema; SQLite has neither materialized views nor other relation kinds
    pub(super) fn shown(flat: bool) -> &'static [Self] {
        if flat {
            &[Self::Tables, Self::Views]
        } else {
            &Self::ALL
        }
    }
```

    `ALL` becomes `const ALL: [Self; 4]` borrowed through a `'static` promotion as written; keep it private.
  - Split `append_schema_node`: it draws the schema row, and when expanded returns `self.append_relation_folders(nav_tree, schema_name, s_tables, cx)`. The new `pub(super) fn append_relation_folders(&self, mut nav_tree: Stateful<Div>, schema_name: &str, s_tables: &[TableSummary], cx: &mut Context<Self>) -> Stateful<Div>` holds the existing `for group in RelationGroup::ALL { … }` body, iterating `RelationGroup::shown(flat).iter().copied()` with `let flat = self.navigator_is_flat();`, and uses `tree_indent(62.0, flat)` and `tree_indent(78.0, flat)`. As `schema_name` is now a `&str`, `schema_for_menu` becomes `schema_name.to_string()`.
  - `visible_relations(state, schemas, flat: bool, filtering, matches)`: the schema gate becomes `if !flat && !filtering && !state.nav_schema_expanded.contains(schema)`, and the group loop uses `RelationGroup::shown(flat).iter().copied()`. `visible_navigator_relations` passes `self.navigator_is_flat()`.

  In `connection.rs`, as the first statement inside `if is_conn_exp {`:

```rust
            if self.navigator_is_flat() {
                // SQLite always has the schema "main", also when it holds no relation yet
                const SQLITE_SCHEMA: &str = "main";
                let schemas = self.connections.active().schema_tree.clone();
                let tables = schemas.get(SQLITE_SCHEMA).map(Vec::as_slice).unwrap_or(&[]);
                return self.append_relation_folders(nav_tree, SQLITE_SCHEMA, tables, cx);
            }
```

  In `table.rs` and `details.rs`, replace `px(74.0)`, `px(86.0)` and `px(98.0)` inside `.pl(...)` with `tree_indent(74.0, flat)`, `tree_indent(86.0, flat)` and `tree_indent(98.0, flat)`, with `let flat = self.navigator_is_flat();` at the top of each function.
- [x] Run `cargo test -p fastdb-app navigator`, `cargo test -p db-wire --lib`, and `grep -rn '\.pl(px(' crates/app/src/workspace/navigator`. Expected: tests PASS; the grep lists five lines: `connection.rs` with 14, 26, 38 and 50 px, and the schema row in `schema.rs` with 50 px.
- [x] Checkpoint: Ready to commit: the six files — "feat(app): show sqlite tables directly under the connection"

### Task 6: Move the export buttons into one menu
**Type:** Feature. **Test level:** unit; clicks are checked end-to-end in the last task.

**Files:**
- Create: `crates/app/src/workspace/export_menu.rs`
- Modify: `table_view.rs:556`, `export.rs:17-24,256,440-535`, `mod.rs:33,376,631`, `workspace_state.rs:28`, `keyboard.rs:18-27,240-246` and its test, `menu_command.rs:132`

**Interfaces:** Consumes: `can_export`, `export_result`, `export_all_result`, `open_result_transfer`, `open_import_modal`. Produces: `ExportMenu`, `WorkspaceMenus::export_menu: Option<ExportMenu>`, `popup_menu_key<T>(&mut Option<T>, &Keystroke) -> bool`.

- [x] Create `export_menu.rs` with the tests first:

```rust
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
        assert!(labels(&script).iter().all(|(label, _)| *label != "Import CSV…"));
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
```

- [x] Add `mod export_menu;` to `mod.rs` and run `cargo test -p fastdb-app export_menu`. Expected: FAIL to compile, the items do not exist.
- [x] Implement above the tests:

```rust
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

    fn run_export_command(
        &mut self,
        tab_id: u64,
        command: ExportCommand,
        cx: &mut Context<Self>,
    ) {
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
```

  Wiring:
  - `export.rs`: derive `Debug, PartialEq, Eq` on `ExportFormat` as well; make `can_export` and `export_all_result` `pub(super)`; delete `render_export_toolbar`.
  - `table_view.rs:556`: `.child(self.render_export_toolbar(tab_idx, cx))` → `.child(self.render_export_button(tab_idx, cx))`.
  - `workspace_state.rs`: `pub export_menu: Option<super::export_menu::ExportMenu>,`; `mod.rs`: `export_menu: None,` and, after the script menu block, the same `if let Some(menu) = self.menus.export_menu.clone()` block calling `render_export_menu(menu, window, cx)`.
  - `menu_command.rs`: `|| self.menus.export_menu.is_some()` after the script menu line.
  - `keyboard.rs`: rename `script_menu_key` and make it generic, then handle both menus:

```rust
/// An open popup menu takes every key; only Escape does something, closing it
fn popup_menu_key<T>(menu: &mut Option<T>, key: &Keystroke) -> bool {
    if menu.is_none() {
        return false;
    }
    if key.key == "escape" {
        *menu = None;
    }
    true
}
```

```rust
        // Before the text handlers: Escape closes the popup and keeps the editor's selection
        if popup_menu_key(&mut self.menus.script_menu, &event.keystroke)
            || popup_menu_key(&mut self.menus.export_menu, &event.keystroke)
        {
            cx.notify();
            return;
        }
```

  Update the existing keyboard test to the new name; its assertions stay. Drop the now unused `ScriptMenu` import (`keyboard.rs:4`).
- [x] Run `cargo test -p fastdb-app export`, `cargo test -p fastdb-app keyboard`, `cargo clippy -p fastdb-app --all-targets -- -D warnings`. Expected: PASS and clean.
- [x] Checkpoint: Ready to commit: the changed files — "feat(app): gather the export buttons into one footer menu"

### Task 7: Give the SQL editor an error underline and the active statement's range
**Type:** Feature. **Test level:** unit; drawing is checked end-to-end in the last task.

**Files:**
- Modify: `crates/ui-editor/src/editor_view.rs:26-66,135-158,371-460,655-735`
- Test: same file

**Interfaces:** Consumes: none. Produces: `SqlEditorView::error_range: Option<Range<usize>>` (byte range, drawn as given), `SqlEditorView::active_statement_range(&mut self) -> Option<Range<usize>>`, `SqlEditorView::go_to(&mut self, offset: usize)`.

- [x] Write the failing tests:

```rust
    #[test]
    fn active_statement_range_covers_the_statement_the_selection_or_the_script() {
        let text = "SELECT 1;\n\n  SELECT 2;\n";
        let mut ed = editor(text);
        ed.buffer.set_cursor_line_col(2, 4);
        let range = ed.active_statement_range().unwrap();
        assert_eq!(&text[range], "SELECT 2;");
        ed.buffer.set_cursor_offset(2);
        ed.buffer
            .move_selection(true, |buffer| buffer.set_cursor_offset(8));
        assert_eq!(ed.active_statement_range(), Some(2..8));
        assert_eq!(editor(" ; ").active_statement_range(), None);
        assert_eq!(editor("").active_statement_range(), None);
    }

    #[test]
    fn ranges_are_cut_to_the_line_they_are_drawn_on() {
        // "ab\ncdé\nf": lines start at 0, 3 and 8
        assert_eq!(super::range_in_line(&(1..5), 0, 2), Some(1..2));
        assert_eq!(super::range_in_line(&(1..5), 3, 4), Some(0..2));
        assert_eq!(super::range_in_line(&(1..5), 8, 1), None);
        assert_eq!(super::range_in_line(&(3..7), 0, 2), None);
    }

    #[test]
    fn go_to_places_the_caret_clears_the_selection_and_scrolls_to_it() {
        let mut ed = editor("SELECT 1;\nSELECT 2;");
        ed.select_all();
        assert!(!ed.caret_moved);
        ed.go_to(10);
        assert_eq!(ed.buffer.cursor_offset(), 10);
        assert_eq!(ed.buffer.selection(), None);
        assert!(ed.caret_moved);
    }
```

- [x] Run `cargo test -p ui-editor`. Expected: FAIL to compile, the items do not exist.
- [x] Implement. Add the field `/// Bytes underlined as the failed statement; the owner clears it when the text changes` `pub error_range: Option<std::ops::Range<usize>>,` (initially `None`). Replace `active_statement` with:

```rust
    /// Bytes of what Execute runs: the selection, else the statement at the caret, else the
    /// whole text. `None` when there is no SQL.
    pub fn active_statement_range(&mut self) -> Option<std::ops::Range<usize>> {
        if let Some(selected) = self.buffer.selection() {
            return Some(selected);
        }
        let text = self.buffer.text();
        let offset = self.buffer.cursor_offset();
        if let Some(ref mut parser) = self.parser
            && let Some((start, end, _)) = parser.statement_at_offset(&text, offset)
            && let Some(range) = sql_range(&text, start..end)
        {
            return Some(range);
        }
        sql_range(&text, 0..text.len())
    }

    /// Returns the SQL statement at the current cursor offset
    pub fn active_statement(&mut self) -> String {
        self.active_statement_range()
            .map(|range| self.buffer.text()[range].to_string())
            .unwrap_or_default()
    }

    /// Puts the caret at `offset` and scrolls it into view on the next render
    pub fn go_to(&mut self, offset: usize) {
        self.line_drag_anchor = None;
        self.buffer
            .move_selection(false, |buffer| buffer.set_cursor_offset(offset));
        self.caret_moved = true;
        self.hide_completions();
    }
```

  and as free functions:

```rust
/// `range` without surrounding whitespace, or `None` when it holds nothing but semicolons
fn sql_range(text: &str, range: std::ops::Range<usize>) -> Option<std::ops::Range<usize>> {
    let part = &text[range.clone()];
    if part.trim().trim_matches(';').trim().is_empty() {
        return None;
    }
    let start = range.start + (part.len() - part.trim_start().len());
    Some(start..start + part.trim().len())
}

/// The part of a buffer range on a line of `len` bytes starting at `line_start`
fn range_in_line(
    range: &std::ops::Range<usize>,
    line_start: usize,
    len: usize,
) -> Option<std::ops::Range<usize>> {
    let start = range.start.saturating_sub(line_start);
    let end = range.end.saturating_sub(line_start).min(len);
    (start < end).then_some(start..end)
}
```

  In `render_editor`, pass a new argument after `selection`:

```rust
                self.error_range.as_ref().and_then(|range| {
                    range_in_line(range, self.buffer.line_start_offset(l), content.len())
                }),
```

  In `render_line` take `error: Option<std::ops::Range<usize>>` and add to the character `div`, with `use gpui::prelude::FluentBuilder;`:

```rust
                    .when(error.as_ref().is_some_and(|r| r.contains(&byte)), |cell| {
                        cell.underline()
                            .text_decoration_2()
                            .text_decoration_color(theme.text_error)
                    })
```

- [x] Run `cargo test -p ui-editor` and `cargo clippy -p ui-editor --all-targets -- -D warnings`. Expected: PASS and clean; the existing `active_statement_*` and `execute_*` tests stay green.
- [x] Checkpoint: Ready to commit: the file — "feat(ui-editor): underline a failed statement"

### Task 8: Show a SQL error once and lead to the failed statement
**Type:** Feature. **Test level:** unit; clicks and layout are checked end-to-end in the last task.

**Files:**
- Create: `crates/app/src/workspace/run_source.rs`
- Modify: `mod.rs` (module list), `tab_state.rs:13-117,332-390`, `query.rs:95-215`, `query_plan.rs:201`, `pinned_script.rs:115-175,218-243,270-360`, `script_view.rs:122-160,378-380,555-574`, `table_view.rs:484-487`

**Interfaces:**
- Consumes: `active_statement_range`, `error_range`, `go_to` (Task 7).
- Produces: `RunSource::new(revision: u64, range: Range<usize>)`, `RunSource::start_statement(&mut self, text: &str, sql: &str, is_plan: bool)`, `RunSource::current(&self) -> Option<Range<usize>>`; `TabState::finish_failed_run(&mut self, message: String, blame: bool)`, `TabState::failed_range(&self) -> Option<Range<usize>>`.

- [x] Create `run_source.rs` with the tests first:

```rust
#[cfg(test)]
mod tests {
    use super::RunSource;

    fn found(source: &mut RunSource, text: &str, sql: &str) -> Option<String> {
        source.start_statement(text, sql, false);
        source.current().map(|range| text[range].to_string())
    }

    #[test]
    fn repeated_statements_are_found_in_order() {
        let text = "SELECT 1;\nSELECT 1;\nSELECT x";
        let mut source = RunSource::new(0, 0..text.len());
        source.start_statement(text, "SELECT 1", false);
        assert_eq!(source.current(), Some(0..8));
        source.start_statement(text, "SELECT 1", false);
        assert_eq!(source.current(), Some(10..18));
        assert_eq!(found(&mut source, text, "SELECT x").as_deref(), Some("SELECT x"));
    }

    #[test]
    fn a_run_only_looks_inside_the_text_it_was_started_from() {
        let text = "SELECT x;\nSELECT x;";
        let mut source = RunSource::new(0, 10..19);
        source.start_statement(text, "SELECT x", false);
        assert_eq!(source.current(), Some(10..18));
    }

    #[test]
    fn a_statement_that_is_not_in_the_text_marks_nothing_and_loses_no_place() {
        let text = "INSERT INTO t VALUES (1);\nCREATE TRIGGER a AFTER INSERT ON t BEGIN SELECT 1; END";
        let mut source = RunSource::new(0, 0..text.len());
        // Manual mode opens the transaction with a BEGIN that the user did not write
        assert_eq!(found(&mut source, text, "BEGIN"), None);
        assert_eq!(
            found(&mut source, text, "INSERT INTO t VALUES (1)").as_deref(),
            Some("INSERT INTO t VALUES (1)")
        );
        assert_eq!(found(&mut source, text, "SELECT missing"), None);
        assert_eq!(found(&mut source, text, ""), None);
    }

    #[test]
    fn a_begin_the_user_wrote_is_found() {
        let text = " BEGIN;\nSELECT x";
        let mut source = RunSource::new(0, 0..text.len());
        assert_eq!(found(&mut source, text, "BEGIN").as_deref(), Some("BEGIN"));
        assert_eq!(found(&mut source, text, "SELECT x").as_deref(), Some("SELECT x"));
    }

    #[test]
    fn a_plan_marks_the_statement_it_explains() {
        let text = "SELECT 1;\nSELECT x;";
        let mut source = RunSource::new(0, 10..19);
        source.start_statement(text, "EXPLAIN QUERY PLAN SELECT x;", true);
        assert_eq!(source.current(), Some(10..19));
    }
}
```

  In `tab_state.rs`, in the test module whose `tab()` builds a script tab (line ~1340):

```rust
    #[test]
    fn a_failed_statement_is_marked_until_the_text_changes_or_sql_runs_again() {
        use crate::workspace::run_source::RunSource;
        let mut tab = tab();
        tab.editor.buffer.replace_range(0, tab.editor.buffer.len(), "SELECT 1;\nSELECT x;");
        let revision = tab.editor.buffer.revision();
        let start = |tab: &mut TabState| {
            tab.run_source = Some(RunSource::new(tab.editor.buffer.revision(), 0..19));
            for sql in ["SELECT 1", "SELECT x"] {
                tab.begin_session_statement(sql.into(), sql, false);
            }
        };
        start(&mut tab);
        assert_eq!(tab.failed_range(), None);
        tab.script_status = Some("Running script on a dedicated session…".into());
        tab.finish_failed_run("SQL stopped: no such column: x".into(), true);
        assert_eq!(tab.failed_range(), Some(10..18));
        assert_eq!(
            tab.current_result.last_error.as_deref(),
            Some("SQL stopped: no such column: x")
        );
        // The banner is the only full copy of the message
        assert_eq!(tab.script_status, None);
        // Another message on the same result is not about the statement
        tab.current_result.last_error = Some("Save or Cancel result edits".into());
        assert_eq!(tab.failed_range(), None);

        start(&mut tab);
        assert_eq!(tab.failed_range(), None);
        tab.finish_failed_run("again".into(), true);
        assert!(tab.failed_range().is_some());
        tab.editor.insert_text(" ");
        assert_ne!(tab.editor.buffer.revision(), revision);
        assert_eq!(tab.failed_range(), None);
    }

    #[test]
    fn a_cancelled_run_or_a_text_changed_while_running_marks_nothing() {
        use crate::workspace::run_source::RunSource;
        let mut tab = tab();
        tab.editor.buffer.replace_range(0, tab.editor.buffer.len(), "SELECT x");
        let revision = tab.editor.buffer.revision();
        tab.run_source = Some(RunSource::new(revision, 0..8));
        tab.begin_session_statement("SELECT x".into(), "SELECT x", false);
        tab.finish_failed_run("Script cancelled".into(), false);
        assert_eq!(tab.failed_range(), None);
        assert_eq!(tab.current_result.last_error.as_deref(), Some("Script cancelled"));

        tab.run_source = Some(RunSource::new(revision, 0..8));
        tab.editor.insert_text("-- ");
        tab.begin_session_statement("SELECT x".into(), "SELECT x", false);
        tab.finish_failed_run("failed".into(), true);
        assert_eq!(tab.failed_range(), None);
    }

    #[test]
    fn execute_and_explain_track_the_statement_they_are_about_to_run() {
        let mut tab = tab();
        let text = "SELECT 1;\nSELECT x;";
        tab.editor.buffer.replace_range(0, tab.editor.buffer.len(), text);
        let ran = |tab: &mut TabState, sql: &str, is_plan: bool| {
            tab.track_active_statement();
            tab.begin_session_statement(sql.into(), sql, is_plan);
            tab.finish_failed_run("failed".into(), true);
            tab.failed_range()
        };
        tab.editor.go_to(12);
        assert_eq!(ran(&mut tab, "SELECT x", false), Some(10..18));
        assert_eq!(
            ran(&mut tab, "EXPLAIN QUERY PLAN SELECT x", true),
            Some(10..19)
        );
        tab.editor.go_to(0);
        tab.editor
            .buffer
            .move_selection(true, |buffer| buffer.set_cursor_offset(8));
        assert_eq!(ran(&mut tab, "SELECT 1", false), Some(0..8));
        tab.editor.buffer.replace_range(0, text.len(), "");
        tab.track_active_statement();
        assert!(tab.run_source.is_none());
    }

    #[test]
    fn a_parameterised_statement_is_found_by_its_template() {
        use crate::workspace::run_source::RunSource;
        let mut tab = tab();
        let template = "SELECT * FROM t WHERE id = :id";
        tab.editor.buffer.replace_range(0, tab.editor.buffer.len(), template);
        tab.run_source = Some(RunSource::new(
            tab.editor.buffer.revision(),
            0..template.len(),
        ));
        tab.begin_session_statement("SELECT * FROM t WHERE id = 'secret'".into(), template, false);
        tab.finish_failed_run("failed".into(), true);
        assert_eq!(tab.failed_range(), Some(0..template.len()));
    }
```

  In the `pinned_script.rs` tests:

```rust
    #[test]
    fn errors_and_timeouts_blame_the_statement_but_a_cancel_does_not() {
        let outcome = |error: Option<&str>, cancelled, cleanup: Option<&str>| ScriptOutcome {
            error: error.map(Into::into),
            cancelled,
            cleanup_error: cleanup.map(Into::into),
        };
        assert!(super::blames_statement(&outcome(Some("no such column"), false, None)));
        assert!(super::blames_statement(&outcome(Some("timed out"), true, None)));
        assert!(!super::blames_statement(&outcome(None, true, None)));
        assert!(!super::blames_statement(&outcome(None, false, Some("rollback failed"))));
    }
```

- [x] Add `mod run_source;` to `mod.rs` and run `cargo test -p fastdb-app run_source`. Expected: FAIL to compile, the items do not exist.
- [x] Implement `run_source.rs` above its tests:

```rust
//! Where the statements of a run stand in its SQL tab, so a failed one can be marked there.
use super::transaction_mode::IMPLICIT_BEGIN_SQL;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(super) struct RunSource {
    /// Buffer revision the ranges belong to
    pub revision: u64,
    /// What the run was started from: a selection, a statement or the whole script
    range: Range<usize>,
    /// Where the search for the next statement starts
    next: usize,
    current: Option<Range<usize>>,
}

impl RunSource {
    pub fn new(revision: u64, range: Range<usize>) -> Self {
        Self {
            revision,
            next: range.start,
            range,
            current: None,
        }
    }

    /// Finds the statement that starts now. `sql` is its text as written in the tab; a plan
    /// request runs one statement wrapped in EXPLAIN, so it stands for the whole range.
    pub fn start_statement(&mut self, text: &str, sql: &str, is_plan: bool) {
        self.current = if is_plan {
            Some(self.range.clone())
        } else {
            self.find(text, sql)
        };
        if let Some(current) = &self.current {
            self.next = current.end;
        }
    }

    fn find(&self, text: &str, sql: &str) -> Option<Range<usize>> {
        let sql = sql.trim();
        let rest = text.get(self.next..self.range.end)?;
        if sql.is_empty() {
            return None;
        }
        // A BEGIN added for manual mode must not match one inside a later statement
        if sql == IMPLICIT_BEGIN_SQL
            && !rest
                .trim_start_matches(|c: char| c == ';' || c.is_whitespace())
                .starts_with(sql)
        {
            return None;
        }
        let start = self.next + rest.find(sql)?;
        Some(start..start + sql.len())
    }

    pub fn current(&self) -> Option<Range<usize>> {
        self.current.clone()
    }
}
```

  In `tab_state.rs`:
  - `TabState` gains `/// Set when SQL is started from the editor; taken when the run ends` `pub(super) run_source: Option<super::run_source::RunSource>,` (`None` in `blank`).
  - `ResultState` gains `pub(crate) failed_statement: Option<FailedStatement>,` (`None` in `empty`):

```rust
/// The statement whose failure a result shows
pub(crate) struct FailedStatement {
    revision: u64,
    range: std::ops::Range<usize>,
    message: String,
}
```

  - `begin_session_statement`: after `self.execution_log.start(logged_sql);`

```rust
        if let Some(source) = &mut self.run_source
            && source.revision == self.editor.buffer.revision()
        {
            source.start_statement(&self.editor.buffer.text(), logged_sql, plan_requested);
        }
```

  - new methods:

```rust
    /// Ends a run that failed or was cancelled. `blame` marks the statement that was running.
    pub(super) fn finish_failed_run(&mut self, message: String, blame: bool) {
        let source = self.run_source.take();
        self.apply_stream_event(StreamEvent::Error(message.clone()));
        // The error banner shows the message; a status copy would repeat it twice
        self.script_status = None;
        self.current_result.failed_statement = source
            .filter(|_| blame)
            .and_then(|source| Some((source.revision, source.current()?)))
            .map(|(revision, range)| FailedStatement {
                revision,
                range,
                message,
            });
    }

    /// Where the shown error's statement stands, while the text is still the one that ran
    pub(super) fn failed_range(&self) -> Option<std::ops::Range<usize>> {
        let failed = self.current_result.failed_statement.as_ref()?;
        (failed.revision == self.editor.buffer.revision()
            && self.current_result.last_error.as_deref() == Some(failed.message.as_str()))
        .then(|| failed.range.clone())
    }
```

  `query.rs`: in `run_saved_query`, as the first statements of the first `if self.tabs[index].is_script()` block (before `active_statement`):

```rust
            self.tabs[index].track_active_statement();
```

  in `run_saved_script`, after the driver check:

```rust
        let buffer = &self.tabs[index].editor.buffer;
        let source = super::run_source::RunSource::new(buffer.revision(), 0..buffer.len());
        self.tabs[index].run_source = Some(source);
```

  `query_plan.rs:201`: `tab.track_active_statement();` before `let statement = …`. `TabState`:

```rust
    /// Remembers which part of the script Execute or Explain is about to run
    pub(super) fn track_active_statement(&mut self) {
        let revision = self.editor.buffer.revision();
        self.run_source = self
            .editor
            .active_statement_range()
            .map(|range| super::run_source::RunSource::new(revision, range));
    }
```

  `pinned_script.rs`:
  - `transaction_command`: `self.tabs[index].run_source = None;` before `start_pinned_script` (its SQL is not in the editor).
  - `start_pinned_session_settings` and `start_pinned_schema_change`: the same line before `start_pinned_execution`.
  - `Finished`: replace the block from `if outcome.cancelled || outcome.error.is_some() …` to `tab.script_status = Some(message);` with:

```rust
                if outcome.cancelled || outcome.error.is_some() || outcome.cleanup_error.is_some() {
                    if !tab.execution_log.is_active() {
                        tab.execution_log
                            .start("Execution stopped / session feedback");
                    }
                    tab.finish_failed_run(message, blames_statement(&outcome));
                } else {
                    tab.run_source = None;
                    tab.script_status = Some(message);
                }
```

  and next to `outcome_message`:

```rust
/// Whether the statement that was running is at fault. A timeout sets both `error` and
/// `cancelled`; a cancel by the user sets no error.
fn blames_statement(outcome: &ScriptOutcome) -> bool {
    outcome.error.is_some()
}
```

  `script_view.rs`:
  - before `tab.editor.render_editor(...)` is built: `tab.editor.error_range = tab.failed_range();`
  - `render_error_banner(&message)` → `render_error_banner(tab_idx, &message, cx)`, and in `table_view.rs` `render_error_banner(active_tab_idx, &message, cx)`.
  - the banner:

```rust
    /// Red strip with the message of the last failed run. In a SQL tab it leads to the failed
    /// statement and to the execution log.
    pub(super) fn render_error_banner(
        &self,
        tab_idx: usize,
        message: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        const MAX_TEXT_HEIGHT: f32 = 160.0;
        let tab = &self.tabs[tab_idx];
        let tab_id = tab.id;
        let failed = tab.failed_range().map(|range| range.start);
        let show_log = tab.is_script() && !tab.show_execution_log;
        div()
            .flex()
            .flex_none()
            .items_start()
            .gap_2()
            .w_full()
            .px_3()
            .py_2()
            .bg(rgba(0xf8514926))
            .border_b_1()
            .border_color(rgb(0xf85149))
            .text_size(px(12.0))
            .text_color(rgb(0xff7b72))
            .child(div().flex_none().child("✕"))
            .child(
                div()
                    .id("error-banner-text")
                    .flex_1()
                    .min_w_0()
                    .max_h(px(MAX_TEXT_HEIGHT))
                    .overflow_y_scroll()
                    .child(message.to_string()),
            )
            .children(failed.map(|offset| {
                super::script_tools::tool("Go to Error").on_click(cx.listener(
                    move |this, _, _, cx| {
                        if this.tabs.get(this.active_tab).map(|tab| tab.id) == Some(tab_id)
                            && this.focus_script_editor(true)
                        {
                            this.blur_navigator_filter();
                            this.tabs[this.active_tab].editor.go_to(offset);
                        }
                        cx.notify();
                    },
                ))
            }))
            .children(show_log.then(|| {
                super::script_tools::tool("Show log").on_click(cx.listener(
                    move |this, _, _, cx| {
                        if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == tab_id) {
                            tab.show_execution_log = true;
                        }
                        cx.notify();
                    },
                ))
            }))
    }
```

- [x] Run `cargo test -p fastdb-app run_source`, `cargo test -p fastdb-app tab_state`, `cargo test -p fastdb-app pinned_script`. Expected: PASS.
- [x] Checkpoint: Ready to commit: the changed files — "feat(app): show a sql error once and lead to the failed statement"

### Task 9: Verification & Docs
**Type:** Feature. **Test level:** full suite and end-to-end.

**Files:** Modify `docs/guide/navigator-and-tables.md`, `docs/guide/sql-editor.md`, `docs/guide/type-handling.md`, `docs/guide/not-built-yet.md`, `docs/PROVIDERS.md`.

**Interfaces:** Consumes: Tasks 1–8. Produces: none.

- [x] Docs (RED: n/a — no executable behavior; check with `git diff docs/`):
  - `navigator-and-tables.md:17`: Materialized Views and Other Relations do not appear for SQLite. `:18`: other providers keep connection → databases → schemas → tables; SQLite shows Tables and Views directly under the connection. `:20`: on SQLite, SQL Editor and Refresh are on the connection, Create Table…/Create View… on the folders.
  - After `:18`: the Dependencies, References, Partitions, Triggers, Rules and Policies folders load when opened and show the same data as Properties; a folder the provider does not support is hidden, and one without a reader says so.
  - `:112-117`: the commands are in the **Export ▾** menu of the result footer (Import CSV… in table tabs only). `:114`: SQLite NUMERIC/DECIMAL values export as JSON numbers.
  - `:122`: NUMERIC/DECIMAL columns are numeric; paste, transfer and import refuse other text, including an empty CSV field that is not the NULL token. Add that numeric columns are right-aligned in the grid for every provider.
  - `:126`: add that SQLite provides Triggers.
  - `type-handling.md:4`: SQLite NUMERIC/DECIMAL are numeric, whatever their precision.
  - `sql-editor.md:46`: the full error is shown once above the result, with **Go to Error** and **Show log**; the failed statement is underlined in red until the text changes or SQL runs again. A timed-out statement is marked too; a run the user cancels marks nothing.
  - `PROVIDERS.md:574`: add "triggers" to SQLite's available readers. Near `:423`: the trigger reader is limited to 256 triggers and 1 MiB per relation.
  - `not-built-yet.md`: add acceptance steps the end-to-end check could not observe, if any.
- [x] Run and quote: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build -p fastdb-app`.
- [x] End-to-end check with an isolated copy of the app (own bundle id, `FASTDB_CONFIG_DIR` in a scratch folder, `FASTDB_LOCAL_CREDENTIALS=1`) on a disposable SQLite file with `orders(total NUMERIC(10,2))`, a view, and the trigger `trg_orders`. Never use real connections. Expected evidence:
  1. The tree reads connection → Tables, Views. Under `orders`, Triggers lists `trg_orders`; Partitions, Rules and Policies are absent; Dependencies says the reader is not implemented.
  2. `total` has the `123` badge and its values touch the right edge; text columns stay left-aligned; a number wider than its column (narrow the column, and use `123456789012`) still shows its leading digits and does not spill into the next cell.
  3. At a window width of 1280 px the footer shows Save/Cancel, Export ▾, fetch size, row count and Find…. The menu opens above the button; Escape and an outside click close it; Import CSV… appears for a table and not for a SQL result.
  4. In a script `SELECT 1; SELECT missing_col FROM orders;` run as a script, the full error appears once in the result area, the status bar shows one line, and only the second statement is underlined. Go to Error moves the caret there, Show log opens the log, and typing a character removes the underline and the button.
     Repeat with Execute and the caret in the second statement, then with Explain on it: the same statement is underlined. Cancel a long recursive `WITH` query: one banner, no underline. With Timeout: 5 s the same query is underlined.
  5. With the Triggers folder open, create a second trigger from a SQL tab and choose Refresh: the folder lists both. Properties → Triggers shows the source of `trg_orders`.
  6. A PostgreSQL or MySQL tree still shows databases and schemas. Without a disposable server this step is reported as not run.
  - Not observed: dragging a column narrower, right-click Refresh with the Triggers folder open, PostgreSQL/MySQL trees (no local server), and Go to Error on a long script. Opening a 5 MB script exhausts memory; the editor renders every line, as it did before this plan, so that is separate work.
- [x] Final gate of the global `CLAUDE.md` ("Before reporting done"), with the independent review by `code-review-strict`.
- [x] Clean up scratch files and debug artifacts; keep the runnable binary.
