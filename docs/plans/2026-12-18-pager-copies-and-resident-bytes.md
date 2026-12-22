# Pager Copies and Resident Bytes Implementation Plan
> **For agentic workers:** REQUIRED SUB-SKILL: subagent-driven-strict or executing-plans-strict. Tasks are `### Task N: <name>`; steps use `- [ ]`.

**Goal:** Close two items from `docs/plans/2026-11-03-codebase-architecture-improvements.md`:
- **P2-03 (line 214):** remove the intermediate `Vec<u8>` copy that `QueryResultPager::get_cell` makes for the grid text (`ui_grid::resolve_cell`) and for the CSV/SQL export in `db-wire/src/export.rs`. Output stays byte-for-byte the same.
- **P2-05 (line 216):** bound the pager's resident memory by bytes instead of by page count. The active page counts toward the budget, rows larger than 64 KiB are covered, and evicted pages read back byte-for-byte.

**Architecture:** No new module.
- **P2-03:** the consumers switch from `get_cell` to the existing `with_cell` visitor (`crates/mem-engine/src/pager.rs:214`). It has the same `None` semantics (SQL NULL, out of range or unreadable page) and borrows the page's bytes instead of copying them.
- **P2-05:** the pager keeps an unbounded `LruCache` inside a `ResidentCache` that tracks the heap bytes of the cached pages. An `AtomicUsize` tracks the active page's heap bytes. After every insert, reload or growth of the active page, one eviction function spills least-recently-used pages until cached plus active bytes fit `max_resident_bytes`.

**Tech Stack:** Rust 2024; crates `mem-engine`, `db-wire`, `ui-grid`; `lru` 0.13.0 (`Cargo.lock`; `LruCache::unbounded`, `peek_lru`, `pop_lru`, `put` returning the old value).

**Branch:** `fix/pager-copies-and-resident-bytes`, created from `main` (bac6628 or later).

**Plan review:** Approved, round 4 (rounds 3–4 user-approved; round 2's I1 settled by the user's decision in Confirmed Requirements); rejected: none

## Confirmed Requirements
- The user asked for a plan covering P2-03 and P2-05 together (chat, 2026-12-18: "lap plan cho 2 items do luon di").
- The P2-03 and P2-05 bullets in the architecture plan (lines 214 and 216) and its findings table rows 4.4 and 4.9 (lines 195 and 200) are the spec.
- When a spill fails while the pages are over budget, the next rollover stops the stream with an error instead of keeping every later page in memory; rows already received stay readable (user, chat, 2026-12-18: "Dừng query").

## Decision Log
- Plan both items in one plan → not posted: no ticket system; decided in chat.
- A failed spill over budget stops the stream → not posted: no ticket system; decided in chat. Add one line to the PR description.

## Scope Map
**Invariants:**
- P2-03: every consumer in scope renders or writes the same bytes as before for NULL, empty, invalid UTF-8, edited, new and spilled cells.
- P2-05: after every append and every page reload, the pager's own resident page bytes (cached plus active) are at most `max_resident_bytes`. Two excesses are allowed: the most recently cached page may stay alone even when it plus the active page exceeds the budget, and the active page alone may exceed it (it cannot be spilled). A failed spill keeps that page in memory (logged); a rollover that then cannot fit the budget refuses the row, which ends the stream, so memory stays bounded by the budget plus the pages stored before the refusal plus one page per retry.

