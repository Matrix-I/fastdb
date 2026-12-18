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
    // The call `RowSink::commit_row` made before P2-01: borrowed slices through `append_row`
    let (allocs, rate) = measure(|pager, row| {
        pager.append_row(row.iter().map(|cell| cell.as_deref()))?;
        Ok(())
    })?;
    println!("append_row: {allocs:.2} allocations/row, {rate:.0} rows/s");

    // The call `RowSink::commit_row` makes after P2-01: the borrowed row as is
    let (allocs, rate) = measure(|pager, row| {
        pager.append_cells(row)?;
        Ok(())
    })?;
    println!("append_cells: {allocs:.2} allocations/row, {rate:.0} rows/s");
    Ok(())
}
