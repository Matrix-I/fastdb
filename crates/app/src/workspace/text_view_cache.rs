//! Text presentation of a result, built once per change of its inputs instead of every render.
//!
//! GPUI re-renders on every key press or hover, and formatting up to 2000 rows costs several
//! milliseconds, so `render_data_panel` asks the cache and only a changed key rebuilds.

use std::sync::{Arc, Weak};

use db_wire::QueryResultPager;
use ui_grid::VirtualDataGrid;

use super::data_panel::{MAX_TEXT_ROWS, format_text_presentation};

/// Horizontal estimate used to size the text body, in px per character.
const CHAR_WIDTH_PX: f32 = 7.5;
const BODY_PADDING_PX: f32 = 40.0;
const MIN_BODY_WIDTH_PX: f32 = 100.0;

/// What the Text view shows and what its Copy button copies.
#[derive(Debug)]
pub(super) struct TextView {
    /// Rendered lines joined by newlines; empty when there is nothing to show
    pub(super) body: Arc<str>,
    pub(super) width_px: f32,
    /// The displayed text, or the read error that the body reports instead
    pub(super) copy: Result<Arc<str>, String>,
}

/// Every value `format_text_presentation` reads. The pager is compared by identity because
/// `grid.pager` is assigned directly in places that bypass `set_pager`; a `Weak` keeps the
/// allocation reserved so a new pager can never reuse the address of a dropped one.
struct TextViewKey {
    pager: Option<Weak<QueryResultPager>>,
    /// Rows the formatter reads: the grid's row count (fetched plus inserted) up to the cap
    rows: usize,
    /// Staged edits and inserted rows; bumped by every change made through `stage`
    changeset_revision: u64,
    /// Visible columns in order; the grid keeps no revision counter for them
    columns: Vec<usize>,
}

impl TextViewKey {
    fn of(grid: &VirtualDataGrid) -> Self {
        Self {
            pager: grid.pager.as_ref().map(Arc::downgrade),
            rows: Self::rows_of(grid),
            changeset_revision: grid.changeset_revision(),
            columns: grid.display_columns().to_vec(),
        }
    }

    fn rows_of(grid: &VirtualDataGrid) -> usize {
        usize::try_from(grid.row_count())
            .unwrap_or(usize::MAX)
            .min(MAX_TEXT_ROWS)
    }

    /// Compares against the grid directly so a render that hits the cache allocates nothing.
    fn matches(&self, grid: &VirtualDataGrid) -> bool {
        let pager_matches = match (&self.pager, &grid.pager) {
            (Some(cached), Some(current)) => std::ptr::eq(cached.as_ptr(), Arc::as_ptr(current)),
            (None, None) => true,
            _ => false,
        };
        pager_matches
            && self.rows == Self::rows_of(grid)
            && self.changeset_revision == grid.changeset_revision()
            && self.columns == grid.display_columns()
    }
}

#[derive(Default)]
pub(crate) struct TextViewCache {
    entry: Option<(TextViewKey, Arc<TextView>)>,
}

impl TextViewCache {
    pub(super) fn get(&mut self, grid: &VirtualDataGrid) -> Arc<TextView> {
        if let Some((cached, view)) = &self.entry
            && cached.matches(grid)
        {
            return view.clone();
        }
        let key = TextViewKey::of(grid);
        let view = Arc::new(build(grid, key.rows));
        self.entry = Some((key, view.clone()));
        view
    }

    /// Drops the cached body, which can be tens of MB for a wide table, once Text is not shown.
    pub(super) fn release(&mut self) {
        self.entry = None;
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entry.is_none()
    }
}

