# Pager Row Buffers and Row-Wise Reads Implementation Plan
> **For agentic workers:** REQUIRED SUB-SKILL: subagent-driven-strict or executing-plans-strict. Tasks are `### Task N: <name>`; steps use `- [ ]`.

**Goal:** Close backlog item P2-01 (temporary row buffers on the ingest path) and the read-side P2-03/P2-05 follow-ups (owned cell copies and per-cell page lookups in the export loops) from [codebase architecture improvements](2026-11-03-codebase-architecture-improvements.md), with no observable change in stored rows or exported bytes.
**Architecture:** Two additive `mem-engine` APIs. `SlottedPage::try_append_cells` / `QueryResultPager::append_cells` take a borrowed `&[Option<C>]` and write the row straight into the page payload; the existing generic `append_row` / `try_append_row` collect once and delegate. `QueryResultPager::with_row` looks a row's page up once and lends a `RowCells` view to a callback; export loops switch to it.
**Tech Stack:** Rust 2024 workspace; crates `mem-engine`, `db-wire`, `fastdb-app`.
**Branch:** `chore/pager-row-buffers` (from `chore/close-p2-04`, which holds the P2-04 backlog update to the same architecture plan file).
**Plan review:** Approved, round 2; rejected: none

## Confirmed Requirements
- (delegated) The user set the goal "fix every backlog issue that does not need computer use"; this plan covers the confirmed FIX items among them.
- Spill-file bound: the user chose **defer** (2026-12-18): keep today's behavior (no size limit; a full disk stops the result; the file is deleted on close and at startup).

