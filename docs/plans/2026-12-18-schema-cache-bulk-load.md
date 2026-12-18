# Schema Cache Bulk Load Implementation Plan
> **For agentic workers:** REQUIRED SUB-SKILL: subagent-driven-strict or executing-plans-strict. Tasks are `### Task N: <name>`; steps use `- [ ]`.

**Goal:** Reload the autocomplete schema cache in one SQLite transaction, not one autocommit `INSERT` per table and column, so a schema refresh on the UI thread takes a fraction of today's 27 ms (2,000 tables × 5 columns) to 270 ms (10,000 × 10). A failed reload keeps the previous cache instead of leaving it partial.
**Architecture:** A new `SchemaCache::replace_all` clears and reloads both tables inside one transaction, using prepared statements and one lock hold. `connections.rs` calls it through a small `load_schema_cache` function that a test can call without GPUI.
**Tech Stack:** Rust; crates `sql-intel` (rusqlite 0.32, bundled) and `fastdb-app`.
**Branch:** `chore/schema-cache-bulk-load` (from `origin/main`).
**Plan review:** Approved, round 2; rejected: GUI end-to-end check (no computer-use tools in this session; the user's goal excludes computer use) — rejection upheld by the reviewer

## Confirmed Requirements
- The user approved this change on 2026-12-18 ("làm cả 2 luôn"), based on investigation P3-02 (`/private/tmp/claude-502/s/551919128168/scratchpad/p3-01-p3-02-investigation.md`). Lookup latency is fine (p99 ≤ 0.17 ms); the per-row reload is the cost.

## Decision Log
- Bulk-load the schema cache → not posted: no ticket; recorded in the PR description and the architecture plan (P3-02).

## Scope Map
Invariant: after a schema load, completion offers exactly the loaded tables and columns, and a failed load never leaves a partial cache.

| Path | In / out |
| --- | --- |
| `connections.rs:547-571` `apply_schema_metadata_for` (per-row `clear`/`add_table`/`add_column`, errors ignored) | in (Task 3) |
| `SchemaCache` storage and lock (`schema_cache.rs`) | in (Task 2) |
| `add_table`, `add_column`, `clear` (`schema_cache.rs:42-108`) | out (unchanged: still used by tests in `sql-intel`, `ui-editor` and `app`. `clear` loses its only production caller; removing it needs the user's approval, so it is listed as a follow-up) |
| Moving the reload off the UI thread | out (follow-up: re-measure after Task 3; worth it only if the bulk load still costs whole frames) |
| Completion lookup (`completion.rs`, `search_*`) | out (unchanged: measured fast) |

## Impact Map
| Changed symbol | Caller | Before / after | Status |
| --- | --- | --- | --- |
| `apply_schema_metadata_for` | connect (`connections.rs:268`) and refresh (`:519`) | per-row inserts, partial cache on error, errors ignored / one transaction, previous cache kept on error, error logged | intended (Task 3 tests on `load_schema_cache`) |
| `SchemaCache` (new method only) | none existing | — | unchanged |

## Existing Data & States
- A cache already holding another schema (refresh after DDL, or reconnect) → `replace_all` drops the old rows first, so no stale table survives → Task 2 test `replace_all_drops_tables_from_the_previous_load`.
- Duplicate table or column entries in metadata (for example the same name reported twice) → `INSERT OR REPLACE` keeps one row, as today → Task 2 test.

## Global Constraints
- Rules: `/Users/dev/Desktop/fastdb/CLAUDE.md` (keep heavy work off the render path), `/Users/dev/.claude/CLAUDE.md`.
- No new dependencies. Final checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Commits: only when asked; each task ends with `Ready to commit`. Execution starts by committing this plan file on its own (`docs: add schema cache bulk load plan`). Measurements go into the executor's report and are copied into this plan in Task 4's docs commit, never into code commits. Run `cargo fmt --all` before each Ready-to-commit step.

## Technical Defaults
- `rusqlite::Connection::transaction` (requires `&mut Connection`, which is available through the `MutexGuard`). Dropping a `Transaction` without `commit` rolls back (rusqlite's default `DropBehavior::Rollback`), so an error at any insert keeps the previous rows.
- A failed reload is logged with `tracing::warn!` (the app's existing pattern, for example `connection_config.rs:620`). Today the errors are discarded with `let _`.

## Risks & Rollback
- One lock hold for the whole reload blocks completion lookups for its duration. Today the loop takes the lock thousands of times; both run on the UI thread, so lookups cannot interleave either way. Revert the commits to roll back; no persisted data is involved (the cache is in-memory SQLite).

### Task 1: Measure the current reload
**Type:** refactor (measurement only) · **Test level:** n/a (example)
**Files:** create `crates/sql-intel/examples/schema_cache_load.rs`

`RED: n/a — measurement only, checked by running the example.`

- [x] Create `crates/sql-intel/examples/schema_cache_load.rs`:

```rust
//! Autocomplete schema-cache reload time at the PostgreSQL benchmark fixture's size
//! and a larger schema (P3-02 before/after measurement). Run with:
//! `cargo run --release -p sql-intel --example schema_cache_load`
use std::time::Instant;

use anyhow::Result;
use sql_intel::SchemaCache;

const RUNS: usize = 3;

struct Schema {
    tables: Vec<(String, String)>,
    columns: Vec<(String, String, String, bool)>,
}

/// `tables` tables spread over 20 schemas, each with `cols` varchar columns
fn schema(tables: usize, cols: usize) -> Schema {
    let tables: Vec<(String, String)> = (0..tables)
        .map(|t| (format!("s{:02}", t % 20), format!("table_{t:05}")))
        .collect();
    let columns = tables
        .iter()
        .flat_map(|(schema, table)| {
            (0..cols).map(move |c| (schema.clone(), table.clone(), format!("col_{c:03}"), c == 0))
        })
        .collect();
    Schema { tables, columns }
}

/// The reload `apply_schema_metadata_for` performed before P3-02: one autocommit
/// insert per row
fn per_row(cache: &SchemaCache, schema: &Schema) -> Result<()> {
    cache.clear()?;
    for (s, t) in &schema.tables {
        cache.add_table(s, t, "BASE TABLE")?;
    }
    for (s, t, c, pk) in &schema.columns {
        cache.add_column(s, t, c, "varchar", *pk)?;
    }
    Ok(())
}

/// Milliseconds for each of `RUNS` reloads
fn runs(mut reload: impl FnMut() -> Result<()>) -> Result<Vec<String>> {
    (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            reload()?;
            Ok(format!("{:.1}", start.elapsed().as_secs_f64() * 1000.0))
        })
        .collect()
}

fn main() -> Result<()> {
    for (tables, cols) in [(2_000, 5), (10_000, 10)] {
        let schema = schema(tables, cols);
        let cache = SchemaCache::new()?;
        let ms = runs(|| per_row(&cache, &schema))?;
        println!("{tables} x {cols} per-row ms: {}", ms.join(", "));
    }
    Ok(())
}
```

- [x] Run `cargo run --release -p sql-intel --example schema_cache_load` once (three reloads per size). Record the output in the report (`Before`). Expected: two lines with figures close to the investigation's (about 27 ms and about 270 ms).
- [x] Run `cargo fmt --all`.
- [x] Ready to commit: `crates/sql-intel/examples/schema_cache_load.rs` — "test(sql-intel): measure schema cache reload time"

### Task 2: Replace the cached schema in one transaction
**Type:** feature · **Test level:** unit (real in-memory SQLite)
**Files:** `crates/sql-intel/src/schema_cache.rs` (new types before `impl SchemaCache`, new method after `clear`, tests module); `crates/sql-intel/examples/schema_cache_load.rs`
**Interfaces:** Produces

```rust
pub struct CachedTable<'a> { pub schema: &'a str, pub table: &'a str, pub table_type: &'a str }
pub struct CachedColumn<'a> { pub schema: &'a str, pub table: &'a str, pub column: &'a str, pub data_type: &'a str, pub is_pk: bool }
impl SchemaCache {
    pub fn replace_all<'a>(
        &self,
        tables: impl IntoIterator<Item = CachedTable<'a>>,
        columns: impl IntoIterator<Item = CachedColumn<'a>>,
    ) -> Result<()>;
}
```

- [x] Add to the `schema_cache.rs` tests module:

```rust
    fn table<'a>(table: &'a str) -> CachedTable<'a> {
        CachedTable { schema: "public", table, table_type: "BASE TABLE" }
    }

    fn column<'a>(table: &'a str, column: &'a str) -> CachedColumn<'a> {
        CachedColumn { schema: "public", table, column, data_type: "varchar", is_pk: false }
    }

    #[test]
    fn replace_all_loads_tables_and_their_columns() {
        let cache = SchemaCache::new().unwrap();
        cache
            .replace_all(
                [table("users"), table("orders")],
                [column("users", "email"), column("users", "id"), column("orders", "total")],
            )
            .unwrap();
        assert_eq!(cache.search_tables("").unwrap(), vec!["orders", "users"]);
        assert_eq!(cache.search_columns("users", "").unwrap(), vec!["email", "id"]);
        assert_eq!(cache.search_columns("orders", "to").unwrap(), vec!["total"]);
    }

    #[test]
    fn replace_all_drops_tables_from_the_previous_load() {
        let cache = SchemaCache::new().unwrap();
        cache.add_table("public", "old", "BASE TABLE").unwrap();
        cache.add_column("public", "old", "gone", "int", false).unwrap();
        cache
            .replace_all([table("new"), table("new")], [column("new", "a"), column("new", "a")])
            .unwrap();
        assert_eq!(cache.search_tables("").unwrap(), vec!["new"]);
        assert_eq!(cache.search_columns("", "").unwrap(), vec!["a"]);

        cache.replace_all([], []).unwrap();
        assert!(cache.search_tables("").unwrap().is_empty());
        assert!(cache.search_columns("", "").unwrap().is_empty());
    }

    #[test]
    fn a_failed_replace_all_keeps_the_previous_schema() {
        let cache = SchemaCache::new().unwrap();
        cache.replace_all([table("kept")], []).unwrap();
        // Break the transaction: its DELETE FROM columns fails on the dropped table
        cache
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE columns;")
            .unwrap();
        assert!(cache
            .replace_all([table("new")], [column("new", "a")])
            .is_err());
        assert_eq!(cache.search_tables("").unwrap(), vec!["kept"]);
    }
```

- [x] Run `cargo test -p sql-intel replace_all`; expect a compile FAILURE (`CachedTable`, `CachedColumn` and `replace_all` are not defined).
- [x] Add before `impl SchemaCache`:

```rust
/// One table for `SchemaCache::replace_all`
pub struct CachedTable<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    pub table_type: &'a str,
}

/// One column for `SchemaCache::replace_all`
pub struct CachedColumn<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    pub column: &'a str,
    pub data_type: &'a str,
    pub is_pk: bool,
}
```

- [x] Add after `clear`:

```rust
    /// Replaces every cached table and column in one transaction under one lock: much
    /// faster than per-row inserts, and an error keeps the previous schema (the
    /// uncommitted transaction rolls back when dropped)
    pub fn replace_all<'a>(
        &self,
        tables: impl IntoIterator<Item = CachedTable<'a>>,
        columns: impl IntoIterator<Item = CachedColumn<'a>>,
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute_batch("DELETE FROM tables; DELETE FROM columns;")?;
        {
            let mut insert_table = tx.prepare(
                "INSERT OR REPLACE INTO tables (schema_name, table_name, table_type) VALUES (?1, ?2, ?3);",
            )?;
            for t in tables {
                insert_table.execute(params![t.schema, t.table, t.table_type])?;
            }
            let mut insert_column = tx.prepare(
                "INSERT OR REPLACE INTO columns (schema_name, table_name, column_name, data_type, is_pk) VALUES (?1, ?2, ?3, ?4, ?5);",
            )?;
            for c in columns {
                insert_column.execute(params![
                    c.schema,
                    c.table,
                    c.column,
                    c.data_type,
                    if c.is_pk { 1 } else { 0 }
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
```

- [x] Run `cargo test -p sql-intel`; expect PASS (including `a_failed_replace_all_keeps_the_previous_schema`: the `DELETE FROM columns` inside the transaction fails on the dropped table, the transaction rolls back, and `kept` remains).
- [x] In the example, add after `per_row`:

```rust
/// The reload after P3-02: one transaction
fn bulk(cache: &SchemaCache, schema: &Schema) -> Result<()> {
    cache.replace_all(
        schema.tables.iter().map(|(s, t)| sql_intel::CachedTable {
            schema: s,
            table: t,
            table_type: "BASE TABLE",
        }),
        schema.columns.iter().map(|(s, t, c, pk)| sql_intel::CachedColumn {
            schema: s,
            table: t,
            column: c,
            data_type: "varchar",
            is_pk: *pk,
        }),
    )
}
```

  and in `main`, after the `per-row` line:

```rust
        let ms = runs(|| bulk(&cache, &schema))?;
        println!("{tables} x {cols} bulk ms: {}", ms.join(", "));
```

- [x] Run the example once; record the output in the report (`After`). Expected: the `bulk` lines are lower than the `per-row` lines of the same run. If they are not, stop and report.
- [x] `cargo clippy -p sql-intel --all-targets -- -D warnings` passes.
- [x] Run `cargo fmt --all`.
- [x] Ready to commit: `crates/sql-intel/src/schema_cache.rs`, `crates/sql-intel/examples/schema_cache_load.rs` — "perf(sql-intel): reload the schema cache in one transaction"

### Task 3: Load connection metadata through `replace_all`
**Type:** feature · **Test level:** unit (real in-memory SQLite)
**Files:** `crates/app/src/workspace/connections.rs:547-571` and a new tests module at the end of that file (or its existing tests module, if it has one)
**Interfaces:** Consumes `SchemaCache::replace_all`, `CachedTable`, `CachedColumn` (Task 2). Produces `fn load_schema_cache(cache: &sql_intel::SchemaCache, tables: &[db_wire::TableSummary], columns: &[(String, String, Vec<ColumnMeta>)]) -> anyhow::Result<()>` (module-private).

- [x] Add the test (module `schema_cache_load_tests` at the end of `connections.rs`, with `use super::*;`):

```rust
#[cfg(test)]
mod schema_cache_load_tests {
    use super::*;

    #[test]
    fn loads_every_table_and_column_and_replaces_the_previous_schema() {
        let cache = sql_intel::SchemaCache::new().unwrap();
        cache.add_table("public", "stale", "BASE TABLE").unwrap();
        let tables = vec![db_wire::TableSummary {
            schema: "sales".into(),
            name: "orders".into(),
            table_type: "BASE TABLE".into(),
            estimated_rows: None,
        }];
        let mut id = ColumnMeta::new("id", db_wire::DataType::Int4);
        id.is_primary_key = true;
        let columns = vec![(
            "sales".to_string(),
            "orders".to_string(),
            vec![id, ColumnMeta::new("total", db_wire::DataType::Numeric)],
        )];

        load_schema_cache(&cache, &tables, &columns).unwrap();

        assert_eq!(cache.search_tables("").unwrap(), vec!["orders"]);
        assert_eq!(cache.search_columns("orders", "").unwrap(), vec!["id", "total"]);
    }
}
```

  If `db_wire::DataType` or `ColumnMeta::is_primary_key` are not reachable under those paths, use the paths `connections.rs` already uses for `ColumnMeta`, and the field `apply_schema_metadata_for` reads (`c.is_primary_key`, line 569). Do not change the assertions.
- [x] Run `cargo test -p fastdb-app schema_cache_load`; expect a compile FAILURE (`load_schema_cache` is not defined).
- [x] Add above `impl` blocks in `connections.rs` (module level):

```rust
/// Replaces the autocomplete cache with these tables and columns in one transaction
fn load_schema_cache(
    cache: &sql_intel::SchemaCache,
    tables: &[db_wire::TableSummary],
    columns: &[(String, String, Vec<ColumnMeta>)],
) -> anyhow::Result<()> {
    cache.replace_all(
        tables.iter().map(|t| sql_intel::CachedTable {
            schema: &t.schema,
            table: &t.name,
            table_type: &t.table_type,
        }),
        columns.iter().flat_map(|(schema, table, cols)| {
            cols.iter().map(move |c| sql_intel::CachedColumn {
                schema,
                table,
                column: &c.name,
                data_type: c.data_type.display_name(),
                is_pk: c.is_primary_key,
            })
        }),
    )
}
```

- [x] In `apply_schema_metadata_for`, replace lines 548-573 (from `let _ = self.connections.session(connection_id).schema_cache.clear();` through the end of the `for (schema, table, cols) in metadata.columns` loop) with:

```rust
        if let Err(error) = load_schema_cache(
            &self.connections.session(connection_id).schema_cache,
            &metadata.tables,
            &metadata.columns,
        ) {
            tracing::warn!("Keeping the previous autocomplete schema; reloading it failed: {error:#}");
        }

        let mut col_map = HashMap::new();
        for (schema, table, cols) in metadata.columns {
            col_map.insert((schema, table), cols);
        }
```

  Keep the following line (`self.connections.session_mut(connection_id).table_columns = Arc::new(col_map);`) and everything after it unchanged. If `metadata.tables` is used later in the function, borrow it as above. Do not move it before its last use.
- [x] Run `cargo test -p fastdb-app`; expect PASS.
- [x] Run `cargo fmt --all`.
- [x] Ready to commit: `crates/app/src/workspace/connections.rs` — "perf(app): load connection schemas into the autocomplete cache in one transaction"

### Task 4: Verification and docs
**Type:** docs · **Test level:** full suite
**Files:** `docs/plans/2026-11-03-codebase-architecture-improvements.md` (P3-02 line, 224)

`RED: n/a — no executable behavior, checked by the full suite and a diff review.`

- [x] Tick P3-02 and append: "Measured in [schema cache bulk load](2026-12-18-schema-cache-bulk-load.md): lookup p99 ≤ 0.17 ms at 10,000 tables × 10 columns, so no trie. The reload, not the lookup, was the cost; it now runs in one transaction (numbers in that plan). Follow-up: at 10,000 × 10 the bulk reload still takes several frames on the UI thread; move it off the UI thread if large schemas matter."
- [x] No `docs/guide/` change: completion behavior is unchanged.
- [x] `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`; expect all clean (live-provider tests skip without `FASTDB_TEST_*`).
- [x] Copy the Before/After measurements from the reports into this plan's Measurements section.
- [x] End to end: the GPUI call site (`apply_schema_metadata_for`) and the UI freeze were not observed. The project allows Computer Use, but this session has no computer-use tools loaded (no `mcp__computer-use__*` or `app_*` tools); the user excluded GUI work (goal: "fix all issues that do not need computer use"). `load_schema_cache` is tested against a real in-memory SQLite cache. Report the desktop check as not verified.
- [x] Ready to commit: the architecture plan and this plan — "docs: record p3-02 schema cache measurements"

## Measurements
Release builds, same Mac, 2026-12-19: `cargo run --release -p sql-intel --example schema_cache_load`, three runs each, in milliseconds.

| Schema size | Before: per-row autocommit inserts | After: `replace_all` (one transaction) |
| --- | --- | --- |
| 2,000 tables × 5 columns | 54.2, 29.8, 24.5 | 6.7, 6.6, 6.5 |
| 10,000 tables × 10 columns | 239.9, 259.0, 255.2 | 71.1, 72.5, 73.9 |

The per-row path re-measured after the change: 25.7, 25.0, 25.0 (2,000 × 5) and 241.7, 283.8, 262.1 (10,000 × 10), so the bulk load is about 3.7× faster at both sizes. Lookup latency (investigation, unchanged): p99 ≤ 0.17 ms at 10,000 × 10.

Lookup latency (investigation, 2026-12-18; temporary probe of `get_completions`, 500 calls per query (table-prefix, alias-column and all-table column prefixes); probe removed afterwards):
- 2,000 × 5: worst p99 0.050 ms (a column search across all tables).
- 10,000 × 10: worst p99 0.168 ms, max 0.218 ms; table-prefix p99 0.038 ms; alias column p99 0.006 ms.
- Lock wait: refresh and lookup both run on the UI thread, so they cannot overlap; `replace_all` holds the lock for the whole reload (~72 ms at 10,000 × 10), still on the UI thread (superseded: see "Follow-up done: reload off the UI thread" below).

## Deviations
- Tasks 1 and 2 share one commit: the example measures the per-row path and `replace_all` side by side, so it changed in both tasks.
- The `schema_cache_load_tests` module imports `super::{ColumnMeta, load_schema_cache}` instead of `super::*`: the glob import hit "recursion limit reached while expanding #[test]" in `connections.rs` (cause not investigated; gpui's `test` macro suspected).
- `replace_all` uses SQLite's default DEFERRED transaction: the only connection sits behind the cache's `Mutex`, so no other reader or writer can observe it mid-reload.
- Known gap (review, Minor): if `replace_all` fails, `apply_schema_metadata_for` logs a warning and keeps the previous autocomplete schema while the navigator shows the new metadata, until the next successful refresh. An in-memory insert failing is close to unreachable.

## Follow-up done: reload off the UI thread
`apply_schema_metadata_for` no longer loads the cache on the UI thread. It builds a fresh in-memory SQLite database on the GPUI background executor (`SchemaCache::build_detached`, no lock held), then `SchemaCache::install` swaps it into the shared `Mutex<Connection>`; the `Arc<SchemaCache>` the editor's completion holds is unchanged. A build is installed only if the session is still open and connected, still owns the same cache (a reconnect replaces it), and its `metadata_generation` is unchanged, so an older refresh finishing last, a disconnect or a closed connection never installs a stale schema. A failed build keeps the previous cache and logs a warning, as before.

Release build, same example, 2026-12-19, three runs each, in milliseconds:

| Schema size | `replace_all` (lock held throughout) | `build_detached` (background, no lock) | `install` (lock hold, upper bound) |
| --- | --- | --- | --- |
| 2,000 tables × 5 columns | 7.4, 7.3, 8.7 | 7.5, 7.1, 7.8 | 0.0, 0.0, 0.0 |
| 10,000 tables × 10 columns | 77.7, 82.0, 79.5 | 76.5, 76.8, 76.9 | 0.3, 0.3, 0.3 |

`install` time includes freeing the previous database after the unlock. The UI thread clones the session's table list into the build ticket: 0.18 ms for 10,000 tables (release build, best of 50, a struct of three `String`s and an `Option<u64>`), so `ConnectionSession.tables` stays a plain `Vec`. Until the first build installs, a new connection's autocomplete is empty for about the build time.
- A build overtaken by a newer refresh, a disconnect or a reconnect is not cancelled: it runs to the end and its result is dropped by the generation check. No wrong result, only wasted background CPU; cancellation was left out on purpose.
