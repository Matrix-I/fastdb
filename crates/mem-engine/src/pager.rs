use anyhow::{Context, Result, bail};
use lru::LruCache;
use parking_lot::{Mutex, RwLock};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use crate::slotted_page::{PAGE_SIZE, SlottedPage};
use crate::spiller::DiskSpiller;
use crate::types::ColumnMeta;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryEditColumn {
    pub attribute: i16,
    pub name: String,
    pub type_oid: u32,
    pub writable: bool,
    pub key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryEditOrigin {
    pub database: String,
    pub role: String,
    pub schema: String,
    pub table: String,
    pub oid: u32,
    pub columns: Vec<QueryEditColumn>,
}

pub struct QueryResultPager {
    pub columns: Vec<ColumnMeta>,
    pub query_edit_origin: Option<QueryEditOrigin>,
    pub num_cols: u16,
    total_rows: AtomicU64,
    /// Budget for cached plus active page heap bytes (see `evict_over_budget`)
    max_resident_bytes: usize,
    /// LRU cache of sealed pages, with their byte count
    cache: Mutex<ResidentCache>,
    /// Heap bytes of the active page, readable without its lock
    active_bytes: AtomicUsize,
    /// Disk spiller for offloading cold pages
    spiller: Mutex<DiskSpiller>,
    /// The current active page receiving incoming rows. Readers share the Arc;
    /// the writer copies on write only while a reader still holds a snapshot.
    active_page: Mutex<Arc<SlottedPage>>,
    /// Global row start index for each page: page_id -> starting global row
    page_row_starts: RwLock<Vec<u64>>,
}

impl QueryResultPager {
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
        self.with_max_resident_bytes(max.max(2).saturating_mul(PAGE_SIZE))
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

    pub fn total_rows(&self) -> u64 {
        self.total_rows.load(Ordering::Acquire)
    }

    pub fn num_cols(&self) -> u16 {
        self.num_cols
    }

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

    /// Caches a sealed page; Err (the spill error) when the pages cannot be brought
    /// within the budget
    fn insert_sealed_page(&self, page_id: u32, page: Arc<SlottedPage>) -> Result<()> {
        let mut cache = self.cache.lock();
        cache.put(page_id, page);
        self.evict_over_budget(&mut cache, Some(page_id))
    }

    /// Spills least recently used pages until the cached and active pages fit the byte
    /// budget. `keep` (the page just cached) is never evicted, even when it alone exceeds
    /// the budget, so a reader of an oversized row does not reload it on every access.
    /// A page is spilled before it leaves the cache, so a failed spill loses nothing.
    /// Returns the spill error when a spill failed while still over budget: that page stays
    /// cached, moved to most recently used so later rounds evict already-spilled pages first.
    fn evict_over_budget(&self, cache: &mut ResidentCache, keep: Option<u32>) -> Result<()> {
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
                    return Err(error);
                }
            }
            cache.pages.pop_lru();
            cache.bytes -= lru_page.heap_bytes();
        }
        Ok(())
    }

    /// Retrieve an Arc reference to the specified SlottedPage.
    /// Handles transparent LZ4 retrieval from disk if spilled.
    pub fn get_page(&self, page_id: u32) -> Result<Arc<SlottedPage>> {
        // 1. Check if it's the active page
        {
            let active = self.active_page.lock();
            if active.page_id == page_id {
                return Ok(Arc::clone(&active));
            }
        }

        // 2. Check LRU Cache
        {
            let mut cache = self.cache.lock();
            if let Some(page) = cache.pages.get(&page_id) {
                return Ok(Arc::clone(page));
            }
        }

        // 3. Cache Miss: Read from Disk Spiller
        let page = {
            let mut spiller = self.spiller.lock();
            spiller.read_page(page_id)?
        };

        let arc_page = Arc::new(page);

        // Put back into the LRU cache, then restore the byte budget. A failed spill is
        // logged; the reader still gets its page.
        {
            let mut cache = self.cache.lock();
            cache.put(page_id, Arc::clone(&arc_page));
            // The failure is already logged inside `evict_over_budget`
            let _ = self.evict_over_budget(&mut cache, Some(page_id));
        }

        Ok(arc_page)
    }

    /// Find the page ID and local row index within that page for a global row index
    pub fn locate_row(&self, global_row_idx: u64) -> Option<(u32, usize)> {
        let starts = self.page_row_starts.read();
        if starts.is_empty() || global_row_idx >= self.total_rows() {
            return None;
        }

        // Binary search the largest page_start <= global_row_idx
        let page_idx = match starts.binary_search(&global_row_idx) {
            Ok(idx) => idx,
            Err(idx) => idx.saturating_sub(1),
        };

        let page_start = starts[page_idx];
        let local_row = (global_row_idx - page_start) as usize;
        Some((page_idx as u32, local_row))
    }

    /// Get cell content copied as Vec<u8> (or None if NULL/out of bounds)
    pub fn get_cell(&self, global_row_idx: u64, col_idx: usize) -> Option<Vec<u8>> {
        let (page_id, local_row) = self.locate_row(global_row_idx)?;
        let page = self.get_page(page_id).ok()?;
        page.get_cell(local_row, col_idx).map(|s| s.to_vec())
    }

    /// Zero-copy access to a cell using a visitor callback closure
    pub fn with_cell<F, R>(&self, global_row_idx: u64, col_idx: usize, f: F) -> Option<R>
    where
        F: FnOnce(&[u8]) -> R,
    {
        let (page_id, local_row) = self.locate_row(global_row_idx)?;
        let page = self.get_page(page_id).ok()?;
        let slice = page.get_cell(local_row, col_idx)?;
        Some(f(slice))
    }

    /// Calls `f` with one row's cells after a single page lookup, for loops that read
    /// every cell of a row. As with `with_cell`, a row out of range or on a page that
    /// cannot be read shows every cell as None. Export code must use `try_with_row`, which
    /// reports those cases instead of turning them into SQL NULLs.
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

    /// Like `with_row`, but a row out of range or a page that cannot be read back (spill
    /// I/O error, missing index entry, LZ4 failure) is an error, so an export fails
    /// instead of writing unreadable rows as NULL.
    pub fn try_with_row<F, R>(&self, global_row_idx: u64, f: F) -> Result<R>
    where
        F: FnOnce(RowCells<'_>) -> R,
    {
        let (page_id, row) = self
            .locate_row(global_row_idx)
            .with_context(|| format!("row {global_row_idx} is past the end of the result"))?;
        let page = self
            .get_page(page_id)
            .with_context(|| format!("failed to read page {page_id} for row {global_row_idx}"))?;
        Ok(f(RowCells {
            page: Some(page.as_ref()),
            row,
        }))
    }

    /// Truncates the spill file so every spilled page that is not cached fails to read
    /// back, for testing how consumers handle an unreadable page. Only built for tests and
    /// for other crates' tests through the `test-util` feature.
    #[cfg(any(test, feature = "test-util"))]
    #[doc(hidden)]
    pub fn break_spill_file_for_test(&self) -> Result<()> {
        self.spiller.lock().truncate_file_for_test()
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slotted_page::PAGE_SIZE;
    use crate::types::DataType;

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
        assert!(
            first.heap_bytes() > budget,
            "the page alone exceeds the budget"
        );
        assert!(
            pager.resident_bytes() > budget,
            "the allowance applies here"
        );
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
        assert!(error.chain().nth(1).is_some(), "{error:#}");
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
        // A huge page count saturates instead of overflowing
        let pager = QueryResultPager::new(columns())
            .unwrap()
            .with_max_resident_pages(usize::MAX);
        assert_eq!(pager.max_resident_bytes, usize::MAX);
    }

    #[test]
    fn resident_cache_put_replacing_a_page_keeps_its_bytes_once() {
        let mut cache = ResidentCache {
            pages: LruCache::unbounded(),
            bytes: 0,
        };
        cache.put(0, Arc::new(SlottedPage::with_capacity(0, 1)));
        let second = Arc::new(SlottedPage::with_capacity(0, 1));
        let expected = second.heap_bytes();
        cache.put(0, second);
        assert_eq!(cache.pages.len(), 1);
        assert_eq!(cache.bytes, expected);
    }

    #[test]
    fn test_active_page_reads_share_one_allocation() {
        let pager = QueryResultPager::new(vec![ColumnMeta::new("id", DataType::Int8)]).unwrap();
        for i in 0..10u32 {
            pager
                .append_row(vec![Some(i.to_string().into_bytes())])
                .unwrap();
        }

        // Repeated reads of the active page must not copy the 64KB page
        let first = pager.get_page(0).unwrap();
        let second = pager.get_page(0).unwrap();
        assert!(Arc::ptr_eq(&first, &second));

        // A reader's snapshot stays stable while the writer keeps appending (copy-on-write)
        pager.append_row(vec![Some(b"10".to_vec())]).unwrap();
        assert_eq!(first.row_count, 10);
        assert_eq!(pager.get_page(0).unwrap().row_count, 11);
        assert_eq!(pager.get_cell(10, 0).unwrap(), b"10");
    }

    #[test]
    fn test_pager_spill_and_random_access() {
        let cols = vec![
            ColumnMeta::new("id", DataType::Int8),
            ColumnMeta::new("name", DataType::Text),
        ];

        // Use a tiny budget of 3 pages (active page included) to force aggressive disk spilling
        let pager = QueryResultPager::new(cols)
            .unwrap()
            .with_max_resident_pages(3);

        let num_rows = 5_000u64;
        for i in 0..num_rows {
            let id_str = i.to_string();
            let name_str = format!("user_{:06}", i);
            let row = vec![Some(id_str.as_bytes()), Some(name_str.as_bytes())];
            pager.append_row(row).unwrap();
        }

        assert_eq!(pager.total_rows(), num_rows);

        // Verify random access across both memory and spilled pages
        let check_indices = [0, 1, 100, 500, 1500, 3000, 4999];
        for &idx in &check_indices {
            let id_bytes = pager.get_cell(idx, 0).unwrap();
            let name_bytes = pager.get_cell(idx, 1).unwrap();

            assert_eq!(std::str::from_utf8(&id_bytes).unwrap(), idx.to_string());
            assert_eq!(
                std::str::from_utf8(&name_bytes).unwrap(),
                format!("user_{:06}", idx)
            );
        }
    }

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
        assert!(
            pager.spiller.lock().is_page_spilled(0),
            "page 0 must be read back from disk"
        );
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

    fn filled_mixed_pager() -> QueryResultPager {
        let pager = mixed_pager();
        for row in 0..MIXED_ROWS {
            pager
                .append_row([Some(mixed_text(row)), None, Some(Vec::new())])
                .unwrap();
        }
        pager
    }

    #[test]
    fn try_with_row_matches_with_row_on_readable_rows() {
        let pager = filled_mixed_pager();
        for row in mixed_probe_rows(&pager) {
            let cells = pager
                .try_with_row(row, |cells| {
                    (0..4)
                        .map(|col| cells.cell(col).map(<[u8]>::to_vec))
                        .collect::<Vec<_>>()
                })
                .unwrap();
            let expected: Vec<_> = (0..4).map(|col| pager.get_cell(row, col)).collect();
            assert_eq!(cells, expected, "row {row}");
        }
    }

    #[test]
    fn try_with_row_past_the_end_is_an_error() {
        let pager = filled_mixed_pager();
        let err = pager
            .try_with_row(MIXED_ROWS, |_| {
                unreachable!("no callback for a missing row")
            })
            .unwrap_err();
        assert!(
            err.to_string().contains(&MIXED_ROWS.to_string()),
            "error names the row: {err}"
        );
    }

    #[test]
    fn try_with_row_reports_an_unreadable_spilled_page_while_with_row_shows_none() {
        let pager = filled_mixed_pager();
        assert!(pager.spiller.lock().is_page_spilled(0));
        pager.break_spill_file_for_test().unwrap();

        let err = pager
            .try_with_row(0, |_| unreachable!("no callback for an unreadable page"))
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("row 0"),
            "error names the row: {err:#}"
        );

        // The infallible variant used by the grid selection keeps showing None
        let cells = pager.with_row(0, |cells| {
            (cells.cell(0).is_none(), cells.cell(2).is_none())
        });
        assert_eq!(cells, (true, true));
    }
}