fn build(grid: &VirtualDataGrid, rows: usize) -> TextView {
    let result = match &grid.pager {
        Some(pager) => {
            format_text_presentation(pager, &grid.changeset, grid.display_columns(), rows)
        }
        None => Ok(Vec::new()),
    };
    // The Copy button uses the same lines, so an unreadable page shows an error line and
    // fails the copy instead of copying NULLs.
    let (lines, copy) = match result {
        Ok(lines) => {
            let joined: Arc<str> = lines.join("\n").into();
            (lines, Ok(joined))
        }
        Err(error) => (vec![format!("Cannot read the result: {error}")], Err(error)),
    };
    let max_line_len = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let body = match &copy {
        Ok(joined) => joined.clone(),
        Err(_) => lines.join("\n").into(),
    };
    TextView {
        body,
        width_px: (max_line_len as f32 * CHAR_WIDTH_PX + BODY_PADDING_PX).max(MIN_BODY_WIDTH_PX),
        copy,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use db_wire::{ColumnMeta, DataType, QueryResultPager};
    use ui_core::theme::Theme;
    use ui_grid::VirtualDataGrid;

    use super::TextViewCache;

    fn pager_with(rows: &[(&str, &str)]) -> Arc<QueryResultPager> {
        let pager = Arc::new(
            QueryResultPager::new(vec![
                ColumnMeta::new("a", DataType::Text),
                ColumnMeta::new("b", DataType::Text),
            ])
            .unwrap(),
        );
        for (a, b) in rows {
            pager
                .append_row(vec![Some(a.as_bytes()), Some(b.as_bytes())])
                .unwrap();
        }
        pager
    }

    fn grid_with(pager: &Arc<QueryResultPager>) -> VirtualDataGrid {
        VirtualDataGrid::new(Some(pager.clone()), Theme::dark())
    }

    #[test]
    fn unchanged_inputs_reuse_the_cached_view() {
        let pager = pager_with(&[("x", "y")]);
        let grid = grid_with(&pager);
        let mut cache = TextViewCache::default();
        let first = cache.get(&grid);
        let second = cache.get(&grid);
        assert!(Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(&first.body, &second.body));
        assert_eq!(first.copy.as_deref().unwrap(), &*first.body);
        assert!(first.body.contains("x|y"));
    }

    #[test]
    fn a_new_pager_rebuilds_even_when_assigned_without_set_pager() {
        let mut grid = grid_with(&pager_with(&[("x", "y")]));
        let mut cache = TextViewCache::default();
        let first = cache.get(&grid);
        // Same revision, same columns, same row count: only the pager identity differs.
        grid.pager = Some(pager_with(&[("p", "q")]));
        let second = cache.get(&grid);
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(second.body.contains("p|q"));
        assert!(!second.body.contains("x|y"));
    }

    #[test]
    fn set_pager_rebuilds() {
        let mut grid = grid_with(&pager_with(&[("x", "y")]));
        let mut cache = TextViewCache::default();
        let first = cache.get(&grid);
        grid.set_pager(pager_with(&[("p", "q")]));
        let second = cache.get(&grid);
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(second.body.contains("p|q"));
    }

    #[test]
    fn rows_streamed_into_the_same_pager_rebuild() {
        let pager = pager_with(&[("x", "y")]);
        let grid = grid_with(&pager);
        let mut cache = TextViewCache::default();
        let first = cache.get(&grid);
        pager
            .append_row(vec![Some(b"n".as_slice()), Some(b"m")])
            .unwrap();
        let second = cache.get(&grid);
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(second.body.contains("n|m"));
    }

    #[test]
    fn rows_past_the_cap_do_not_rebuild() {
        let pager = pager_with(&[]);
        for i in 0..super::MAX_TEXT_ROWS {
            pager
                .append_row(vec![Some(i.to_string().as_bytes()), Some(b"v")])
                .unwrap();
        }
        let grid = grid_with(&pager);
        let mut cache = TextViewCache::default();
        let first = cache.get(&grid);
        pager
            .append_row(vec![Some(b"extra".as_slice()), Some(b"v")])
            .unwrap();
        let second = cache.get(&grid);
        assert!(Arc::ptr_eq(&first, &second));
        assert!(!second.body.contains("extra"));
    }

    #[test]
    fn hiding_or_moving_a_column_rebuilds() {
        let pager = pager_with(&[("x", "y")]);
        let mut grid = grid_with(&pager);
        let mut cache = TextViewCache::default();
        let first = cache.get(&grid);
        grid.move_column(0, true);
        let moved = cache.get(&grid);
        assert!(!Arc::ptr_eq(&first, &moved));
        assert!(moved.body.contains("y|x"));
        grid.hide_column(0);
        let hidden = cache.get(&grid);
        assert!(!Arc::ptr_eq(&moved, &hidden));
        assert!(!hidden.body.contains('x'));
    }

    #[test]
    fn a_staged_edit_rebuilds_and_is_what_gets_copied() {
        let pager = pager_with(&[("x", "y")]);
        let mut grid = grid_with(&pager);
        let mut cache = TextViewCache::default();
        let first = cache.get(&grid);
        grid.stage(|changeset| {
            changeset.set_cell(0, 0, Some(b"x".to_vec()), Some("edited".into()))
        });
        let second = cache.get(&grid);
        assert!(!Arc::ptr_eq(&first, &second));
        assert!(second.body.contains("edited"));
        assert_eq!(second.copy.as_deref().unwrap(), &*second.body);
    }

    #[test]
    fn an_unreadable_page_shows_the_error_and_stays_cached_until_the_key_changes() {
        let pager = Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("text", DataType::Text)])
                .unwrap()
                .with_max_resident_pages(2),
        );
        // About 1 KiB per row seals several 64 KiB pages, so page 0 spills.
        for row in 0..400u64 {
            pager
                .append_row([Some(format!("r{row:04}{}", "x".repeat(1000)))])
                .unwrap();
        }
        pager.break_spill_file_for_test().unwrap();
        let grid = grid_with(&pager);
        let mut cache = TextViewCache::default();

        let first = cache.get(&grid);
        assert!(
            first.body.starts_with("Cannot read the result:"),
            "{}",
            first.body
        );
        assert!(first.copy.is_err());
        let expected_width = (first.body.chars().count() as f32 * super::CHAR_WIDTH_PX
            + super::BODY_PADDING_PX)
            .max(super::MIN_BODY_WIDTH_PX);
        assert_eq!(first.width_px, expected_width);

        // A read error is not retried on every render; only a changed key rebuilds.
        let second = cache.get(&grid);
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn release_drops_the_cached_view() {
        let grid = grid_with(&pager_with(&[("x", "y")]));
        let mut cache = TextViewCache::default();
        assert!(cache.is_empty());
        let view = cache.get(&grid);
        assert!(!cache.is_empty());
        let weak = Arc::downgrade(&view);
        drop(view);
        cache.release();
        assert!(cache.is_empty());
        assert!(weak.upgrade().is_none());
        assert!(cache.get(&grid).body.contains("x|y"));
    }

    #[test]
    fn no_pager_shows_nothing() {
        let grid = VirtualDataGrid::new(None, Theme::dark());
        let mut cache = TextViewCache::default();
        let view = cache.get(&grid);
        assert!(view.body.is_empty());
        assert_eq!(view.copy.as_deref().unwrap(), "");
    }
}