| Path | Decision |
| :--- | :--- |
| `ui_grid::resolve_cell` fetched-cell read (`crates/ui-grid/src/grid_element.rs:93-97`), used by rows, widths, state and clipboard | in (Task 3) |
| CSV export `export_to_csv_rows` (`crates/db-wire/src/export.rs:35`) | in (Task 2) |
| SQL export `export_to_sql_inserts_for_target` (`crates/db-wire/src/export.rs:117-119`) | in (Task 2) |
| Grid selection copy `to_tsv` / `to_csv` / `to_sql_insert` (`crates/ui-grid/src/selection.rs:67,88,131`) | out (follow-up: same `with_cell` swap; the analysis (row 4.9) did not name it, and a clipboard copy is bounded by the selection) |
| Full export SQL path (`crates/db-wire/src/transfer/export.rs:70`) | out (follow-up: same swap. Its CSV path already makes one allocation, since `String::from_utf8` reuses the `Vec`; the analysis did not name it) |
| Edit SQL builder `sql.rs:155`, `data_edit.rs:221`, one-cell setting reads (`table_session.rs`, `session_controls.rs`, `query_plan.rs`, ...) | out: they own the bytes or read single cells; P2-02 covers the edit path |
| Per-cell `locate_row` and `get_page` lock traffic in export loops | out (follow-up: row-wise page access; outside P2-03's "use `with_cell`") |
| Pager resident bytes: sealed pages on rollover (`pager.rs:127-142`) | in (Task 4) |
| Pager resident bytes: pages reloaded from spill (`pager.rs:163-183`) | in (Task 4) |
| Pager resident bytes: the active page, including a first oversized row and a grown offsets buffer | in (Task 4) |
| Page snapshots readers still hold (`Arc<SlottedPage>` clones in the grid, export or search) | out: owned by the reader and freed when it drops them. The budget covers only the pager's own pages (Technical Default 3) |
| Overflow storage for rows larger than 64 KiB | out: not needed. One-row pages plus byte accounting meet the bound (the architecture plan allows overflow storage "only if needed") |
| JSON export `app/src/workspace/export/json.rs:31` (`get_cell` then `as_deref()`), dispatched beside CSV/SQL at `app/src/workspace/export.rs:136-151` | out (follow-up: same `with_cell` swap; row 4.9 names only `resolve_cell` and `db-wire/src/export.rs`). Recorded in the architecture plan by Task 5 |
| Markdown/HTML export `app/src/workspace/export/markup.rs:49` | out (follow-up, as JSON; it builds an owned `String` per cell anyway). Recorded by Task 5 |
| "Fetch next" row copy `tab_state.rs:674` | out: `append_row` needs every cell of the row at once, so one cell cannot be processed inside a single-cell callback |
| Import from a result `transfer/import.rs:214` | out: it needs an owned `Value`; `String::from_utf8` reuses the copied `Vec`, so there is one allocation either way |
| `ui-grid/src/search.rs:150` | unchanged: it already borrows the page (`search.rs:141-151`) |
| Spill file growth on disk (`spiller.rs`) | out (follow-up; not part of P2-05). Recorded by Task 5 |
| Docs that state "1,024 pages" (`docs/development/architecture.md:17,57`, `benchmarks/README.md:66`) | in (Task 5) |

## Impact Map
| Changed shared symbol | Caller / consumer | Before → after | Verdict |
| :--- | :--- | :--- | :--- |
| `resolve_cell` body | `rows.rs:211`, `widths.rs:59,99`, `state.rs:183,294`, `data_panel.rs:523`, `grid_clipboard.rs:124` | same `Option<String>`, one allocation instead of two | unchanged (Task 3 `resolve_cell_reads_fetched_staged_and_new_values`) |
| `export_to_csv_rows`, `export_to_sql_inserts_for_target` bodies | `app/src/workspace/export.rs:140,151`, `db-wire/tests/workflow_test.rs:119,131,533,548` | same bytes, no per-cell `Vec` | unchanged (Task 2 `export_keeps_invalid_utf8_null_empty_and_spilled_cells`, existing export tests) |
| `QueryResultPager` eviction policy (`insert_sealed_page`, `get_page`, `append_row`) | every producer (drivers via `stream.rs`) and reader | keeps 1,024 sealed pages plus the active page, whatever their size → keeps cached + active heap bytes ≤ 64 MiB (one-page allowance) | intended (Task 4 tests). With the benchmark's 36-byte cells, pages are about 66 KiB, so roughly 990 pages stay resident instead of 1,024 (Task 5 measures `peak_rss_mib` and `scroll_p95_ms`) |
| `with_max_resident_pages(n)` | `pager.rs` test `test_pager_spill_and_random_access` (3), `crates/mem-engine/tests/load_test.rs:13` (128), `crates/ui-grid/src/search.rs:179` test pager (2) | n sealed pages + active → budget of `max(n, 2) × PAGE_SIZE` bytes, active page included, so fewer sealed pages stay cached (one, via the allowance, in `search.rs`) | intended (Task 4 `page_count_budget_converts_to_bytes`). The three callers only assert data correctness, not page counts; Task 4 runs all three and they must still pass |
| `append_row` / `get_page` error behavior | `stream.rs:84` (`commit_row` reports an `Err` as a stream error and the stream ends), `tab_state.rs:674-676` (an `Err` stops the "fetch next" copy; `append.copied` is not advanced, and a retry re-appends from there), every `get_page`/`with_cell`/`get_cell` reader | today a spill failure during eviction returns `Err` from `append_row` after the active page was replaced (the sealed page is lost and its start is never registered) and from `get_page` after a successful reload → `append_row` returns `Err` only on a rollover that cannot fit the budget, before the row is stored and with the new page's start already registered; a failed spill after a row is stored, or during a reload, is only logged | intended (Task 4 `failed_spill_stops_the_stream_and_keeps_stored_rows_readable`); user decision in Confirmed Requirements |
| New `with_max_resident_bytes`, `resident_bytes`, `DEFAULT_MAX_RESIDENT_BYTES`, `SlottedPage::heap_bytes` | none yet | additive | unchanged for existing callers |

## Existing Data & States
| Pre-existing case | Intended behavior | Task / test |
| :--- | :--- | :--- |
| Spill files from earlier sessions | Untouched; each pager writes its own file (`spiller.rs:29`) | none: no persisted format change |
| Results with rows over 64 KiB (LOB columns) | Each such row sits alone in a page (`slotted_page.rs:109`); its heap bytes now count toward the budget | Task 4 `oversized_rows_stay_within_the_resident_byte_budget` |
| A result whose single row (page) exceeds the whole budget | Kept in memory as the active page, or as the newest cached page, so it stays readable without a reload per access | Task 4 `newest_page_stays_cached_when_it_alone_exceeds_the_budget` |
| Spill directory full or unwritable mid-stream | Rows already stored stay readable; the next rollover that cannot fit the budget ends the stream with "Cannot spill result pages to disk, so the result stops at N rows"; a warning is logged per failed spill | Task 4 `failed_spill_stops_the_stream_and_keeps_stored_rows_readable` |
| Results with small rows (benchmark shape) | Behavior and output unchanged; slightly fewer cached pages | Task 4 `active_page_counts_toward_the_budget`; Task 5 benchmark |
| Edited, NULL, empty and invalid-UTF-8 cells shown in the grid | Same text as today | Task 3 test |

## Global Constraints
- Project rules: `/Users/dev/Desktop/fastdb/CLAUDE.md`. Global rules: `/Users/dev/.claude/CLAUDE.md`. Follow them; do not copy them here.
- **Branch:** `fix/pager-copies-and-resident-bytes` already exists at bac6628 (created from `main` on 2026-12-18) and is checked out; the menu-bar docs follow-up is committed on its own branch (5211e36) and must not appear here.
- **Plan commit:** the project wants a multi-crate plan committed on its own before the work (project CLAUDE.md, Implementing). Task 1's first step is that checkpoint.
- **Scroll measurement:** P2-03 asks to measure scrolling and export separately. The desktop benchmark (`benchmarks/README.md`) runs three times: a baseline on the unchanged code (Task 1), a candidate after Task 3 (scrolling effect of P2-03 alone), and a candidate after Task 4 (effect of P2-05), each candidate with `--baseline` so the relative limits in `benchmarks/thresholds.json` apply. It needs an unlocked, visible desktop. Where none is available, each run is reported as pending for the user with its exact command; the baseline must then be taken by the user on bac6628 before comparing.
- Drivers keep streaming into `mem-engine`; nothing may collect a full result (project CLAUDE.md, Conventions).
- No new dependency. The export measurement is a Cargo example, as `crates/db-wire/examples/postgres_performance.rs` already is.
- Per-task commands: `cargo test -p mem-engine` (unit tests and `tests/load_test.rs`), `cargo test -p db-wire --lib export`, `cargo test -p ui-grid`.
- Per-task gate: `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings`.
- Commit policy: commit only when the user asks. Each task ends with `Ready to commit`; do not run `git commit`.
- Clean up temporary build/debug artifacts after verification. Keep the runnable binary and the dependency builds.

## Technical Defaults
1. Resident bytes are counted by allocation capacity (`payload.capacity() + row_offsets.capacity() × 4`), not by length. Reason: capacity is the memory actually held.
2. Oversized-page allowance: the eviction loop never evicts the most recently cached page. With pages larger than the budget, resident bytes can therefore reach that page plus the active page. Reason: evicting the page a reader just loaded would reload it from disk on every grid frame.
3. The budget covers only pages the pager owns (its cache and active page). Snapshots that readers still hold are theirs.
4. `DEFAULT_MAX_RESIDENT_BYTES` = 1,024 × 64 KiB = 64 MiB, the nominal budget the docs already state.
5. `with_max_resident_pages(n)` stays as a wrapper for `with_max_resident_bytes(max(n, 2) × PAGE_SIZE)`, keeping its old minimum of two pages.
6. Eviction spills a page before removing it from the cache. Today's code removes it first (`pager.rs:132-135`, `175-179`), so a failed spill loses the page. A failed spill is logged with `tracing::warn!` (page id and error only, no data), the page stays cached and moves to most recently used, and eviction returns false. Only the rollover path acts on false (it refuses the row, per Confirmed Requirements); after a stored row's growth or a reload the false is ignored, since the row or page is already in memory.
7. P2-03 acceptance: outputs are identical (tests). The export example's numbers (median of 5 runs, two invocations, release build) are reported before and after. If the after median is slower than the baseline in both invocations, stop and report to the user; otherwise continue. No fixed percentage, since a ~100 ms measurement is noisy.

## Risks & Rollback
| Risk | Mitigation | Revert |
| :--- | :--- | :--- |
| Byte accounting drifts from the real cached set (a missed `+=`/`-=`) | One `ResidentCache` holds the LRU and the byte count together; Task 4 tests check `resident_bytes` after every append and every reload | Revert Task 4 |
| More spill I/O for small-row results (fewer cached pages) | Task 5 benchmark compares `scroll_p95_ms` and `peak_rss_mib` with the thresholds in `benchmarks/thresholds.json` | Revert Task 4, or raise `DEFAULT_MAX_RESIDENT_BYTES` |
| Lock order deadlock (active → cache → spiller) | The order stays as today: `get_page` releases the active lock before taking the cache lock, and the spiller lock is never held while taking the cache lock | Revert Task 4 |
| An eviction round spills several pages while holding the cache lock (and, on active-page growth, the active lock), so render-path `get_page` calls wait | Happens only when a large row grows the active page or a large page is reloaded; today's code also spills under the cache lock. Task 5 benchmark checks `scroll_p95_ms` | Revert Task 4 |
| A spill directory that stays unwritable | The stream ends at the first rollover that cannot fit the budget (user decision); a retry adds at most one page before it is refused again | Revert Task 4 |
| `with_cell` callback runs while the page `Arc` is held | Same as today's `get_cell`, which also holds the `Arc` while copying; no lock is held during the callback (`pager.rs:218-221`) | Revert Tasks 2–3 |
| Scroll benchmark needs a visible desktop | Task 5 reports it as pending if it cannot run | n/a |
| Persisted data / APIs / formats | none: spill files are per session; additions to the public API only | n/a |

### Task 1: Export throughput example and baseline
**Type:** refactor (measurement tooling, no product behavior) · **Test level:** n/a (a measurement)
**Files:**
- Create `crates/db-wire/examples/export_throughput.rs`

**Interfaces:**
- Consumes: `db_wire::export::{export_to_csv_rows, export_to_sql_inserts_for_target}`, `db_wire::sql::SqlDialect`, `db_wire::DbDriverKind`, `mem_engine::{ColumnMeta, DataType, QueryResultPager}`
- Produces: one JSON line on stdout: `{"rows", "columns", "runs", "csv_ms", "csv_bytes", "sql_ms", "sql_bytes"}`

- [x] **Ready to commit (plan, on its own):** (committed before execution, at the user's request) `docs/plans/2026-12-18-pager-copies-and-resident-bytes.md` — "docs: add pager copies and resident bytes implementation plan"
- [x] **Desktop scroll baseline (unchanged code):** `cargo build --locked -p xtask`, `cargo build --locked --release -p fastdb-app`, then `cargo xtask benchmark --output benchmarks/results/pager-baseline.json --display-id <id> --runs 3` on an unlocked, visible desktop (`benchmarks/README.md`). Paste the medians of `scroll_p95_ms`, `peak_rss_mib` and `query_ms` here. Without a visible desktop: mark this step pending for the user, with these commands, to be run on bac6628. — deviated: run after Tasks 1–3 were committed, from a detached worktree at 6ef2904 (release binary built there, passed with `--binary`), `--display-id macos-main-display`. Medians: `scroll_p95_ms` 16.956, `peak_rss_mib` 182.234, `query_ms` 1622.606; exit 0.
- [x] **RED: n/a — measurement only, checked by building and running the example.** Create `crates/db-wire/examples/export_throughput.rs`:

```rust
//! Export throughput over an in-memory result large enough to spill to disk (P2-03
//! before/after measurement). Run with:
//! `cargo run --release -p db-wire --example export_throughput`
use std::io::{self, Write};
use std::time::Instant;

use anyhow::{Result, ensure};
use db_wire::DbDriverKind;
use db_wire::export::{export_to_csv_rows, export_to_sql_inserts_for_target};
use db_wire::sql::SqlDialect;
use mem_engine::{ColumnMeta, DataType, QueryResultPager};
use serde_json::json;

const ROWS: u64 = 200_000;
const COLUMNS: usize = 20;
const RUNS: usize = 5;
const SQL_BATCH: usize = 100;

/// Counts written bytes, so the export is not optimized away and its size is checked
struct CountingSink(u64);

impl Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Same cell shape as the desktop benchmark: 36-byte text, NULL every 17 cells.
/// About 150 MB of cells, so most pages are spilled under the 64 MiB default budget.
fn pager() -> Result<QueryResultPager> {
    let columns: Vec<ColumnMeta> = (0..COLUMNS)
        .map(|c| ColumnMeta::new(format!("c{c}"), DataType::Text))
        .collect();
    let pager = QueryResultPager::new(columns)?;
    for row in 0..ROWS {
        let cells: Vec<Option<String>> = (0..COLUMNS)
            .map(|c| {
                (!(row as usize + c).is_multiple_of(17))
                    .then(|| format!("{row:08}-{c:02}-abcdefghijklmnopqrstuvwx"))
            })
            .collect();
        pager.append_row(cells)?;
    }
    Ok(pager)
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

/// Median milliseconds over `RUNS` exports, and the bytes one export writes
fn measure(mut export: impl FnMut(&mut CountingSink) -> Result<u64>) -> Result<(f64, u64)> {
    let mut samples = Vec::with_capacity(RUNS);
    let mut bytes = 0;
    for _ in 0..RUNS {
        let mut sink = CountingSink(0);
        let start = Instant::now();
        let rows = export(&mut sink)?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        ensure!(rows == ROWS, "exported {rows} of {ROWS} rows");
        bytes = sink.0;
    }
    Ok((median(samples), bytes))
}

fn main() -> Result<()> {
    let pager = pager()?;
    let dialect = SqlDialect(DbDriverKind::Postgres);
    let target = dialect.quote_ident("t");
    let (csv_ms, csv_bytes) = measure(|sink| export_to_csv_rows(&pager, sink, ROWS))?;
    let (sql_ms, sql_bytes) = measure(|sink| {
        export_to_sql_inserts_for_target(&target, dialect, &pager, sink, SQL_BATCH, ROWS)
    })?;
    println!(
        "{}",
        json!({
            "rows": ROWS,
            "columns": COLUMNS,
            "runs": RUNS,
            "csv_ms": csv_ms,
            "csv_bytes": csv_bytes,
            "sql_ms": sql_ms,
            "sql_bytes": sql_bytes,
        })
    );
    Ok(())
}
```

- [x] **Run the baseline (before Task 2):** `cargo run --release -p db-wire --example export_throughput`, twice, on the unchanged code. Paste both JSON lines into this step as "Baseline". Expect `csv_bytes` and `sql_bytes` to be equal across runs.
  Baseline (rows 200000, columns 20, runs 5):
  `{"csv_ms":163.6,"csv_bytes":139529522,"sql_ms":460.1,"sql_bytes":153108038}`
  `{"csv_ms":158.1,"csv_bytes":139529522,"sql_ms":467.9,"sql_bytes":153108038}`
- [x] `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings` is clean.
- [x] **Ready to commit:** `crates/db-wire/examples/export_throughput.rs` — "test(db-wire): add an export throughput example"

### Task 2: Export cells without copying them
**Type:** refactor (performance) · **Test level:** unit
**Files:**
- Modify `crates/db-wire/src/export.rs` (lines 35-37 and 117-122; test module from line 138)

**Interfaces:**
- Consumes: `QueryResultPager::with_cell<F, R>(&self, u64, usize, F) -> Option<R>` where `F: FnOnce(&[u8]) -> R` (`pager.rs:214`); `QueryResultPager::with_max_resident_pages(self, usize) -> Self`
- Produces: no signature changes

- [x] **RED: n/a — behavior-preserving**, covered by the existing tests `csv_quotes_headers_and_multiline_values_and_limits_rows`, `sql_batches_quote_identifiers_preserve_null_and_limit_rows`, `sqlite_sql_export_round_trips_text_and_nulls`, `export_propagates_writer_failures`, `test_export_to_csv`, `test_export_to_sql`, plus the characterization test below.

- [x] **Characterization test.** Add to `mod tests` in `crates/db-wire/src/export.rs`:

```rust
    #[test]
    fn export_keeps_invalid_utf8_null_empty_and_spilled_cells() {
        let pager = QueryResultPager::new(vec![ColumnMeta::new("v", DataType::Bytea)])
            .unwrap()
            .with_max_resident_pages(2);
        pager.append_row([Some(&b"\xff\xfe"[..])]).unwrap();
        pager.append_row([None::<&[u8]>]).unwrap();
        pager.append_row([Some(&b""[..])]).unwrap();
        // 300 KiB of later rows seal about five pages, so page 0 is spilled and read back
        let filler = vec![b'x'; 1024];
        for _ in 0..300 {
            pager.append_row([Some(filler.as_slice())]).unwrap();
        }

        // CSV writes the raw bytes; NULL and empty both become an empty field
        let mut csv = Vec::new();
        assert_eq!(export_to_csv_rows(&pager, &mut csv, 3).unwrap(), 3);
        assert_eq!(csv, b"v\n\xff\xfe\n\n\n");

        // SQL turns invalid UTF-8 into U+FFFD and keeps NULL apart from ''
        let dialect = SqlDialect(DbDriverKind::Postgres);
        let mut sql = Vec::new();
        let target = dialect.quote_ident("t");
        assert_eq!(
            export_to_sql_inserts_for_target(&target, dialect, &pager, &mut sql, 1, 3).unwrap(),
            3
        );
        assert_eq!(
            String::from_utf8(sql).unwrap(),
            "INSERT INTO \"t\" (\"v\") VALUES\n  ('\u{FFFD}\u{FFFD}');\n\
             INSERT INTO \"t\" (\"v\") VALUES\n  (NULL);\n\
             INSERT INTO \"t\" (\"v\") VALUES\n  ('');\n"
        );

        // The whole export still ends with the last row (on the active page)
        let mut tail = Vec::new();
        export_to_csv_rows(&pager, &mut tail, pager.total_rows()).unwrap();
        assert!(tail.ends_with(&[filler.as_slice(), &b"\n"[..]].concat()));
    }
```

- [x] **Run, expect PASS on the unchanged code:** `cargo test -p db-wire --lib export` (all export tests, including the new one). A failure here is a bug in today's code: report it and route it to `bugfix-strict`. Do not change the code under this task to fix it.
- [x] **Change.** In `export_to_csv_rows`, replace

```rust
            if let Some(cell) = pager.get_cell(r, c) {
                write_csv_field(writer, &cell)?;
            }
```

with

```rust
            // Borrow the page's bytes instead of copying each cell
            if let Some(written) = pager.with_cell(r, c, |cell| write_csv_field(writer, cell)) {
                written?;
            }
```

In `export_to_sql_inserts_for_target`, replace

```rust
            if let Some(cell) = pager.get_cell(r, c) {
                let s = String::from_utf8_lossy(&cell);
                write!(writer, "{}", dialect.literal(Some(&s)))?;
            } else {
                writer.write_all(b"NULL")?;
            }
```

with

```rust
            let literal = pager.with_cell(r, c, |cell| {
                write!(
                    writer,
                    "{}",
                    dialect.literal(Some(&String::from_utf8_lossy(cell)))
                )
            });
            match literal {
                Some(written) => written?,
                None => writer.write_all(b"NULL")?,
            }
```

- [x] **Run, expect PASS:** `cargo test -p db-wire --lib export`; `cargo test -p db-wire --test workflow_test` (live-database cases skip when `FASTDB_TEST_*` is unset; the SQLite cases run).
- [x] **Measure after:** `cargo run --release -p db-wire --example export_throughput`, twice. Paste both JSON lines here as "After". `csv_bytes` and `sql_bytes` must equal the baseline. Apply Technical Default 7.
  After (rows 200000, columns 20, runs 5); bytes equal the baseline, faster in both runs, so Technical Default 7 did not trigger:
  `{"csv_ms":132.8,"csv_bytes":139529522,"sql_ms":413.5,"sql_bytes":153108038}`
  `{"csv_ms":147.5,"csv_bytes":139529522,"sql_ms":417.9,"sql_bytes":153108038}`
  Audit re-run (after Task 3): `{"csv_ms":141.1,"csv_bytes":139529522,"sql_ms":424.0,"sql_bytes":153108038}`
- [x] `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`.
- [x] **Ready to commit:** `crates/db-wire/src/export.rs` — "perf(db-wire): export result cells without copying them"

### Task 3: Grid cell text without an intermediate copy
**Type:** refactor (performance) · **Test level:** unit
**Files:**
- Modify `crates/ui-grid/src/grid_element.rs:93-97`
- Modify `crates/ui-grid/src/grid_element/tests.rs` (append a test at the end of the file)

**Interfaces:**
- Consumes: `QueryResultPager::with_cell` (as in Task 2); `Changeset::{new, set_cell, insert_row_at}` (`crates/ui-grid/src/changeset.rs:45,66,119`)
- Produces: no signature changes

- [x] **RED: n/a — behavior-preserving**, covered by the existing `test_selection_text_copies_cell_or_range` (`grid_element/tests.rs:35`), `test_staged_rows_and_edits_are_shown` (`grid_element/tests.rs:105`) and the characterization test below.

- [x] **Characterization test.** Append to `crates/ui-grid/src/grid_element/tests.rs`:

```rust
#[test]
fn resolve_cell_reads_fetched_staged_and_new_values() {
    use super::resolve_cell;
    use crate::Changeset;
    use mem_engine::{ColumnMeta, DataType, QueryResultPager};

    let pager = QueryResultPager::new(vec![
        ColumnMeta::new("a", DataType::Text),
        ColumnMeta::new("b", DataType::Text),
    ])
    .unwrap()
    .with_max_resident_pages(2);
    pager.append_row([Some(&b"\xff ok"[..]), None]).unwrap();
    pager.append_row([Some(&b""[..]), Some(&b"x"[..])]).unwrap();
    // 300 KiB of later rows seal about five pages, so page 0 is read back from spill
    let filler = vec![b'y'; 1024];
    for _ in 0..300 {
        pager.append_row([Some(filler.as_slice()), None]).unwrap();
    }
    let mut changeset = Changeset::new();
    // Staged SQL NULL over fetched row 1, column b ("x")
    changeset.set_cell(1, 1, Some(b"x".to_vec()), None);
    // A new row at grid position 0 shifts fetched row f to grid row f + 1
    changeset.insert_row_at(0, vec![Some("new".into()), None]);

    assert_eq!(resolve_cell(&pager, &changeset, 0, 0), Some("new".into()));
    assert_eq!(resolve_cell(&pager, &changeset, 0, 1), None);
    assert_eq!(
        resolve_cell(&pager, &changeset, 1, 0),
        Some("\u{FFFD} ok".into())
    );
    assert_eq!(resolve_cell(&pager, &changeset, 1, 1), None);
    assert_eq!(resolve_cell(&pager, &changeset, 2, 0), Some(String::new()));
    assert_eq!(resolve_cell(&pager, &changeset, 2, 1), None);
    assert_eq!(
        resolve_cell(&pager, &changeset, 301, 0),
        Some("y".repeat(1024))
    );
    // Past the last fetched row
    assert_eq!(resolve_cell(&pager, &changeset, 303, 0), None);
}
```

- [x] **Run, expect PASS on the unchanged code:** `cargo test -p ui-grid resolve_cell_reads`. A failure is a bug in today's code: report it and route it to `bugfix-strict`.
- [x] **Change.** In `resolve_cell` (`grid_element.rs`), replace

```rust
            None => pager
                .get_cell(f, col)
                .map(|b| String::from_utf8_lossy(&b).into_owned()),
```

with

```rust
            // GPUI needs an owned String; build it from the page's bytes without first
            // copying them into a Vec
            None => pager.with_cell(f, col, |b| String::from_utf8_lossy(b).into_owned()),
```

- [x] **Run, expect PASS:** `cargo test -p ui-grid`; `cargo test -p fastdb-app` (the grid's callers in the app). — `fastdb-app` 455 passed outside the sandbox; in the sandbox two updater tests fail on macOS SCDynamicStore access (sandbox-only, verified).
- [x] **Desktop scroll candidate (P2-03 alone):** rebuild the release app, then `cargo xtask benchmark --output benchmarks/results/pager-p2-03.json --display-id <id> --runs 3 --baseline benchmarks/results/pager-baseline.json`. Paste the medians and the exit code here (0 pass, 1 regression). Pending for the user without a visible desktop, as in Task 1. — Binary built at f14cf7f (release artifacts of the changed crates cleaned first, since the shared target dir had reused the worktree's build). Medians: `scroll_p95_ms` 16.832, `peak_rss_mib` 181.328, `query_ms` 1558.093; exit 0.
- [x] `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings`.
- [x] **Ready to commit:** `crates/ui-grid/src/grid_element.rs crates/ui-grid/src/grid_element/tests.rs` — "perf(ui-grid): build cell text from page bytes without a copy"

### Task 4: Bound resident page memory by bytes
**Type:** feature (observable: memory bound and eviction) · **Test level:** unit (spill to the real file system through `DiskSpiller`)
**Files:**
- Modify `crates/mem-engine/src/slotted_page.rs` (add `heap_bytes` after `with_capacity`, lines 17-25; add a test to `mod tests`)
- Modify `crates/mem-engine/src/pager.rs` (whole file, 286 lines)
- Modify `crates/mem-engine/src/spiller.rs` (add the test-only method `fail_writes_for_test` after `new`, lines 26-46)

**Interfaces:**
- Consumes: `lru::LruCache::{unbounded, put, get, peek_lru, pop_lru, promote, len}`; `DiskSpiller::{new, is_page_spilled, spill_page, spilled_page_count}`
- Produces: `SlottedPage::heap_bytes(&self) -> usize`; `pub const DEFAULT_MAX_RESIDENT_BYTES: usize`; `QueryResultPager::with_max_resident_bytes(self, usize) -> Self`; `QueryResultPager::resident_bytes(&self) -> usize`; private `struct ResidentCache { pages: LruCache<u32, Arc<SlottedPage>>, bytes: usize }`; private `fn evict_over_budget(&self, &mut ResidentCache, keep: Option<u32>) -> bool` (false: a spill failed while still over budget); private `fn insert_sealed_page(&self, u32, Arc<SlottedPage>) -> bool` (no longer returns `Result`); `#[cfg(test)] pub(crate) fn DiskSpiller::fail_writes_for_test(&mut self) -> Result<()>`

- [x] **RED: write the failing tests.** Add to `mod tests` in `crates/mem-engine/src/slotted_page.rs`:

```rust
    #[test]
    fn heap_bytes_counts_buffer_capacity_including_oversized_rows() {
        let mut page = SlottedPage::with_capacity(0, 1);
        assert!(page.heap_bytes() >= PAGE_SIZE + 512 * 4);
        let big = vec![7u8; 100 * 1024];
        assert!(page.try_append_row([Some(big.as_slice())]));
        assert!(page.heap_bytes() >= big.len());
    }
```

Add to `mod tests` in `crates/mem-engine/src/pager.rs`:

```rust
    use crate::slotted_page::PAGE_SIZE;

    /// Larger than one 64 KiB page, so each such row gets a page of its own
    const BIG: usize = 100 * 1024;

    fn big_row(i: u8) -> Vec<u8> {
        vec![i; BIG]
    }

    /// Here a cached oversized page (~130 KiB) plus the active page fit the 256 KiB
    /// budget, so the allowance is never needed and the bound must hold strictly
    fn assert_within_budget(pager: &QueryResultPager, budget: usize, context: &str) {
        let cached = pager.cache.lock().pages.len();
        let resident = pager.resident_bytes();
        assert!(
            resident <= budget,
            "{context}: {resident} resident bytes in {cached} cached pages, budget {budget}"
        );
    }

    #[test]
    fn newest_page_stays_cached_when_it_alone_exceeds_the_budget() {
        // A reloaded one-row page of 100 KiB holds about 100 KiB, more than the whole
        // 64 KiB budget on its own
        let budget = PAGE_SIZE;
        let pager = QueryResultPager::new(vec![ColumnMeta::new("blob", DataType::Bytea)])
            .unwrap()
            .with_max_resident_bytes(budget);
        for i in 0..3u8 {
            pager.append_row([Some(big_row(i))]).unwrap();
        }
        assert!(pager.spiller.lock().is_page_spilled(0));
        assert_eq!(pager.cache.lock().pages.len(), 0);

        let first = pager.get_page(0).unwrap();
        assert!(first.heap_bytes() > budget, "the page alone exceeds the budget");
        assert!(pager.resident_bytes() > budget, "the allowance applies here");
        assert_eq!(pager.cache.lock().pages.len(), 1);
        let second = pager.get_page(0).unwrap();
        assert!(
            Arc::ptr_eq(&first, &second),
            "the oversized page must stay cached, not be reloaded on each access"
        );
        assert_eq!(pager.get_cell(0, 0).unwrap(), big_row(0));
    }

    #[test]
    fn failed_spill_stops_the_stream_and_keeps_stored_rows_readable() {
        let budget = 2 * PAGE_SIZE;
        let pager = QueryResultPager::new(vec![ColumnMeta::new("blob", DataType::Bytea)])
            .unwrap()
            .with_max_resident_bytes(budget);
        pager.spiller.lock().fail_writes_for_test().unwrap();
        pager.append_row([Some(big_row(0))]).unwrap();
        // Row 1 is stored before its page grows; the failed spill is only logged
        pager.append_row([Some(big_row(1))]).unwrap();
        // Row 2 needs a rollover while memory cannot be freed: refused before storing
        let error = pager.append_row([Some(big_row(2))]).unwrap_err();
        assert!(
            error.to_string().contains("Cannot spill result pages"),
            "{error:#}"
        );
        assert_eq!(pager.total_rows(), 2);
        assert_eq!(pager.spiller.lock().spilled_page_count(), 0);
        // Stored rows stay readable, and the refusal left the pager consistent
        assert_eq!(pager.get_cell(0, 0).unwrap(), big_row(0));
        assert_eq!(pager.get_cell(1, 0).unwrap(), big_row(1));
        assert_eq!(pager.get_cell(2, 0), None);
        // A retry stores at most one more row (into the empty active page) before the
        // next rollover refuses again, so memory stays bounded
        pager.append_row([Some(big_row(3))]).unwrap();
        assert!(pager.append_row([Some(big_row(4))]).is_err());
        assert_eq!(pager.total_rows(), 3);
        assert_eq!(pager.get_cell(2, 0).unwrap(), big_row(3));
    }

    #[test]
    fn failed_spill_does_not_block_evicting_spilled_pages_on_reload() {
        let budget = 4 * PAGE_SIZE;
        let pager = QueryResultPager::new(vec![ColumnMeta::new("blob", DataType::Bytea)])
            .unwrap()
            .with_max_resident_bytes(budget);
        for i in 0..6u8 {
            pager.append_row([Some(big_row(i))]).unwrap();
        }
        // Writes fail from now on: page 5, sealed next, can never be spilled
        pager.spiller.lock().fail_writes_for_test().unwrap();
        pager.append_row([Some(big_row(6))]).unwrap();
        // Scrolling back over spilled rows must still evict the clean reloaded pages
        // instead of stopping at the page that cannot be spilled
        for round in 0..3 {
            for i in 0..5u8 {
                assert_eq!(pager.get_cell(u64::from(i), 0).unwrap(), big_row(i));
                let cached = pager.cache.lock().pages.len();
                assert!(cached <= 2, "round {round}, row {i}: {cached} cached pages");
            }
        }
    }

    #[test]
    fn oversized_rows_stay_within_the_resident_byte_budget() {
        let budget = 4 * PAGE_SIZE;
        let pager = QueryResultPager::new(vec![
            ColumnMeta::new("blob", DataType::Bytea),
            ColumnMeta::new("id", DataType::Int8),
        ])
        .unwrap()
        .with_max_resident_bytes(budget);
        for i in 0..12u8 {
            pager
                .append_row([Some(big_row(i)), Some(i.to_string().into_bytes())])
                .unwrap();
            assert_within_budget(&pager, budget, &format!("after appending row {i}"));
        }
        // 11 sealed one-row pages; at most the newest stays cached next to the active page
        assert!(pager.spiller.lock().spilled_page_count() >= 9);

        // Byte-for-byte readback across spilled, reloaded and active pages
        for i in 0..12u8 {
            assert_eq!(pager.get_cell(u64::from(i), 0).unwrap(), big_row(i));
            assert_eq!(
                pager.get_cell(u64::from(i), 1).unwrap(),
                i.to_string().into_bytes()
            );
            assert_within_budget(&pager, budget, &format!("after reading row {i}"));
        }
    }

    #[test]
    fn active_page_counts_toward_the_budget() {
        let budget = 3 * PAGE_SIZE;
        let pager = QueryResultPager::new(vec![
            ColumnMeta::new("id", DataType::Int8),
            ColumnMeta::new("name", DataType::Text),
        ])
        .unwrap()
        .with_max_resident_bytes(budget);
        for i in 0..5_000u64 {
            pager
                .append_row([
                    Some(i.to_string().into_bytes()),
                    Some(format!("user_{i:06}").into_bytes()),
                ])
                .unwrap();
            // Small pages never need the one-page allowance
            assert!(pager.resident_bytes() <= budget, "row {i}");
        }
        assert_eq!(pager.get_cell(0, 1).unwrap(), b"user_000000");
        assert_eq!(pager.get_cell(4_999, 1).unwrap(), b"user_004999");
        assert!(pager.resident_bytes() <= budget);
    }

    #[test]
    fn page_count_budget_converts_to_bytes() {
        let columns = || vec![ColumnMeta::new("id", DataType::Int8)];
        let pager = QueryResultPager::new(columns()).unwrap();
        assert_eq!(pager.max_resident_bytes, DEFAULT_MAX_RESIDENT_BYTES);
        assert_eq!(DEFAULT_MAX_RESIDENT_BYTES, 64 * 1024 * 1024);
        let pager = QueryResultPager::new(columns())
            .unwrap()
            .with_max_resident_pages(3);
        assert_eq!(pager.max_resident_bytes, 3 * PAGE_SIZE);
        // The old two-page minimum still applies
        let pager = QueryResultPager::new(columns())
            .unwrap()
            .with_max_resident_pages(1);
        assert_eq!(pager.max_resident_bytes, 2 * PAGE_SIZE);
    }
```

- [x] **Run, expect FAIL:** `cargo test -p mem-engine` fails to compile: no method `heap_bytes` on `SlottedPage`, no method `with_max_resident_bytes` / `resident_bytes`, no field `max_resident_bytes` or `pages`, no method `DiskSpiller::fail_writes_for_test`, and no constant `DEFAULT_MAX_RESIDENT_BYTES`.
- [x] **GREEN: implement.** In `crates/mem-engine/src/slotted_page.rs`, add after `with_capacity`:

```rust
    /// Heap bytes this page holds: its payload and row-offset buffers, by capacity
    pub fn heap_bytes(&self) -> usize {
        self.payload.capacity() + self.row_offsets.capacity() * std::mem::size_of::<u32>()
    }
```

In `crates/mem-engine/src/pager.rs`:
1. Change the imports to:

```rust
use anyhow::{Result, bail};
use lru::LruCache;
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::slotted_page::{PAGE_SIZE, SlottedPage};
use crate::spiller::DiskSpiller;
use crate::types::ColumnMeta;
```

2. Replace the `DEFAULT_MAX_RESIDENT_PAGES` line with:

```rust
pub const DEFAULT_MAX_RESIDENT_PAGES: usize = 1024;
/// Default budget for the pager's cached and active pages: 1,024 x 64 KiB = 64 MiB
pub const DEFAULT_MAX_RESIDENT_BYTES: usize = DEFAULT_MAX_RESIDENT_PAGES * PAGE_SIZE;

/// Sealed pages kept in memory, least recently used first out, and their heap bytes
struct ResidentCache {
    pages: LruCache<u32, Arc<SlottedPage>>,
    bytes: usize,
}

impl ResidentCache {
    /// Caches `page` as the most recently used page and counts its bytes
    fn put(&mut self, page_id: u32, page: Arc<SlottedPage>) {
        self.bytes += page.heap_bytes();
        if let Some(replaced) = self.pages.put(page_id, page) {
            self.bytes -= replaced.heap_bytes();
        }
    }
}
```

3. In `struct QueryResultPager`, replace `max_resident_pages: usize,` and the `cache` field with:

```rust
    /// Budget for cached plus active page heap bytes (see `evict_over_budget`)
    max_resident_bytes: usize,
    /// LRU cache of sealed pages, with their byte count
    cache: Mutex<ResidentCache>,
    /// Heap bytes of the active page, readable without its lock
    active_bytes: AtomicUsize,
```

4. Replace `new` and `with_max_resident_pages` with:

```rust
    pub fn new(columns: Vec<ColumnMeta>) -> Result<Self> {
        let num_cols = columns.len() as u16;
        let spiller = DiskSpiller::new()?;
        let active_page = Arc::new(SlottedPage::with_capacity(0, num_cols));

        Ok(Self {
            columns,
            query_edit_origin: None,
            num_cols,
            total_rows: AtomicU64::new(0),
            max_resident_bytes: DEFAULT_MAX_RESIDENT_BYTES,
            cache: Mutex::new(ResidentCache {
                pages: LruCache::unbounded(),
                bytes: 0,
            }),
            active_bytes: AtomicUsize::new(active_page.heap_bytes()),
            spiller: Mutex::new(spiller),
            active_page: Mutex::new(active_page),
            page_row_starts: RwLock::new(vec![0]),
        })
    }

    /// Budget of `max` 64 KiB pages (at least two), the active page included
    pub fn with_max_resident_pages(self, max: usize) -> Self {
        self.with_max_resident_bytes(max.max(2) * PAGE_SIZE)
    }

    /// Budget for the heap bytes of the cached pages plus the active page
    pub fn with_max_resident_bytes(mut self, max: usize) -> Self {
        self.max_resident_bytes = max;
        self
    }

    /// Heap bytes of the pages this pager holds in memory: cached and active
    pub fn resident_bytes(&self) -> usize {
        self.cache.lock().bytes + self.active_bytes.load(Ordering::Acquire)
    }
```

5. Replace `append_row` and `insert_sealed_page` with:

```rust
    pub fn append_row<I, C>(&self, cells: I) -> Result<(u64, bool)>
    where
        I: IntoIterator<Item = Option<C>>,
        C: AsRef<[u8]>,
    {
        let cells_vec: Vec<Option<C>> = cells.into_iter().collect();
        let mut active = self.active_page.lock();
        let mut rollover = false;

        let row_slices: Vec<Option<&[u8]>> = cells_vec
            .iter()
            .map(|c| c.as_ref().map(|b| b.as_ref()))
            .collect();
        if !Arc::make_mut(&mut *active).try_append_row(row_slices.iter().copied()) {
            // Active page is full. Seal it and start a new page.
            rollover = true;
            let current_id = active.page_id;
            let sealed_page = std::mem::replace(
                &mut *active,
                Arc::new(SlottedPage::with_capacity(current_id + 1, self.num_cols)),
            );
            self.active_bytes
                .store(active.heap_bytes(), Ordering::Release);

            // Register the new page first, so a refusal below leaves the pager consistent:
            // an empty active page whose start is known
            let current_total = self.total_rows.load(Ordering::Relaxed);
            self.page_row_starts.write().push(current_total);

            if !self.insert_sealed_page(current_id, sealed_page) {
                // Keep memory bounded: end the stream instead of caching every later page
                bail!(
                    "Cannot spill result pages to disk, so the result stops at {current_total} rows"
                );
            }

            // Now append into the new active page
            let ok = Arc::make_mut(&mut *active).try_append_row(row_slices);
            if !ok {
                bail!("Row is larger than maximum page capacity (64KB)");
            }
        }

        let new_total = self.total_rows.fetch_add(1, Ordering::Release) + 1;
        // A first oversized row or a larger row-offset buffer grows the active page
        let active_bytes = active.heap_bytes();
        if active_bytes > self.active_bytes.swap(active_bytes, Ordering::AcqRel) {
            // The row is already stored: a failed spill is logged here, and the next
            // rollover refuses further rows
            self.evict_over_budget(&mut self.cache.lock(), None);
        }
        Ok((new_total, rollover))
    }

    /// Caches a sealed page; false when the pages cannot be brought within the budget
    fn insert_sealed_page(&self, page_id: u32, page: Arc<SlottedPage>) -> bool {
        let mut cache = self.cache.lock();
        cache.put(page_id, page);
        self.evict_over_budget(&mut cache, Some(page_id))
    }

    /// Spills least recently used pages until the cached and active pages fit the byte
    /// budget. `keep` (the page just cached) is never evicted, even when it alone exceeds
    /// the budget, so a reader of an oversized row does not reload it on every access.
    /// A page is spilled before it leaves the cache, so a failed spill loses nothing.
    /// Returns false when a spill failed while still over budget: that page stays cached,
    /// moved to most recently used so later rounds evict already-spilled pages first.
    fn evict_over_budget(&self, cache: &mut ResidentCache, keep: Option<u32>) -> bool {
        let active_bytes = self.active_bytes.load(Ordering::Acquire);
        while cache.bytes + active_bytes > self.max_resident_bytes {
            let Some((lru_id, lru_page)) = cache
                .pages
                .peek_lru()
                .map(|(id, page)| (*id, Arc::clone(page)))
            else {
                break;
            };
            if Some(lru_id) == keep {
                break;
            }
            {
                let mut spiller = self.spiller.lock();
                if !spiller.is_page_spilled(lru_id)
                    && let Err(error) = spiller.spill_page(&lru_page)
                {
                    tracing::warn!(
                        "Keeping result page {lru_id} in memory; spilling it failed: {error:#}"
                    );
                    cache.pages.promote(&lru_id);
                    return false;
                }
            }
            cache.pages.pop_lru();
            cache.bytes -= lru_page.heap_bytes();
        }
        true
    }
```

6. In `get_page`, replace step 2's `if let Some(page) = cache.get(&page_id)` with `if let Some(page) = cache.pages.get(&page_id)`. Replace the block after `let arc_page = Arc::new(page);` (the `// Put back into LRU cache` block) with:

```rust
        // Put back into the LRU cache, then restore the byte budget. A failed spill is
        // logged; the reader still gets its page.
        {
            let mut cache = self.cache.lock();
            cache.put(page_id, Arc::clone(&arc_page));
            self.evict_over_budget(&mut cache, Some(page_id));
        }
```

7. In `crates/mem-engine/src/spiller.rs`, add after `new`:

```rust
    /// Reopens the spill file read-only so later writes fail while already spilled pages
    /// stay readable, for testing how the pager handles a full or unwritable spill directory
    #[cfg(test)]
    pub(crate) fn fail_writes_for_test(&mut self) -> Result<()> {
        self.file = OpenOptions::new().read(true).open(&self.file_path)?;
        Ok(())
    }
```

8. Update the comment in `test_pager_spill_and_random_access` from "Use a tiny cache size of 3 pages" to "Use a tiny budget of 3 pages (active page included)".

- [x] **Run, expect PASS:** `cargo test -p mem-engine`: the six new pager tests, the new page test, the existing `test_active_page_reads_share_one_allocation`, `test_pager_spill_and_random_access`, page and spiller tests, and `tests/load_test.rs` (`with_max_resident_pages(128)`). Then `cargo test -p db-wire --lib` and `cargo test -p ui-grid` (including `search.rs`'s `with_max_resident_pages(2)` pager), since both build and read pagers.
- [x] **Mutation check (proves the new branches are tested):** temporarily delete the `if Some(lru_id) == keep { break; }` lines → `newest_page_stays_cached_when_it_alone_exceeds_the_budget` fails. Restore them, then temporarily delete the growth `if active_bytes > ... { evict_over_budget(...) }` block in `append_row` → `oversized_rows_stay_within_the_resident_byte_budget` fails. Restore it, then temporarily ignore `insert_sealed_page`'s result in the rollover path (no `bail!`) → `failed_spill_stops_the_stream_and_keeps_stored_rows_readable` fails. Restore it, then temporarily delete `cache.pages.promote(&lru_id);` → `failed_spill_does_not_block_evicting_spilled_pages_on_reload` fails. Restore the code and record the four failing test names here. — deviated (test names only): mutations 1, 3 and 4 fail the named tests. Mutation 2, deleting the whole block, also deletes the `active_bytes` update, so `resident_bytes()` undercounts and `oversized_rows_stay_within_the_resident_byte_budget` still passes; the mutation is caught by `newest_page_stays_cached_when_it_alone_exceeds_the_budget` and `failed_spill_does_not_block_evicting_spilled_pages_on_reload`. Removing only the eviction (keeping the byte update) fails `oversized_rows_stay_within_the_resident_byte_budget`. Every mutation is caught.
- [x] `cargo fmt --all`; `cargo clippy --workspace --all-targets -- -D warnings` (`std::num::NonZeroUsize` is no longer imported; clippy must report no unused import).
- [x] **Ready to commit:** `crates/mem-engine/src/slotted_page.rs crates/mem-engine/src/pager.rs crates/mem-engine/src/spiller.rs` — "fix(mem-engine): bound resident result pages by bytes, active page included"

### Task 5: Verification & Docs
**Type:** docs · **Test level:** full suite + measurement
**Files:**
- Modify `docs/development/architecture.md:17` and `:57`
- Modify `benchmarks/README.md:66`
- Modify `docs/plans/2026-11-03-codebase-architecture-improvements.md:214,216` (tick P2-03 and P2-05, with a pointer to this plan)

- [x] **RED: n/a — no executable behavior, checked by a stated diff review:** the numbers in the docs match `DEFAULT_MAX_RESIDENT_BYTES` and Technical Default 2.
- [x] **Docs.**
  - `docs/development/architecture.md:17`: change `LRU cache, 1,024 × 64 KB pages` to `LRU cache, 64 MiB page budget`.
  - `docs/development/architecture.md:57`: replace the sentence with "An LRU cache keeps cached and active pages within a 64 MiB byte budget (1,024 × 64 KiB pages). A row larger than 64 KiB gets a page of its own; the most recently loaded page may stay even when it alone exceeds the budget. Evicted pages are LZ4-compressed into a temporary spill file and paged back in on demand."
  - `benchmarks/README.md:66`: change `default 1,024-page cache` to `default 64 MiB resident page budget`.
  - Architecture plan lines 214 and 216: change `- [ ]` to `- [x]` and append " Done in [pager copies and resident bytes](2026-12-18-pager-copies-and-resident-bytes.md)."
  - Architecture plan, directly after the P2-05 line (216), add one unchecked follow-up bullet: "- [ ] **P2-03/P2-05 follow-ups.** Same `with_cell` swap for the grid selection copy (`ui-grid/src/selection.rs`), the full-export SQL path (`db-wire/src/transfer/export.rs`), and the JSON and Markdown/HTML exports (`app/src/workspace/export/json.rs`, `markup.rs`); row-wise page access in export loops; bound the spill file's growth on disk."
- [ ] **Final gate (project and global CLAUDE.md):** Merged as `dc421db` (#44). The interactive app launch in step 4 is still pending.
  1. Read the full diff with untracked files. Nothing unrelated, no debug output, TODOs, commented-out code or secrets. The docs edits from `docs/menu-status-bar-followups` must not be in this branch.
  2. Run and quote `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build`.
  3. CI runs `cargo test --workspace` on macOS and Ubuntu, so the new unit tests run in CI. The example is built by `cargo clippy --all-targets`, but CI does not run it; say so in the PR.
  4. Run the app (`cargo run -p fastdb-app`): it starts, and a SQLite query on the sample connection shows rows. If the GUI cannot be reached, report this step as pending.
  5. Benchmark (P2-05 effect): `cargo build --locked --release -p fastdb-app`, then `cargo xtask benchmark --output benchmarks/results/pager-p2-05.json --display-id <id> --runs 3 --baseline benchmarks/results/pager-baseline.json` on an unlocked, visible desktop (`benchmarks/README.md`). Report the medians of `peak_rss_mib`, `scroll_p95_ms` and `query_ms` and the exit code (0 pass, 1 regression against the absolute and relative limits in `benchmarks/thresholds.json`). Without a visible desktop, report it as pending for the user with the exact commands (`benchmarks/results/` is git-ignored, `.gitignore:13`).
  6. Self-review per the global CLAUDE.md, "Before reporting done", step 3. Then run `code-review-strict` (non-trivial change) and address its findings.
  7. Clean up temporary build/debug artifacts. Keep the runnable binary.
  QA (2026-12-18, sonnet): 1 export bytes unchanged PASS; 2 grid cell text PASS; 3 byte budget PASS; 4 failed spill stops the stream (pager.rs:152 → stream.rs:84-86) PASS; 5 desktop benchmark check PASS (report SHA matches target/release/fastdb). Interactive app launch NOT RUNNABLE (sandbox blocks `open`, no computer-use tool); end-to-end evidence is the benchmark run of the release app (1M rows with spill, scrolling).
  Review 1 (code-review-strict, opus): Approved, 0 Critical / 0 Important, 5 Minor. User (chat, 2026-12-18): fix Minor 1 (P2-03 "Done" wording), 2 (refusal error carries the spill cause), 4 (test for ResidentCache::put replace branch), 5 (saturating budget multiplication); keep Minor 3 (stop on first failed spill) as a follow-up. Review fix 1: BASE f14cf7f, report .sdd/review-fix-1-report.md.
  P2-05 benchmark (final gate step 5, binary at f14cf7f + Task 4, before review fix 1): medians `peak_rss_mib` 178.984, `scroll_p95_ms` 17.137, `query_ms` 1569.091; exit 0 against pager-baseline.json. Not re-run after review fix 1 (error path and saturating multiplication only). Final gate step 4 (interactive app launch): NOT RUNNABLE in this session (no GUI tool); the benchmark ran the release app end to end.
  Review fix 1 supersedes Task 4's Interfaces and Technical Default 6 on one point: `evict_over_budget` and `insert_sealed_page` return `Result<()>` (Err = the spill error) instead of `bool`, and the rollover refusal attaches that cause with `with_context`.
  Review 2 (code-review-strict, opus): Approved, 0 Critical / 0 Important, 6 Minor (two of them plan notes, recorded above).
- [x] **Ready to commit:** `docs/development/architecture.md benchmarks/README.md docs/plans/2026-11-03-codebase-architecture-improvements.md` — "docs: describe the pager's resident byte budget"