## Decision Log
- Defer the spill-file bound (user, 2026-12-18) → not posted: no ticket; recorded in the architecture plan's follow-ups bullet (Task 11) and the PR description.
- Fail instead of writing NULL when a spilled page cannot be read back (whole-branch review, rounds 1-2, 2026-12-18; under the user's goal to fix every issue that needs no GUI) → `try_with_row` returns the read error; every export loop, the database-to-database transfer, the fetch-next copy, the grid-edit WHERE builder and the grid clipboard copy use it, and `with_row`/`get_cell` stay infallible for display. Recorded in the PR description.
- Cmd/Ctrl+C (Edit > Copy) and the text view's Copy still read unreadable spilled rows as empty/NULL (review round 4) → user (2026-12-19): open the PR now and fix them on a follow-up branch; recorded in the guide, `not-built-yet.md` and the PR description.

## Scope Map
Invariant: a row stored through any ingest path reads back with the same cells (SQL NULL distinct from empty bytes, bytes unchanged) on every page, active, cached or spilled, and every export writes the same bytes as before.

| Path | In / out |
| --- | --- |
| `mem-engine/src/slotted_page.rs:95-150` `try_append_row` (3 temporary buffers + 1 collect per row) | in (Task 3) |
| `mem-engine/src/pager.rs:120-173` `append_row` (2 collects per row) | in (Task 3) |
| `db-wire/src/stream.rs:82-87` `RowSink::commit_row` (1 collect per row; every driver's ingest path) | in (Task 4) |
| `db-wire/src/export.rs:30-38` CSV loop and `:108-129` SQL loop (per-cell `with_cell` page lookups) | in (Task 6) |
| `db-wire/src/transfer/export.rs:41-83` `drain_rows` (owned `get_cell` copies, per-cell lookups) | in (Task 7) |
| `app/src/workspace/export/json.rs:23-33` (owned `get_cell` copies, per-cell lookups) | in (Task 8) |
| `app/src/workspace/export/markup.rs:41-62` (owned `get_cell` copies, per-cell lookups) | in (Task 9) |
| Driver cell decoding (`postgres/mod.rs:883-886`, `mysql/mod.rs:410-413`, `sqlite/mod.rs:169-181`, `odbc.rs:433-458`) allocates a fresh `Vec<u8>` per cell | out (follow-up measured 2026-12-19, closed: see [Follow-ups measured](#follow-ups-measured-2026-12-19)) |
| `ui-grid/src/selection.rs:56-147` `to_tsv` / `to_csv` / `to_sql_insert` (no caller outside its own test; the app copies through `grid_clipboard.rs` and `resolve_cell`, on `with_cell` since #44) | in (Task 10) |
| `app/src/workspace/tab_state.rs:674-676` fetch-next copy (`get_cell` + `append_row`) | in (review round 2: `try_with_row` + `append_cells`, fails on an unreadable page) |
| `mem-engine/src/spiller.rs` spill file growth on disk | out (user deferred it, 2026-12-18: today the file holds one LZ4 copy of each sealed page, is deleted on drop (`spiller.rs` `Drop`) and at startup (`app/src/main.rs:167-170`), and has no size limit) |
| `QueryResultPager::get_cell` / `with_cell` callers (grid, search, edit, plan views) | out (unchanged: both functions keep their code) |

## Impact Map
| Changed symbol | Caller | Before / after | Status |
| --- | --- | --- | --- |
| `SlottedPage::try_append_row` (body now collects once and delegates) | `pager.rs` tests, `slotted_page.rs` tests | same payload bytes, same `bool` | unchanged (Task 2 golden-bytes test) |
| `QueryResultPager::append_row` (body now collects once and delegates) | `tab_state.rs:675`, `benchmark.rs`, examples, tests across crates | same rows, same `(u64, bool)`, same errors | unchanged (Task 2 rollover/spill test; full workspace suite) |
| `RowSink::commit_row` (calls `append_cells`) | every driver's streaming loop | same rows and events | unchanged (Task 4 test, `stream.rs` event tests) |
| `export_to_csv_rows`, `export_to_sql_inserts_for_target` | `app` CSV/SQL export, `export_throughput` example | same bytes | unchanged (`export.rs:282` test) |
| `drain_rows` (private) | `run_full_export` | same bytes | unchanged (Task 7 test) |
| `GridSelection::to_tsv` / `to_csv` / `to_sql_insert` | own test only | same text | unchanged (Task 10 test) |
| `write_json`, `Markup::write` (private to `app` export) | `write_export` | same bytes | unchanged (Tasks 8, 9 tests) |
| `QueryResultPager::try_with_row` (new, review round 1) | every export loop, `transfer/import.rs` `drain_stream_rows`, `tab_state.rs` fetch-next copy, `sql.rs` `where_clause`, `grid_clipboard.rs` copy | an unreadable spilled page is an error, not NULL cells | changed (failing-page tests per caller, through mem-engine's `test-util` feature) |
| `db-wire/src/sql.rs` `where_clause` (grid-edit UPDATE/DELETE) | `plan_sql` | an unreadable row fails statement generation instead of emitting `col IS NULL` predicates | changed (`sql.rs` test) |
| `transfer/import.rs` `drain_stream_rows` (DB-to-DB transfer) | transfer runner | an unreadable source page fails the transfer; atomic transfers commit nothing | changed (`import.rs` test) |
| `app/src/workspace/grid_clipboard.rs` selection copy | Copy TSV / CSV / SQL INSERT | an unreadable fetched row fails the copy; the clipboard is unchanged | changed (review fix 3, user-approved extra round) |
| mem-engine feature `test-util` | `[dev-dependencies]` of db-wire and fastdb-app | exposes `break_spill_file_for_test`; normal builds do not enable it | new |

## Existing Data & States
none: no persisted change. Spill files use `serialize_to_bytes`, which this plan does not touch, and the row encoding inside the payload stays byte-identical (Task 2 golden test).

## Global Constraints
- Rules: `/Users/dev/Desktop/fastdb/CLAUDE.md`, `/Users/dev/.claude/CLAUDE.md`.
- Behavior parity: every characterization test written before a change passes unchanged after it. Never edit an expected value to make a test pass.
- `SlottedPage::try_append_cells` must call `Vec` growth in the same order and amounts as today's `try_append_row` (bitmap, then offsets, then one `reserve(data_len)`), so `heap_bytes` and the P2-05 byte budget see the same capacities.
- No new dependencies. `unsafe` only in the example's counting allocator (Task 1).
- Verification per task: the crate's tests named in the task. Final: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Commits: project rule "commit only when asked"; each task ends with `Ready to commit`. Conventional Commits, scope = crate name. Per the project rule, this plan file is committed on its own first (`docs: add pager row buffers implementation plan`); later edits to the plan (Measurements, ticks) go in the final docs commit of Task 11, not in code commits.

## Technical Defaults
- Additive APIs instead of changing `append_row`'s signature — `append_row` has over a hundred call sites (tests, examples, `tab_state.rs`); a new slice entry point removes the hot-path collects without touching them.
- `with_row` always calls its callback; an out-of-range or unreadable row shows every cell as `None`, for display callers (grid selection). Code that writes rows somewhere uses `try_with_row`, which returns the read error instead (Decision Log).
- Allocation counting with a hand-written `GlobalAlloc` in an example — no dependency, and the export example already set the example pattern.
- Measurements are taken in release mode, three runs each, reporting every run.

## Risks & Rollback
- Capacity drift in `try_append_cells` would shift `heap_bytes` and eviction timing → Global Constraint on growth order; existing P2-05 tests in `pager.rs` keep running → revert the task's commit.
- A borrowed cell outliving its page is a compile error (`RowCells<'a>` borrows the `Arc` held by `with_row`), not a runtime risk.
- Pre-existing, fixed in the review rounds: every export loop, the database-to-database transfer, the fetch-next copy and the grid-edit WHERE builder wrote or matched NULL for a row whose spilled page failed to read (`get_page(..).ok()?` in `get_cell`/`with_cell`). They now use `try_with_row` and fail; tests break the spill file through mem-engine's `test-util` feature (dev-dependencies only).
- `with_row` holds a page `Arc` (not a lock) while its callback writes. When a full export (Task 7) reads the active page while the driver appends, `Arc::make_mut` copies that page (~64 KiB). Before, the window covered one cell copy; it now covers the writer's IO for the row, so a copy is more likely under concurrent ingest (measured 2026-12-19, closed: see [Follow-ups measured](#follow-ups-measured-2026-12-19)). Data stays correct.
- Unreadable-page branches of `with_row` and `try_with_row` are forced by tests that truncate the spill file (mem-engine `test-util` feature).
- Rollback: each task is its own commit; reverting Tasks 4-9 individually leaves the additive APIs unused but harmless.

### Task 1: Measure ingest allocations before the change
**Type:** refactor (measurement only) · **Test level:** n/a (example program)
**Files:** create `crates/mem-engine/examples/ingest_allocations.rs`
**Interfaces:** Consumes `QueryResultPager::new`, `append_row`, `total_rows`; `ColumnMeta::new`, `DataType::Text`. Produces nothing used by later code.

`RED: n/a — measurement only, checked by running the example.`

- [x] Create `crates/mem-engine/examples/ingest_allocations.rs`:

```rust
//! Heap allocations and throughput of row ingest into the pager (P2-01 before/after
//! measurement). Run with:
//! `cargo run --release -p mem-engine --example ingest_allocations`
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use anyhow::{Result, ensure};
use mem_engine::{ColumnMeta, DataType, QueryResultPager};

/// About 94 MB of rows (~1,450 pages), so about a third of the pages spill under the
/// 64 MiB default budget
const ROWS: u64 = 400_000;
const COLUMNS: usize = 8;

/// Counts every allocation and reallocation the process makes
struct CountingAllocator;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::alloc`'s contract.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from this allocator, which is `System`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the caller upholds `GlobalAlloc::realloc`'s contract.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// One row buffer, reused for every row as `RowSink` does: 33-byte text cells,
/// an empty cell in column 3 and SQL NULL in column 5
fn row_buffer() -> Vec<Option<Vec<u8>>> {
    (0..COLUMNS)
        .map(|c| match c {
            3 => Some(Vec::new()),
            5 => None,
            _ => Some(format!("{c:02}-abcdefghijklmnopqrstuvwxyz0123").into_bytes()),
        })
        .collect()
}

/// Appends `ROWS` copies of one row; returns (allocations per row, rows per second)
fn measure(
    append: impl Fn(&QueryResultPager, &[Option<Vec<u8>>]) -> Result<()>,
) -> Result<(f64, f64)> {
    let columns = (0..COLUMNS)
        .map(|c| ColumnMeta::new(format!("c{c}"), DataType::Text))
        .collect();
    let pager = QueryResultPager::new(columns)?;
    let row = row_buffer();
    let before = ALLOCATIONS.load(Ordering::Relaxed);
    let start = Instant::now();
    for _ in 0..ROWS {
        append(&pager, &row)?;
    }
    let seconds = start.elapsed().as_secs_f64();
    let allocations = ALLOCATIONS.load(Ordering::Relaxed) - before;
    ensure!(
        pager.total_rows() == ROWS,
        "stored {} of {ROWS} rows",
        pager.total_rows()
    );
    Ok((allocations as f64 / ROWS as f64, ROWS as f64 / seconds))
}

fn main() -> Result<()> {
    // The call `RowSink::commit_row` makes today: borrowed slices through `append_row`
    let (allocs, rate) = measure(|pager, row| {
        pager.append_row(row.iter().map(|cell| cell.as_deref()))?;
        Ok(())
    })?;
    println!("append_row: {allocs:.2} allocations/row, {rate:.0} rows/s");
    Ok(())
}
```

- [x] Run `cargo run --release -p mem-engine --example ingest_allocations` three times. Expected: one `append_row:` line per run; no error. Record all three lines under **Measurements** at the end of this plan (heading `#### Ingest, before`).
- [x] Run `cargo run --release -p db-wire --example export_throughput` three times. Record the three JSON lines under **Measurements** (`#### Export, before`). These are the baseline for Task 6.
- [x] `cargo clippy -p mem-engine --all-targets -- -D warnings` passes.
- [x] Ready to commit: `crates/mem-engine/examples/ingest_allocations.rs`, — "test(mem-engine): measure row ingest allocations and throughput"

### Task 2: Characterize row encoding and NULL/empty cells across pages
**Type:** refactor (characterization tests) · **Test level:** unit
**Files:** `crates/mem-engine/src/slotted_page.rs` (tests module, after line 278); `crates/mem-engine/src/pager.rs` (tests module)
**Interfaces:** Consumes `SlottedPage::{with_capacity, try_append_row, get_cell, payload, row_offsets, row_count}`, `QueryResultPager::{new, with_max_resident_pages, append_row, get_cell}`, private `spiller`, `page_row_starts`.

`RED: n/a — behavior-preserving; these tests pin today's behavior and must pass on the current code.`

- [x] Add to the `slotted_page.rs` tests module:

```rust
    #[test]
    fn row_bytes_encode_null_bitmap_end_offsets_and_data() {
        let mut page = SlottedPage::with_capacity(0, 3);
        assert!(page.try_append_row([Some(&b"ab"[..]), None, Some(&b""[..])]));
        // Bitmap 0b010 (column 1 is NULL), cumulative end offsets 2, 2, 2, then "ab"
        assert_eq!(
            page.payload,
            [0b010, 2, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, b'a', b'b']
        );
        assert_eq!(page.row_offsets, [0]);
        assert_eq!(page.get_cell(0, 2), Some(&b""[..]));
        assert_eq!(page.get_cell(0, 1), None);
    }

    #[test]
    fn missing_columns_are_null_and_extra_cells_are_dropped() {
        let mut page = SlottedPage::with_capacity(0, 2);
        assert!(page.try_append_row([Some(&b"x"[..])]));
        assert!(page.try_append_row([Some(&b"y"[..]), Some(&b"z"[..]), Some(&b"extra"[..])]));
        assert_eq!(page.get_cell(0, 0), Some(&b"x"[..]));
        assert_eq!(page.get_cell(0, 1), None);
        assert_eq!(page.get_cell(1, 1), Some(&b"z"[..]));
        // Each row: 1 bitmap byte + 2 x 4 offset bytes + its data
        assert_eq!(page.payload.len(), (1 + 8 + 1) + (1 + 8 + 2));
    }

    #[test]
    fn full_page_refuses_a_row_and_stays_unchanged() {
        let mut page = SlottedPage::with_capacity(0, 1);
        let half = vec![1u8; PAGE_SIZE / 2];
        assert!(page.try_append_row([Some(half.as_slice())]));
        let before = (page.payload.clone(), page.row_offsets.clone(), page.row_count);
        assert!(!page.try_append_row([Some(half.as_slice())]));
        assert_eq!(
            (page.payload.clone(), page.row_offsets.clone(), page.row_count),
            before
        );
    }
```

- [x] Add to the `pager.rs` tests module (it already imports `PAGE_SIZE`, `DataType` and `super::*`):

```rust
    /// Rows of 1 KiB text, a NULL and an empty cell: 400 rows fill about six pages
    const MIXED_ROWS: u64 = 400;

    fn mixed_text(row: u64) -> Vec<u8> {
        format!("{row:06}-{}", "x".repeat(1000)).into_bytes()
    }

    fn mixed_pager() -> QueryResultPager {
        QueryResultPager::new(vec![
            ColumnMeta::new("text", DataType::Text),
            ColumnMeta::new("null", DataType::Text),
            ColumnMeta::new("empty", DataType::Text),
        ])
        .unwrap()
        .with_max_resident_pages(2)
    }

    /// Rows around the first rollover, the first (spilled) row and the last (active) row
    fn mixed_probe_rows(pager: &QueryResultPager) -> [u64; 4] {
        let rollover = pager.page_row_starts.read()[1];
        [0, rollover - 1, rollover, MIXED_ROWS - 1]
    }

    fn assert_mixed_rows(pager: &QueryResultPager) {
        assert_eq!(pager.total_rows(), MIXED_ROWS);
        assert!(pager.spiller.lock().is_page_spilled(0), "page 0 must be read back from disk");
        for row in mixed_probe_rows(pager) {
            assert_eq!(pager.get_cell(row, 0), Some(mixed_text(row)), "row {row}");
            assert_eq!(pager.get_cell(row, 1), None, "row {row}");
            assert_eq!(pager.get_cell(row, 2), Some(Vec::new()), "row {row}");
        }
    }

    #[test]
    fn null_and_empty_cells_survive_rollover_and_spill_through_append_row() {
        let pager = mixed_pager();
        for row in 0..MIXED_ROWS {
            pager
                .append_row([Some(mixed_text(row)), None, Some(Vec::new())])
                .unwrap();
        }
        assert_mixed_rows(&pager);
    }
```

- [x] Run `cargo test -p mem-engine`. Expected: all pass, including the four new tests, on the unchanged code. A failure here is a found bug: stop and report it.
- [x] Ready to commit: `crates/mem-engine/src/slotted_page.rs`, `crates/mem-engine/src/pager.rs` — "test(mem-engine): pin row encoding and null/empty cells across spilled pages"

### Task 3: Append borrowed rows without temporary buffers
**Type:** refactor (performance) · **Test level:** unit
**Files:** `crates/mem-engine/src/slotted_page.rs:93-150`; `crates/mem-engine/src/pager.rs:117-173` and tests; `crates/mem-engine/examples/ingest_allocations.rs`
**Interfaces:** Produces `pub fn try_append_cells<C: AsRef<[u8]>>(&mut self, cells: &[Option<C>]) -> bool` on `SlottedPage` and `pub fn append_cells<C: AsRef<[u8]>>(&self, cells: &[Option<C>]) -> Result<(u64, bool)>` on `QueryResultPager`. `try_append_row` and `append_row` keep their signatures.

RED: the two new tests below call the new entry points and fail to compile until they exist. The `append_row`/`try_append_row` delegation itself is behavior-preserving, covered by Task 2's tests and the existing mem-engine tests.

- [x] Add to the `slotted_page.rs` tests module (same golden bytes as Task 2, through the new entry point):

```rust
    #[test]
    fn appending_borrowed_cells_writes_the_same_row_bytes() {
        let cells: [Option<&[u8]>; 3] = [Some(b"ab"), None, Some(b"")];
        let mut page = SlottedPage::with_capacity(0, 3);
        assert!(page.try_append_cells(&cells));
        assert_eq!(
            page.payload,
            [0b010, 2, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, b'a', b'b']
        );
        let mut short = SlottedPage::with_capacity(0, 2);
        assert!(short.try_append_cells(&[Some(b"x".as_slice())]));
        assert_eq!(short.get_cell(0, 1), None);
    }
```

- [x] Add to the `pager.rs` tests module:

```rust
    #[test]
    fn null_and_empty_cells_survive_rollover_and_spill_through_append_cells() {
        let pager = mixed_pager();
        let mut cells: [Option<Vec<u8>>; 3] = [None, None, Some(Vec::new())];
        for row in 0..MIXED_ROWS {
            cells[0] = Some(mixed_text(row));
            pager.append_cells(&cells).unwrap();
        }
        assert_mixed_rows(&pager);
    }
```

- [x] Run `cargo test -p mem-engine`. Expected: compile FAILURE, E0599 no method named `try_append_cells` on `SlottedPage` and no method named `append_cells` on `QueryResultPager`.
- [x] In `slotted_page.rs`, replace `try_append_row` (lines 93-150) with:

```rust
    /// Appends a row to the page. Returns true if successfully inserted.
    /// If inserting this row exceeds PAGE_SIZE and row_count > 0, returns false without modifying the page.
    pub fn try_append_row<I, C>(&mut self, cells: I) -> bool
    where
        I: IntoIterator<Item = Option<C>>,
        C: AsRef<[u8]>,
    {
        let cells: Vec<Option<C>> = cells.into_iter().collect();
        self.try_append_cells(&cells)
    }

    /// `try_append_row` for a borrowed row: writes the null bitmap, end offsets and cell
    /// bytes straight into the payload. Missing columns are NULL; extra cells are ignored.
    pub fn try_append_cells<C: AsRef<[u8]>>(&mut self, cells: &[Option<C>]) -> bool {
        let num_cols = self.num_cols as usize;
        let bitmap_len = num_cols.div_ceil(8);
        let offsets_len = num_cols * 4;
        let data_len: usize = cells
            .iter()
            .take(num_cols)
            .flatten()
            .map(|bytes| bytes.as_ref().len())
            .sum();

        let needed_bytes = bitmap_len + offsets_len + data_len;
        let total_est = self.payload.len() + needed_bytes + (self.row_offsets.len() + 1) * 4;

        // If not empty and exceeds PAGE_SIZE, signal caller to spill/switch page
        if self.row_count > 0 && total_est > PAGE_SIZE {
            return false;
        }

        let row_start = self.payload.len();
        self.row_offsets.push(row_start as u32);

        // Grow in the same steps as separate bitmap, offset and data appends, so
        // `heap_bytes` (the resident byte budget) sees the same capacity
        let offsets_start = row_start + bitmap_len;
        self.payload.resize(offsets_start, 0);
        self.payload.resize(offsets_start + offsets_len, 0);
        self.payload.reserve(data_len);

        let mut curr_offset: u32 = 0;
        for i in 0..num_cols {
            match cells.get(i) {
                Some(Some(bytes)) => {
                    let slice = bytes.as_ref();
                    curr_offset += slice.len() as u32;
                    self.payload.extend_from_slice(slice);
                }
                _ => self.payload[row_start + i / 8] |= 1 << (i % 8),
            }
            let pos = offsets_start + i * 4;
            self.payload[pos..pos + 4].copy_from_slice(&curr_offset.to_le_bytes());
        }
        self.row_count += 1;

        true
    }
```

- [x] In `pager.rs`, replace `append_row` (lines 117-173) with the two functions below. The body of `append_cells` is the old body with `row_slices` replaced by `cells`:

```rust
    /// Append a single row of cells into the pager.
    /// Automatically manages 64KB page boundaries and LRU disk spilling.
    /// Returns (new_total_rows, page_rollover_occurred).
    pub fn append_row<I, C>(&self, cells: I) -> Result<(u64, bool)>
    where
        I: IntoIterator<Item = Option<C>>,
        C: AsRef<[u8]>,
    {
        let cells: Vec<Option<C>> = cells.into_iter().collect();
        self.append_cells(&cells)
    }

    /// `append_row` for a borrowed row, without collecting it: the ingest hot path
    pub fn append_cells<C: AsRef<[u8]>>(&self, cells: &[Option<C>]) -> Result<(u64, bool)> {
        let mut active = self.active_page.lock();
        let mut rollover = false;

        if !Arc::make_mut(&mut *active).try_append_cells(cells) {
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

            // Keep memory bounded: end the stream instead of caching every later page
            self.insert_sealed_page(current_id, sealed_page)
                .with_context(|| {
                    format!(
                        "Cannot spill result pages to disk, so the result stops at {current_total} rows"
                    )
                })?;

            // Now append into the new active page
            let ok = Arc::make_mut(&mut *active).try_append_cells(cells);
            if !ok {
                bail!("Row is larger than maximum page capacity (64KB)");
            }
        }

        let new_total = self.total_rows.fetch_add(1, Ordering::Release) + 1;
        // A first oversized row or a larger row-offset buffer grows the active page
        let active_bytes = active.heap_bytes();
        if active_bytes > self.active_bytes.swap(active_bytes, Ordering::AcqRel) {
            // The row is already stored: a failed spill is logged inside
            // `evict_over_budget`, and the next rollover refuses further rows
            let _ = self.evict_over_budget(&mut self.cache.lock(), None);
        }
        Ok((new_total, rollover))
    }
```

- [x] In `ingest_allocations.rs` `main`, after the `append_row` line, add:

```rust
    // The call `RowSink::commit_row` makes after P2-01: the borrowed row as is
    let (allocs, rate) = measure(|pager, row| {
        pager.append_cells(row)?;
        Ok(())
    })?;
    println!("append_cells: {allocs:.2} allocations/row, {rate:.0} rows/s");
```

- [x] Run `cargo test -p mem-engine`; expect PASS, every Task 2 test unchanged.
- [x] Run `cargo run --release -p mem-engine --example ingest_allocations` three times; record the lines under `#### Ingest, after`. Expected: `append_cells` reports fewer allocations per row than Task 1's `append_row` baseline (the per-row collects and three page buffers are gone). If it does not, stop and report.
- [x] `cargo clippy -p mem-engine --all-targets -- -D warnings` passes.
- [x] Ready to commit: `crates/mem-engine/src/slotted_page.rs`, `crates/mem-engine/src/pager.rs`, `crates/mem-engine/examples/ingest_allocations.rs` — "perf(mem-engine): append borrowed rows without temporary buffers"

### Task 4: Stream driver rows through `append_cells`
**Type:** refactor (performance) · **Test level:** unit
**Files:** `crates/db-wire/src/stream.rs:81-87` and its tests module
**Interfaces:** Consumes `QueryResultPager::append_cells` (Task 3).

`RED: n/a — behavior-preserving, covered by the stream.rs tests and the new test below, which must pass before and after.`

- [x] Add to the `stream.rs` tests module (import `mem_engine::DataType` if the module does not already):

```rust
    #[test]
    fn committed_rows_keep_null_and_empty_cells_apart() {
        let (tx, _rx) = flume::unbounded();
        let mut sink = RowSink::start(
            vec![
                ColumnMeta::new("a", DataType::Text),
                ColumnMeta::new("b", DataType::Text),
            ],
            tx,
            Instant::now(),
        )
        .unwrap();
        let pager = Arc::clone(&sink.pager);
        let cells = sink.cells_mut();
        cells[0] = None;
        cells[1] = Some(Vec::new());
        sink.commit_row().unwrap();
        let cells = sink.cells_mut();
        cells[0] = Some(b"x".to_vec());
        cells[1] = None;
        sink.commit_row().unwrap();

        assert_eq!(pager.total_rows(), 2);
        assert_eq!(pager.get_cell(0, 0), None);
        assert_eq!(pager.get_cell(0, 1), Some(Vec::new()));
        assert_eq!(pager.get_cell(1, 0), Some(b"x".to_vec()));
        assert_eq!(pager.get_cell(1, 1), None);
    }
```

- [x] Run `cargo test -p db-wire --lib stream`; expect PASS on the unchanged `commit_row`.
- [x] Replace lines 81-87 of `commit_row` with:

```rust
    /// Appends the buffered cells as a row, notifying on page rollover or every frame
    pub fn commit_row(&mut self) -> Result<()> {
        let (total_rows, rollover) = match self.pager.append_cells(&self.cells) {
            Ok(r) => r,
            Err(e) => return Err(report_error(&self.event_tx, format!("{e:#}"))),
        };
```

- [x] Run `cargo test -p db-wire --lib`; expect PASS. Run `cargo test -p db-wire --test import_test`; expect PASS (SQLite streams through `RowSink`).
- [x] Ready to commit: `crates/db-wire/src/stream.rs` — "perf(db-wire): stream driver rows into the pager without a per-row copy"

### Task 5: Read a row's cells after one page lookup
**Type:** refactor (additive API) · **Test level:** unit
**Files:** `crates/mem-engine/src/pager.rs` (after `with_cell`, line 293, and tests module)
**Interfaces:** Produces

```rust
pub struct RowCells<'a> { /* private */ }
impl<'a> RowCells<'a> { pub fn cell(&self, col_idx: usize) -> Option<&'a [u8]> }
impl QueryResultPager {
    pub fn with_row<F, R>(&self, global_row_idx: u64, f: F) -> R
    where F: FnOnce(RowCells<'_>) -> R;
}
```

RED: the new tests call `with_row` and fail to compile until it exists; they pin the per-cell semantics of `with_cell` it must match.

- [x] Add to the `pager.rs` tests module:

```rust
    #[test]
    fn with_row_matches_get_cell_on_spilled_cached_and_active_rows() {
        let pager = mixed_pager();
        for row in 0..MIXED_ROWS {
            pager
                .append_row([Some(mixed_text(row)), None, Some(Vec::new())])
                .unwrap();
        }
        assert!(pager.spiller.lock().is_page_spilled(0));
        for row in mixed_probe_rows(&pager) {
            let cells = pager.with_row(row, |cells| {
                (0..4)
                    .map(|col| cells.cell(col).map(<[u8]>::to_vec))
                    .collect::<Vec<_>>()
            });
            let expected: Vec<_> = (0..4).map(|col| pager.get_cell(row, col)).collect();
            assert_eq!(cells, expected, "row {row}");
            assert_eq!(cells[0], Some(mixed_text(row)));
            assert_eq!(cells[1], None);
            assert_eq!(cells[2], Some(Vec::new()));
            assert_eq!(cells[3], None, "column out of range");
        }
    }

    #[test]
    fn with_row_past_the_end_shows_every_cell_as_none() {
        let pager = mixed_pager();
        pager
            .append_row([Some(b"a".as_slice()), None, Some(b"")])
            .unwrap();
        let called = pager.with_row(1, |cells| {
            assert_eq!(cells.cell(0), None);
            assert_eq!(cells.cell(2), None);
            true
        });
        assert!(called, "the callback runs even for a missing row");
    }
```

- [x] Run `cargo test -p mem-engine`. Expected: compile FAILURE, E0599 no method named `with_row` on `QueryResultPager`.
- [x] Add after `with_cell` in `impl QueryResultPager`:

```rust
    /// Calls `f` with one row's cells after a single page lookup, for loops that read
    /// every cell of a row. As with `with_cell`, a row out of range or on a page that
    /// cannot be read shows every cell as None.
    pub fn with_row<F, R>(&self, global_row_idx: u64, f: F) -> R
    where
        F: FnOnce(RowCells<'_>) -> R,
    {
        let Some((page_id, row)) = self.locate_row(global_row_idx) else {
            return f(RowCells { page: None, row: 0 });
        };
        let Ok(page) = self.get_page(page_id) else {
            return f(RowCells { page: None, row: 0 });
        };
        f(RowCells {
            page: Some(page.as_ref()),
            row,
        })
    }
```

- [x] Add after the `impl QueryResultPager` block:

```rust
/// One row's cells, borrowed from its page for a `with_row` callback
pub struct RowCells<'a> {
    page: Option<&'a SlottedPage>,
    row: usize,
}

impl<'a> RowCells<'a> {
    /// The cell's bytes; None for SQL NULL, a column out of range or an unreadable row
    pub fn cell(&self, col_idx: usize) -> Option<&'a [u8]> {
        self.page?.get_cell(self.row, col_idx)
    }
}
```

- [x] Run `cargo test -p mem-engine`; expect PASS.
- [x] `cargo clippy -p mem-engine --all-targets -- -D warnings` passes.
- [x] Ready to commit: `crates/mem-engine/src/pager.rs` — "feat(mem-engine): read a result row's cells after one page lookup"

### Task 6: Export CSV and SQL row by row
**Type:** refactor (performance) · **Test level:** unit
**Files:** `crates/db-wire/src/export.rs:28-41` and `:108-129`
**Interfaces:** Consumes `QueryResultPager::with_row`, `RowCells::cell` (Task 5).

`RED: n/a — behavior-preserving, covered by export.rs tests, including export_keeps_invalid_utf8_null_empty_and_spilled_cells (export.rs:282).`

- [x] Run `cargo test -p db-wire --lib export`; expect PASS.
- [x] Replace the CSV row loop (lines 28-41, from `// 2. Stream Rows` through the loop's closing brace) with:

```rust
    // 2. Stream Rows: one page lookup per row; cells are borrowed from the page
    let total_rows = rows.min(pager.total_rows());
    for r in 0..total_rows {
        pager.with_row(r, |row| -> Result<()> {
            for c in 0..num_cols {
                if c > 0 {
                    writer.write_all(b",")?;
                }
                if let Some(cell) = row.cell(c) {
                    write_csv_field(writer, cell)?;
                }
            }
            Ok(())
        })?;
        writer.write_all(b"\n")?;
    }
```

- [x] Replace the SQL cell loop (lines 114-129, `for c in 0..num_cols { ... }` inside `for r`) with:

```rust
        pager.with_row(r, |row| -> Result<()> {
            for c in 0..num_cols {
                if c > 0 {
                    writer.write_all(b", ")?;
                }
                match row.cell(c) {
                    Some(cell) => write!(
                        writer,
                        "{}",
                        dialect.literal(Some(&String::from_utf8_lossy(cell)))
                    )?,
                    None => writer.write_all(b"NULL")?,
                }
            }
            Ok(())
        })?;
```

- [x] Run `cargo test -p db-wire --lib`; expect PASS with no expected value changed.
- [x] Run `cargo run --release -p db-wire --example export_throughput` three times; record under `#### Export, after`. Expected: `csv_bytes` and `sql_bytes` equal the Task 1 baseline exactly (same output); report `csv_ms`/`sql_ms` as measured, faster or not.
- [x] Ready to commit: `crates/db-wire/src/export.rs` — "perf(db-wire): export csv and sql rows after one page lookup each"

### Task 7: Full-source export row by row
**Type:** refactor (performance) · **Test level:** integration (SQLite in memory, real driver)
**Files:** `crates/db-wire/src/transfer/export.rs:41-83`; `crates/db-wire/tests/import_test.rs` (new test after line 717)
**Interfaces:** Consumes `QueryResultPager::with_row`, `RowCells::cell`.

`RED: n/a — behavior-preserving; the new characterization test must pass on the current code first.`

- [x] Add to `crates/db-wire/tests/import_test.rs`:

```rust
#[test]
fn full_export_keeps_null_empty_and_binary_cells_across_pages() {
    db_wire::get_runtime().block_on(async {
        let driver = Arc::new(SqliteDriver::new_memory());
        driver
            .execute_schema_ddl("CREATE TABLE t (id INTEGER, txt TEXT, bin BLOB)")
            .await
            .unwrap();
        driver
            .execute_schema_ddl("INSERT INTO t VALUES (1, NULL, X'FF61'), (2, '', NULL)")
            .await
            .unwrap();
        // 300 rows of 1 KB text seal several 64 KiB pages
        let filler = "x".repeat(1000);
        for id in 3..=302 {
            driver
                .execute_schema_ddl(&format!("INSERT INTO t VALUES ({id}, '{filler}', NULL)"))
                .await
                .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let export = |format, path: std::path::PathBuf| {
            let driver = driver.clone();
            async move {
                let (_cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
                let (progress_tx, _) = tokio::sync::watch::channel(0);
                let settings = db_wire::transfer::export::FullExportSettings {
                    format,
                    csv_options: db_wire::transfer::csv::CsvOptions::default(),
                    target_table: "t".into(),
                    dialect: db_wire::sql::SqlDialect(db_wire::DbDriverKind::Sqlite),
                };
                let count = db_wire::transfer::export::run_full_export(
                    driver,
                    "SELECT id, txt, bin FROM t ORDER BY id".into(),
                    &path,
                    settings,
                    cancel_rx,
                    progress_tx,
                )
                .await
                .unwrap();
                assert_eq!(count, 302);
                std::fs::read_to_string(&path).unwrap()
            }
        };

        // CSV: NULL is the \N token, empty text an empty field, invalid UTF-8 hex text
        let csv = export(
            db_wire::transfer::export::FullExportFormat::Csv,
            dir.path().join("t.csv"),
        )
        .await;
        let lines: Vec<_> = csv.lines().collect();
        assert_eq!(lines.len(), 303);
        assert_eq!(lines[0], "id,txt,bin");
        assert_eq!(lines[1], r"1,\N,\xff61");
        assert_eq!(lines[2], r"2,,\N");
        assert_eq!(lines[302], format!(r"302,{filler},\N"));

        // SQL: NULL keyword, '' for empty text, a binary literal for invalid UTF-8
        let sql = export(
            db_wire::transfer::export::FullExportFormat::Sql,
            dir.path().join("t.sql"),
        )
        .await;
        let insert = "INSERT INTO t (\"id\", \"txt\", \"bin\") VALUES (\n";
        assert!(sql.contains(&format!("{insert}'1', NULL, X'ff61');\n")));
        assert!(sql.contains(&format!("{insert}'2', '', NULL);\n")));
        assert!(sql.ends_with(&format!("{insert}'302', '{filler}', NULL);\n")));
        assert_eq!(sql.matches(insert).count(), 302);
    });
}
```

- [x] Run `cargo test -p db-wire --test import_test full_export`; expect PASS on the current code. If an assertion fails, the expected value above is wrong about today's behavior: stop and report the actual output, do not change the production code.
- [x] Replace the `match settings.format { ... }` block in `drain_rows` (lines 41-83) with:

```rust
            match settings.format {
                FullExportFormat::Csv => {
                    p.with_row(*read_rows, |row| -> Result<()> {
                        // Valid UTF-8 is borrowed from the page; other bytes become hex text
                        let cells: Vec<Option<std::borrow::Cow<'_, str>>> = (0..num_cols)
                            .map(|c| {
                                row.cell(c).map(|cell| match std::str::from_utf8(cell) {
                                    Ok(text) => std::borrow::Cow::Borrowed(text),
                                    Err(_) => std::borrow::Cow::Owned(
                                        crate::value::hex_text(cell),
                                    ),
                                })
                            })
                            .collect();
                        let record_cells: Vec<Option<&str>> =
                            cells.iter().map(|cell| cell.as_deref()).collect();
                        if let Some(cw) = csv_writer {
                            cw.write_record(&record_cells)?;
                        }
                        Ok(())
                    })?;
                }
                FullExportFormat::Sql => {
                    writeln!(
                        sql_writer,
                        "INSERT INTO {} ({}) VALUES (",
                        settings.target_table, col_list
                    )?;
                    p.with_row(*read_rows, |row| -> Result<()> {
                        for c in 0..num_cols {
                            if c > 0 {
                                sql_writer.write_all(b", ")?;
                            }
                            match row.cell(c) {
                                Some(cell) => match std::str::from_utf8(cell) {
                                    Ok(s) => {
                                        write!(sql_writer, "{}", settings.dialect.literal(Some(s)))?
                                    }
                                    Err(_) => write!(
                                        sql_writer,
                                        "{}",
                                        crate::value::binary_literal(cell, settings.dialect.0)
                                    )?,
                                },
                                None => sql_writer.write_all(b"NULL")?,
                            }
                        }
                        Ok(())
                    })?;
                    writeln!(sql_writer, ");")?;
                }
            }
```

- [x] Run `cargo test -p db-wire --test import_test`; expect PASS, the new test unchanged.
- [x] Ready to commit: `crates/db-wire/src/transfer/export.rs`, `crates/db-wire/tests/import_test.rs` — "perf(db-wire): borrow full-export cells from the pager row by row"

### Task 8: JSON export row by row
**Type:** refactor (performance) · **Test level:** unit
**Files:** `crates/app/src/workspace/export/json.rs:22-33`; `crates/app/src/workspace/export.rs` tests module (new test)
**Interfaces:** Consumes `QueryResultPager::with_row`, `RowCells::cell`; `json::write_json` (private, reachable from the `export.rs` tests module).

`RED: n/a — behavior-preserving; the new characterization test must pass on the current code first.`

- [x] Add to the `export.rs` tests module:

```rust
    /// Text without ASCII punctuation, so Markdown leaves it as is: 400 rows of
    /// about 1 KiB seal several pages and spill the first under a 2-page budget
    fn spilled_mixed_pager() -> QueryResultPager {
        let pager = QueryResultPager::new(vec![
            ColumnMeta::new("text", DataType::Text),
            ColumnMeta::new("null", DataType::Text),
            ColumnMeta::new("empty", DataType::Text),
            ColumnMeta::new("bad", DataType::Text),
        ])
        .unwrap()
        .with_max_resident_pages(2);
        for row in 0..400u64 {
            pager
                .append_row([
                    Some(mixed_text(row).into_bytes()),
                    None,
                    Some(Vec::new()),
                    Some(b"\xffa".to_vec()),
                ])
                .unwrap();
        }
        pager
    }

    fn mixed_text(row: u64) -> String {
        format!("r{row:04}{}", "x".repeat(1000))
    }

    #[test]
    fn json_export_keeps_null_empty_and_invalid_utf8_across_pages() {
        let pager = spilled_mixed_pager();
        let mut out = Vec::new();
        assert_eq!(
            super::json::write_json(&pager, &mut out, 400, DbDriverKind::Sqlite).unwrap(),
            400
        );
        let mut expected = String::from("[");
        for row in 0..400u64 {
            expected.push_str(if row == 0 { "\n  {" } else { ",\n  {" });
            expected.push_str(&format!(
                r#""text":"{}","null":null,"empty":"","bad":"\\xff61"}}"#,
                mixed_text(row)
            ));
        }
        expected.push_str("\n]\n");
        assert_eq!(String::from_utf8(out).unwrap(), expected);
    }
```

- [x] Run `cargo test -p fastdb-app json_export`; expect PASS on the current code. If it fails, the expected value is wrong about today's behavior: stop and report the actual output.
- [x] In `json.rs`, replace the row loop (lines 23-35, `for row in 0..rows { ... }`) with:

```rust
    for row in 0..rows {
        writer.write_all(if row == 0 { b"\n  {" } else { b",\n  {" })?;
        // One page lookup per row; cells are borrowed from the page
        pager.with_row(row, |cells| -> anyhow::Result<()> {
            for (index, column) in pager.columns.iter().enumerate() {
                if index > 0 {
                    writer.write_all(b",")?;
                }
                serde_json::to_writer(&mut *writer, &column.name)?;
                writer.write_all(b":")?;
                write_value(writer, cells.cell(index), column.data_type, provider)?;
            }
            Ok(())
        })?;
        writer.write_all(b"}")?;
    }
```

- [x] Run `cargo test -p fastdb-app export`; expect PASS, the new test and `json_export_preserves_native_values_and_rejects_duplicate_keys` unchanged.
- [x] Ready to commit: `crates/app/src/workspace/export/json.rs`, `crates/app/src/workspace/export.rs` — "perf(app): borrow json export cells from the pager row by row"

### Task 9: Markdown and HTML export row by row
**Type:** refactor (performance) · **Test level:** unit
**Files:** `crates/app/src/workspace/export/markup.rs:41-62`; `crates/app/src/workspace/export.rs` tests module (new test, reusing Task 8's `spilled_mixed_pager` and `mixed_text`)
**Interfaces:** Consumes `QueryResultPager::with_row`, `RowCells::cell`; `markup::Markup` (private, reachable from the tests module).

`RED: n/a — behavior-preserving; the new characterization test must pass on the current code first.`

- [x] Add to the `export.rs` tests module:

```rust
    #[test]
    fn markdown_export_keeps_null_empty_and_invalid_utf8_across_pages() {
        let pager = spilled_mixed_pager();
        let mut out = Vec::new();
        assert_eq!(
            super::markup::Markup::Markdown
                .write(&pager, &mut out, 400, DbDriverKind::Sqlite)
                .unwrap(),
            400
        );
        // Invalid UTF-8 becomes hex text \xff61, whose backslash is escaped as &#92;
        let mut expected =
            String::from("| text | null | empty | bad |\n| --- | --- | --- | --- |\n");
        for row in 0..400u64 {
            expected.push_str(&format!(
                "| {} | *NULL* |  | &#92;xff61 |\n",
                mixed_text(row)
            ));
        }
        assert_eq!(String::from_utf8(out).unwrap(), expected);
    }
```

- [x] Run `cargo test -p fastdb-app markdown_export`; expect PASS on the current code. If it fails, stop and report the actual output.
- [x] In `markup.rs`, replace the cell loop inside `for row in 0..rows` (lines 47-61, `for (index, column) in pager.columns.iter().enumerate() { ... }`) with:

```rust
            // One page lookup per row; valid UTF-8 is borrowed from the page
            pager.with_row(row, |cells| -> anyhow::Result<()> {
                for (index, column) in pager.columns.iter().enumerate() {
                    let text = cells
                        .cell(index)
                        .map(|bytes| {
                            if column.data_type == DataType::Bytea {
                                let bytes = value::source_binary(bytes, provider)?;
                                Ok::<_, anyhow::Error>(std::borrow::Cow::Owned(
                                    value::hex_text(&bytes),
                                ))
                            } else {
                                Ok(match std::str::from_utf8(bytes) {
                                    Ok(text) => std::borrow::Cow::Borrowed(text),
                                    Err(_) => std::borrow::Cow::Owned(value::hex_text(bytes)),
                                })
                            }
                        })
                        .transpose()?;
                    self.cell(writer, text.as_deref(), false)?;
                }
                Ok(())
            })?;
```

- [x] Run `cargo test -p fastdb-app export`; expect PASS, including `markup_exports_escape_data_and_distinguish_null_empty_and_binary` unchanged.
- [x] Ready to commit: `crates/app/src/workspace/export/markup.rs`, `crates/app/src/workspace/export.rs` — "perf(app): borrow markdown and html export cells from the pager row by row"

### Task 10: Grid selection text row by row
**Type:** refactor (performance) · **Test level:** unit
**Files:** `crates/ui-grid/src/selection.rs:56-147` (`to_tsv`, `to_csv`, `to_sql_insert`) and its tests module
**Interfaces:** Consumes `QueryResultPager::with_row`, `RowCells::cell` (Task 5).

`RED: n/a — behavior-preserving; the new characterization test must pass on the current code first.`

- [x] Add to the `selection.rs` tests module (it already imports `ColumnMeta`, `DataType`):

```rust
    #[test]
    fn selection_text_keeps_null_empty_and_invalid_utf8_across_pages() {
        let pager = QueryResultPager::new(vec![
            ColumnMeta::new("text", DataType::Text),
            ColumnMeta::new("null", DataType::Text),
            ColumnMeta::new("empty", DataType::Text),
            ColumnMeta::new("bad", DataType::Text),
        ])
        .unwrap()
        .with_max_resident_pages(2);
        // 400 rows of about 1 KiB seal several pages under a 2-page budget
        let text = |row: u64| format!("r{row:04}{}", "x".repeat(1000));
        for row in 0..400u64 {
            pager
                .append_row([
                    Some(text(row).into_bytes()),
                    None,
                    Some(Vec::new()),
                    Some(b"\xffa".to_vec()),
                ])
                .unwrap();
        }
        let mut sel = GridSelection::new();
        sel.set_range(GridCoord { row: 0, col: 0 }, GridCoord { row: 399, col: 3 });

        let tsv: String = (0..400u64)
            .map(|r| format!("{}\t\t\t\u{FFFD}a\n", text(r)))
            .collect();
        assert_eq!(sel.to_tsv(&pager), tsv);
        let csv: String = (0..400u64)
            .map(|r| format!("{},,,\u{FFFD}a\n", text(r)))
            .collect();
        assert_eq!(sel.to_csv(&pager), csv);
        let mut sql = String::from("INSERT INTO \"t\" (text, null, empty, bad) VALUES\n");
        for r in 0..400u64 {
            sql.push_str(&format!("  ('{}', NULL, '', '\u{FFFD}a')", text(r)));
            sql.push_str(if r == 399 { ";\n" } else { ",\n" });
        }
        assert_eq!(sel.to_sql_insert("t", &pager), sql);
    }
```

- [x] Run `cargo test -p ui-grid selection`; expect PASS on the current code. If it fails, stop and report the actual output.
- [x] In `to_tsv`, replace the `for r in min_r..=max_r { ... }` loop with:

```rust
        for r in min_r..=max_r {
            // One page lookup per row; cells are borrowed from the page
            pager.with_row(r, |row| {
                for c in min_c..=max_c {
                    if c > min_c {
                        out.push('\t');
                    }
                    if let Some(cell) = row.cell(c) {
                        out.push_str(&String::from_utf8_lossy(cell));
                    }
                }
            });
            out.push('\n');
        }
```

- [x] In `to_csv`, replace the `for r in min_r..=max_r { ... }` loop with:

```rust
        for r in min_r..=max_r {
            pager.with_row(r, |row| {
                for c in min_c..=max_c {
                    if c > min_c {
                        out.push(',');
                    }
                    if let Some(cell) = row.cell(c) {
                        let s = String::from_utf8_lossy(cell);
                        if s.contains(',') || s.contains('"') || s.contains('\n') {
                            out.push('"');
                            out.push_str(&s.replace('"', "\"\""));
                            out.push('"');
                        } else {
                            out.push_str(&s);
                        }
                    }
                }
            });
            out.push('\n');
        }
```

- [x] In `to_sql_insert`, replace the inner `for c in min_c..=max_c { ... }` loop (inside `for r`) with:

```rust
            pager.with_row(r, |row| {
                for c in min_c..=max_c {
                    if c > min_c {
                        out.push_str(", ");
                    }
                    if let Some(cell) = row.cell(c) {
                        let s = String::from_utf8_lossy(cell);
                        out.push('\'');
                        out.push_str(&s.replace('\'', "''"));
                        out.push('\'');
                    } else {
                        out.push_str("NULL");
                    }
                }
            });
```

- [x] Run `cargo test -p ui-grid`; expect PASS, both selection tests unchanged.
- [x] Ready to commit: `crates/ui-grid/src/selection.rs` — "perf(ui-grid): build selection text from one page lookup per row"

### Task 11: Verification and docs
**Type:** docs · **Test level:** full suite
**Files:** `docs/plans/2026-11-03-codebase-architecture-improvements.md:212` and `:217`

`RED: n/a — no executable behavior, checked by the full suite and a diff review.`

- [x] In the architecture plan, tick P2-01 and append: "Done in [pager row buffers](2026-12-18-pager-row-buffers.md): `append_cells`/`try_append_cells` write borrowed rows without temporary buffers; measurements in that plan. Driver cell decoding still allocates per cell (follow-up)."
- [x] Replace the follow-ups bullet text after its bold label with: "Done for the grid selection text, the full-export path, JSON and Markdown/HTML exports, and row-wise page access in every export loop (`with_row`; exports use `try_with_row` and fail on an unreadable spilled page) in [pager row buffers](2026-12-18-pager-row-buffers.md). Deferred by the user (2026-12-18): bound the spill file's growth on disk." and tick it.
- [x] `docs/guide/navigator-and-tables.md`: an "Unreadable spilled rows" bullet (added in the review rounds) covers exports, Transfer to table, fetch-more, grid Save and selection copy; no other user-visible change.
- [x] Run `cargo fmt --all --check`; expect no diff.
- [x] Run `cargo clippy --workspace --all-targets -- -D warnings`; expect no warnings.
- [x] Run `cargo test --workspace`; expect PASS. Live-provider tests skip without `FASTDB_TEST_*` (report them as skipped, not passed).
- [x] End-to-end check, without a display: the export path is exercised end to end through the real SQLite driver by Task 7's test, and Task 6's example run shows byte-identical export sizes. The app's export dialog and copy flows were not run in the GUI (computer use not available in this session): report as not verified.
- [x] CI: `.github/workflows` runs `cargo test --workspace`, so the new unit and SQLite tests run in CI; the measurement examples do not (numbers are in this plan).
- [x] Ready to commit: `docs/plans/2026-11-03-codebase-architecture-improvements.md`, this plan — "docs: record p2-01 and export follow-ups as done"

## Measurements
Release builds, same Mac, 2026-12-18. Ingest: `cargo run --release -p mem-engine --example ingest_allocations` (400,000 rows × 8 columns). Export: `cargo run --release -p db-wire --example export_throughput` (200,000 rows × 20 columns, median of 5 exports per run).

#### Ingest, before (Task 1)
- append_row: 6.02 allocations/row, 11,679,685 / 11,225,156 / 11,790,498 rows/s

#### Ingest, after (Task 3)
- append_row (generic path, now one collect): 1.02 allocations/row, 10,561,393 / 10,625,099 / 10,993,541 rows/s
- append_cells (RowSink path): 0.02 allocations/row, 24,382,749 / 25,614,482 / 24,215,274 rows/s

#### Export, before (Task 1)
- `{"columns":20,"csv_bytes":139529522,"csv_ms":127.59004199999998,"rows":200000,"runs":5,"sql_bytes":153108038,"sql_ms":402.958084}`
- `{"columns":20,"csv_bytes":139529522,"csv_ms":140.556875,"rows":200000,"runs":5,"sql_bytes":153108038,"sql_ms":424.345042}`
- `{"columns":20,"csv_bytes":139529522,"csv_ms":129.897709,"rows":200000,"runs":5,"sql_bytes":153108038,"sql_ms":415.930625}`

#### Export, after (Task 6)
- `{"columns":20,"csv_bytes":139529522,"csv_ms":59.983083,"rows":200000,"runs":5,"sql_bytes":153108038,"sql_ms":353.00937500000003}`
- `{"columns":20,"csv_bytes":139529522,"csv_ms":61.508583,"rows":200000,"runs":5,"sql_bytes":153108038,"sql_ms":355.47412499999996}`
- `{"columns":20,"csv_bytes":139529522,"csv_ms":61.937292,"rows":200000,"runs":5,"sql_bytes":153108038,"sql_ms":354.474042}`

Export bytes are identical before and after; CSV export time roughly halves, SQL export drops about 15%.

## Follow-ups measured (2026-12-19)

Setup: release build (lto fat), medians of 7 runs after 1 warmup, counting allocator, 100k rows x 10 mixed columns in a SQLite file. Decision 2026-12-19: all three closed as measured-not-worth-it.

| Item | Measurement | Decision |
| :--- | :--- | :--- |
| Driver per-cell `Vec` allocations (Scope Map row for `postgres/mod.rs`, `mysql/mod.rs`, `sqlite/mod.rs`, `odbc.rs`) | About 1 allocation per non-NULL cell (9.8 per row). `SqliteDriver::execute_streaming` 31.5 ms vs 12.4 ms for a bare SQLite read. Best case with reused per-column buffers saves about 5.8 ms per 100k rows (18% of local SQLite ingest, about 6 ns/cell) and needs a borrowed-cell `RowSink` API in all four drivers. Postgres, MySQL and ODBC not measured (no server); inferred under 5% because network time dominates. | Closed. Revisit only if profiling a real network result shows the allocation share above 5%. |
| Full CSV export, 2 `Vec` allocations per row (`drain_rows`) | A reused-`Vec` prototype saves 1.5-3.1 ms per 100k rows, 2-4% of the 72 ms end-to-end SQLite to CSV run, within about 1 ms run-to-run noise. | Closed, no change. |
| `with_row` / `drain_rows` holding a page `Arc` during writer IO | `get_page` releases the active-page and cache locks before returning (`crates/mem-engine/src/pager.rs:223-240`). Readers sleeping 50 us to 20 ms per row left ingest at 31-32.5 ms vs 30.7-32.3 ms with no reader; peak memory unchanged (20.3-20.4 MiB). | Closed, no change. |

Side observation, unrelated to the items above: with a 2-page budget, p99.9 append latency is about 34 us, from the inline spill at page rollover (`pager.rs:178-220`).
