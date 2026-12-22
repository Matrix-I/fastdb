use std::time::{Duration, Instant};

use db_wire::QueryResultPager;

use super::*;
use std::path::PathBuf;

use super::sql_script::paged_select;

/// Rows fetched per round trip until the user picks another fetch size
pub const DEFAULT_FETCH_SIZE: usize = 200;

pub struct TabState {
    /// Stable identity, so async query results land in the right tab after tabs move or close
    pub id: u64,
    pub title: String,
    pub(super) catalog: super::catalog_panel::CatalogCache,
    pub(super) column_editor: Option<super::column_editor::ColumnEditor>,
    pub schema_name: Option<String>,
    pub table_name: Option<String>,
    pub filter_sql: String,
    pub(super) schema_stale: bool,
    pub filter_history: LineHistory,
    pub(super) filter_timeline: super::filter_timeline::FilterTimeline,
    pub(super) filter_spec: Option<db_wire::filter::FilterSpec>,
    pub active_subtab: TableSubTab,
    pub active_property_section: PropertySection,
    pub properties_header_collapsed: bool,
    pub properties_scroll: ScrollHandle,
    pub ddl_selected_all: bool,
    pub(super) diagram: super::diagram_model::DiagramState,
    pub(super) clipboard_request_id: u64,
    pub(super) paste_pending: bool,
    pub(super) reference_picker: Option<super::grid_references::ReferencePicker>,
    pub view_mode: DataViewMode,
    pub(super) record_view: Option<super::record_view::RecordView>,
    pub show_sql_dialog: bool,
    pub editor: SqlEditorView,
    pub(super) result_split: super::script_split::ScriptSplit,
    pub(crate) current_result: ResultState,
    pub(super) execution_log: super::execution_log::ExecutionLog,
    pub(super) show_execution_log: bool,
    pub(super) timeout_index: usize,
    pub(super) plan_file_busy: bool,
    pub plan_requested: bool,
    pub(super) requested_plan_provider: Option<DbDriverKind>,
    /// In a script tab, whether keys go to the editor rather than the result grid
    pub editor_focused: bool,
    /// File a script tab is saved to
    pub script_path: Option<PathBuf>,
    pub script_file_dialog_busy: bool,
    /// Saved connection a script tab runs on
    pub connection_id: Option<String>,
    /// Text last written to the script file, to tell whether the editor has unsaved changes
    pub saved_text: String,
    /// Editor revision last written to the file; `None` for a draft that was never saved there
    pub saved_revision: Option<u64>,
    pub(super) results: Vec<ResultState>,
    pub(super) active_result: usize,
    pub(super) tab_session: Arc<db_wire::script::TabSession>,
    pub(super) context_session: Option<ConnectionSession>,
    pub(super) transaction_state: String,
    /// The session closed while a transaction was open or failed, and no refusal has told
    /// the user yet. Rollback, or the user's own SQL in a script tab, also settles it.
    pub(super) lost_transaction: bool,
    pub(super) manual_transactions: bool,
    pub(super) session_isolation: Option<super::session_controls::IsolationLevel>,
    pub(super) script_status: Option<String>,
    pub(super) pending_statements: std::collections::VecDeque<String>,
    pub(super) show_history: bool,
    pub(super) query_history: Arc<Vec<String>>,
    pub(super) file_busy: bool,
    pub(super) export: super::export::ExportState,
    pub(super) saved_params: std::collections::HashMap<String, (sql_intel::ParamType, String)>,
    /// Set when SQL is started from the editor; taken when the run ends
    pub(super) run_source: Option<super::run_source::RunSource>,
}

const SCRIPT_RESULT_LIMIT: usize = 20;

/// The statement whose failure a result shows
pub(crate) struct FailedStatement {
    revision: u64,
    range: std::ops::Range<usize>,
    message: String,
}

pub(crate) struct ResultState {
    pub(crate) grid: VirtualDataGrid,
    /// Text view output, rebuilt only when the grid's inputs to it change
    pub(crate) text_view: super::text_view_cache::TextViewCache,
    pub(crate) fetch: FetchState,
    /// Statement used by fetch next for a script result.
    pub(crate) script_sql: Option<String>,
    pub(crate) last_error: Option<String>,
    pub(crate) failed_statement: Option<FailedStatement>,
    pub(crate) execution_time_ms: Option<u64>,
    pub(crate) affected_rows: Option<Option<u64>>,
    pub(crate) query_plan: Option<db_wire::query_plan::QueryPlan>,
    pub(crate) plan_comparison: Option<SharedString>,
    pub(crate) plan_scroll: ScrollHandle,
    pub(crate) show_plan: bool,
    pub(crate) query_edit_driver: Option<std::sync::Weak<dyn DatabaseDriver>>,
}

impl ResultState {
    fn empty(grid: VirtualDataGrid, fetch_size: usize) -> Self {
        Self {
            grid,
            text_view: Default::default(),
            fetch: FetchState {
                size: fetch_size,
                size_text: fetch_size.to_string(),
                ..FetchState::default()
            },
            script_sql: None,
            last_error: None,
            failed_statement: None,
            execution_time_ms: None,
            affected_rows: None,
            query_plan: None,
            plan_comparison: None,
            plan_scroll: ScrollHandle::new(),
            show_plan: false,
            query_edit_driver: None,
        }
    }
}

/// DBeaver-style incremental fetching: the first run reads `size` rows, and reaching the
/// end of the grid reads the next `size` rows with an OFFSET and appends them in place.
pub struct FetchState {
    /// Rows requested per round trip
    pub size: usize,
    /// Text of the fetch size box in the result footer
    pub size_text: String,
    pub size_history: LineHistory,
    /// The current result was read with our own LIMIT, so more chunks can follow
    pub paged: bool,
    /// The last chunk came back full, so the table may hold more rows
    pub has_more: bool,
    /// Set while a "fetch next" run copies its rows onto the end of the current result
    append: Option<AppendSource>,
    started_at: Option<Instant>,
    schema_ready_at: Option<Instant>,
    pub last: Option<FetchSummary>,
    /// Filter and header ordering the current result was started with, read by its next pages
    started_with: Option<(String, Vec<ui_grid::ColumnOrder>)>,
}

impl Default for FetchState {
    fn default() -> Self {
        Self {
            size: DEFAULT_FETCH_SIZE,
            size_text: DEFAULT_FETCH_SIZE.to_string(),
            size_history: LineHistory::new(),
            paged: false,
            has_more: false,
            append: None,
            started_at: None,
            schema_ready_at: None,
            last: None,
            started_with: None,
        }
    }
}

impl FetchState {
    /// Applies the fetch size box, falling back to the current size when it is empty or zero
    pub fn commit_size_text(&mut self) {
        match self.size_text.trim().parse::<usize>() {
            Ok(n) if n > 0 => self.size = n,
            _ => {}
        }
        self.size_text = self.size.to_string();
    }

    pub fn is_appending(&self) -> bool {
        self.append.is_some()
    }
}

/// Rows of a "fetch next" run, read into their own pager and copied onto the grid's pager
#[derive(Default)]
struct AppendSource {
    pager: Option<Arc<QueryResultPager>>,
    copied: u64,
}

/// Status line of the last completed fetch, as DBeaver shows it under the result
#[derive(Debug, Clone)]
pub struct FetchSummary {
    pub total_rows: u64,
    pub elapsed: Duration,
    pub fetch: Duration,
    pub finished_at: chrono::DateTime<chrono::Local>,
}

impl FetchSummary {
    pub fn message(&self) -> String {
        format!(
            "{} row(s) fetched - {:.3}s ({:.3}s fetch), on {} at {}",
            self.total_rows,
            self.elapsed.as_secs_f64(),
            self.fetch.as_secs_f64(),
            self.finished_at.format("%Y-%m-%d"),
            self.finished_at.format("%H:%M:%S"),
        )
    }
}

/// SQL reading one chunk of a script tab's statement from `offset`, and whether it is paged.
/// Statements that are not plain SELECTs run as written, in one go.
pub fn script_fetch_query(tab: &TabState, offset: u64) -> (String, bool) {
    let Some(ref statement) = tab.current_result.script_sql else {
        return (String::new(), false);
    };
    match paged_select(statement, tab.current_result.fetch.size, offset) {
        Some(sql) => (sql, true),
        None => (statement.clone(), false),
    }
}

/// Formats a row count with thousands separators: 1400 -> "1,400"
pub fn group_thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Outcome of applying one streaming event to a tab
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryStatus {
    Running { rows: u64 },
    Done { rows: u64, elapsed_ms: u64 },
    Failed(String),
}

impl TabState {
    /// Tab showing the rows of `schema.table`, opened on its Data sub-tab
    pub fn table(
        id: u64,
        schema: &str,
        table: &str,
        theme: Theme,
        cache: Arc<SchemaCache>,
    ) -> Self {
        let mut grid = VirtualDataGrid::new(None, theme.clone());
        grid.set_table_name(table);
        Self {
            title: table.to_string(),
            schema_name: Some(schema.to_string()),
            table_name: Some(table.to_string()),
            editor: SqlEditorView::new("", theme, Some(cache)),
            current_result: ResultState::empty(grid, DEFAULT_FETCH_SIZE),
            ..Self::blank(id)
        }
    }

    /// Tab editing the saved script `script`, whose file holds `text`; the editor has the keyboard
    pub fn script(
        id: u64,
        script: &ScriptFile,
        text: &str,
        theme: Theme,
        cache: Arc<SchemaCache>,
    ) -> Self {
        Self {
            title: script.name.clone(),
            editor: SqlEditorView::new(text, theme.clone(), Some(cache)),
            current_result: ResultState::empty(
                VirtualDataGrid::new(None, theme),
                DEFAULT_FETCH_SIZE,
            ),
            editor_focused: true,
            script_path: Some(script.path.clone()),
            connection_id: Some(script.connection_id.clone()),
            saved_text: text.to_string(),
            ..Self::blank(id)
        }
    }

    pub(super) fn database_script(
        id: u64,
        connection_id: String,
        database: String,
        kind: DbDriverKind,
        driver: Arc<dyn DatabaseDriver>,
        theme: Theme,
    ) -> Self {
        let session = ConnectionSession {
            kind,
            driver: Some(driver),
            ..ConnectionSession::default()
        };
        Self {
            title: format!("{database} · Temporary SQL"),
            editor: SqlEditorView::new("", theme.clone(), Some(session.schema_cache.clone())),
            current_result: ResultState::empty(
                VirtualDataGrid::new(None, theme),
                DEFAULT_FETCH_SIZE,
            ),
            editor_focused: true,
            connection_id: Some(connection_id),
            context_session: Some(session),
            ..Self::blank(id)
        }
    }

    /// Whether a script tab's editor holds changes not yet written to its file
    pub fn mark_saved(&mut self, revision: u64, text: String) {
        if self.saved_revision.is_none_or(|saved| revision >= saved) {
            self.saved_revision = Some(revision);
            self.saved_text = text;
        }
    }
    pub fn is_dirty(&self) -> bool {
        self.column_editor.as_ref().is_some_and(|c| c.dirty())
            || (self.script_path.is_some()
                && Some(self.editor.buffer.revision()) != self.saved_revision)
    }

    /// Whether this tab runs SQL typed in its editor rather than reading a table
    pub fn is_script(&self) -> bool {
        self.column_editor.is_none() && self.table_name.is_none()
    }

    /// Whether an in-place grid cell edit owns the keyboard: the Data sub-tab has an open
    /// cell editor, and in a script tab the SQL editor does not hold focus. Shared by the
    /// key router and the menu guard so they cannot diverge.
    pub(super) fn cell_edit_holds_keyboard(&self) -> bool {
        self.active_subtab == TableSubTab::Data
            && self.current_result.grid.editing_cell.is_some()
            && (!self.is_script() || !self.editor_focused)
    }

    pub(super) fn blank(id: u64) -> Self {
        Self {
            id,
            title: String::new(),
            column_editor: None,
            catalog: Default::default(),
            schema_name: None,
            table_name: None,
            filter_sql: String::new(),
            schema_stale: false,
            filter_history: Default::default(),
            filter_timeline: Default::default(),
            filter_spec: None,
            active_subtab: TableSubTab::Data,
            active_property_section: PropertySection::Columns,
            properties_header_collapsed: false,
            properties_scroll: ScrollHandle::new(),
            ddl_selected_all: false,
            diagram: Default::default(),
            clipboard_request_id: 0,
            paste_pending: false,
            reference_picker: None,
            view_mode: DataViewMode::Grid,
            record_view: None,
            show_sql_dialog: false,
            editor: SqlEditorView::new("", Theme::dark(), None),
            result_split: Default::default(),
            current_result: ResultState::empty(
                VirtualDataGrid::new(None, Theme::dark()),
                DEFAULT_FETCH_SIZE,
            ),
            execution_log: Default::default(),
            show_execution_log: false,
            timeout_index: 0,
            plan_file_busy: false,
            plan_requested: false,
            requested_plan_provider: None,
            editor_focused: false,
            script_path: None,
            script_file_dialog_busy: false,
            connection_id: None,
            saved_text: String::new(),
            saved_revision: Some(0),
            results: Vec::new(),
            active_result: 0,
            pending_statements: Default::default(),
            tab_session: Arc::default(),
            context_session: None,
            transaction_state: "Idle".into(),
            lost_transaction: false,
            manual_transactions: false,
            session_isolation: None,
            script_status: None,
            show_history: false,
            query_history: Arc::new(Vec::new()),
            file_busy: false,
            export: Default::default(),
            saved_params: Default::default(),
            run_source: None,
        }
    }

    pub(super) fn shows_script_results(&self) -> bool {
        self.result_count() > 0
    }

    pub(super) fn result_count(&self) -> usize {
        self.results.len() + usize::from(self.current_result.script_sql.is_some())
    }

    pub(super) fn show_record(&mut self, view: super::record_view::RecordView) {
        self.editor_focused = false;
        self.record_view = Some(view);
    }

    pub(super) fn close_record_view(&mut self) {
        self.record_view = None;
    }

    /// Every change of the data panel's view mode goes through here so that leaving Text
    /// releases the cached text of the current and the stored script results.
    pub(super) fn set_view_mode(&mut self, mode: DataViewMode) {
        if mode != DataViewMode::Text {
            self.current_result.text_view.release();
            for result in &mut self.results {
                result.text_view.release();
            }
        }
        self.view_mode = mode;
    }

    pub(super) fn select_result(&mut self, index: usize) {
        if index >= self.result_count() || index == self.active_result {
            return;
        }
        let grid = &self.current_result.grid;
        if grid.changeset.is_dirty() || grid.editing_cell.is_some() {
            self.current_result.last_error =
                Some("Save or Cancel result edits before switching results".into());
            return;
        }
        self.close_record_view();
        let from_left = index < self.active_result;
        let slot = if from_left { index } else { index - 1 };
        let old_slot = if from_left {
            self.active_result - 1
        } else {
            self.active_result
        };
        let next = self.results.remove(slot);
        let previous = std::mem::replace(&mut self.current_result, next);
        self.results.insert(old_slot, previous);
        self.active_result = index;
    }

    pub(super) fn close_result(&mut self, index: usize) {
        if index >= self.result_count() {
            return;
        }
        if index != self.active_result {
            let slot = if index < self.active_result {
                index
            } else {
                index - 1
            };
            self.results.remove(slot);
            if index < self.active_result {
                self.active_result -= 1;
            }
            return;
        }
        let grid = &self.current_result.grid;
        if grid.changeset.is_dirty() || grid.editing_cell.is_some() {
            self.current_result.last_error =
                Some("Save or Cancel result edits before closing results".into());
            return;
        }
        if self.result_count() > 1 {
            let neighbor = if index + 1 < self.result_count() {
                index + 1
            } else {
                index - 1
            };
            self.select_result(neighbor);
            self.close_result(index);
            return;
        }
        self.close_record_view();
        self.current_result = ResultState::empty(
            VirtualDataGrid::new(None, self.editor.theme.clone()),
            self.current_result.fetch.size,
        );
        self.active_result = 0;
    }

    pub(super) fn invalidate_dropped_object_results(&mut self) {
        self.schema_stale = true;
        self.current_result.fetch.has_more = false;
        self.current_result.query_edit_driver = None;
        for result in &mut self.results {
            result.fetch.has_more = false;
            result.query_edit_driver = None;
        }
    }

    pub(super) fn new_script_result(&mut self, sql: String) {
        self.close_record_view();
        let fetch_size = self.current_result.fetch.size;
        if self.current_result.script_sql.is_some() {
            let next = ResultState::empty(
                VirtualDataGrid::new(None, self.editor.theme.clone()),
                fetch_size,
            );
            let previous = std::mem::replace(&mut self.current_result, next);
            self.results
                .insert(self.active_result.min(self.results.len()), previous);
            // Bound retained grid metadata and spill files as well as row memory.
            if self.results.len() >= SCRIPT_RESULT_LIMIT {
                self.results.remove(0);
            }
        } else {
            self.current_result.fetch.size_text = fetch_size.to_string();
            self.current_result.query_edit_driver = None;
        }
        self.active_result = self.results.len();
        self.current_result.script_sql = Some(sql);
    }

    pub(super) fn statement_timeout(&self) -> Option<Duration> {
        let seconds = super::execution_log::TIMEOUT_SECONDS
            .get(self.timeout_index)
            .copied()
            .unwrap_or(0);
        (seconds > 0).then(|| Duration::from_secs(seconds))
    }

    /// Rows currently shown in the grid
    pub fn loaded_rows(&self) -> u64 {
        self.current_result
            .grid
            .pager
            .as_ref()
            .map(|p| p.total_rows())
            .unwrap_or(0)
    }

    /// Run intent belongs to the newly initialized result, not the previous one.
    /// `sql` stays executable for exports/reload while `logged_sql` hides bound values.
    pub(super) fn begin_session_statement(
        &mut self,
        sql: String,
        logged_sql: &str,
        plan_requested: bool,
    ) {
        self.execution_log.start(logged_sql);
        if let Some(source) = &mut self.run_source
            && source.revision == self.editor.buffer.revision()
        {
            source.start_statement(|| self.editor.buffer.text(), logged_sql, plan_requested);
        }
        self.new_script_result(sql);
        self.begin_fetch(false, false);
        self.plan_requested = plan_requested;
    }

    /// Remembers which part of the script Execute or Explain is about to run
    pub(super) fn track_active_statement(&mut self) {
        let revision = self.editor.buffer.revision();
        self.run_source = self
            .editor
            .active_statement_range()
            .map(|range| super::run_source::RunSource::new(revision, range));
    }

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

    /// Filter and header ordering of a table fetch starting at `offset`: a next page reads what
    /// the result was started with, not edits made in the filter bar since, so one grid never
    /// mixes rows of two filters.
    pub(super) fn table_fetch_source(&self, offset: u64) -> (&str, &[ui_grid::ColumnOrder]) {
        match &self.current_result.fetch.started_with {
            Some((filter, ordering)) if offset > 0 => (filter, ordering),
            _ => (&self.filter_sql, &self.current_result.grid.ordering),
        }
    }

    /// Marks the start of a run; `append` keeps the current rows and adds the new ones after them
    pub fn begin_fetch(&mut self, paged: bool, append: bool) {
        self.current_result.plan_comparison = None;
        self.current_result.affected_rows = None;
        self.current_result.execution_time_ms = None;
        self.current_result.query_plan = None;
        self.plan_requested = false;
        self.requested_plan_provider = None;
        self.current_result.show_plan = false;
        self.current_result.fetch.paged = paged;
        self.current_result.fetch.append = append.then(AppendSource::default);
        self.current_result.fetch.started_at = Some(Instant::now());
        self.current_result.fetch.schema_ready_at = None;
        self.current_result.last_error = None;
        if !append {
            self.current_result.fetch.started_with = Some((
                self.filter_sql.clone(),
                self.current_result.grid.ordering.clone(),
            ));
        }
    }

    /// Applies a streaming query event to this tab's grid
    pub fn apply_stream_event(&mut self, event: StreamEvent) -> QueryStatus {
        self.execution_log.apply(&event);
        match event {
            StreamEvent::CommandComplete { affected_rows } => {
                self.current_result.affected_rows = Some(affected_rows);
                QueryStatus::Running {
                    rows: self.loaded_rows(),
                }
            }
            StreamEvent::Notice(_) => QueryStatus::Running {
                rows: self.loaded_rows(),
            },
            StreamEvent::SchemaReady(pager) => {
                self.schema_stale = false;
                self.current_result.fetch.schema_ready_at = Some(Instant::now());
                if let Some(ref mut append) = self.current_result.fetch.append {
                    append.pager = Some(pager);
                } else {
                    self.close_record_view();
                    self.current_result.grid.refill_pager(pager);
                    if let Some(ref t_name) = self.table_name {
                        self.current_result.grid.set_table_name(t_name.clone());
                    }
                    self.current_result.execution_time_ms = None;
                }
                QueryStatus::Running {
                    rows: self.loaded_rows(),
                }
            }
            StreamEvent::PageAppended { .. } => {
                if let Err(e) = self.copy_appended_rows() {
                    return self.fail_fetch(e);
                }
                self.current_result.grid.on_rows_appended();
                QueryStatus::Running {
                    rows: self.loaded_rows(),
                }
            }
            StreamEvent::Completed {
                total_rows,
                elapsed_ms,
            } => {
                if let Some(source) = &mut self.run_source {
                    source.complete_statement();
                }
                if let Err(e) = self.copy_appended_rows() {
                    return self.fail_fetch(e);
                }
                self.current_result.grid.on_rows_appended();
                self.current_result.fetch.append = None;
                self.current_result.fetch.has_more = self.current_result.fetch.paged
                    && total_rows >= self.current_result.fetch.size as u64;
                self.current_result.execution_time_ms = Some(elapsed_ms);

                let now = Instant::now();
                let started = self.current_result.fetch.started_at.take().unwrap_or(now);
                let schema_ready = self
                    .current_result
                    .fetch
                    .schema_ready_at
                    .take()
                    .unwrap_or(started);
                let rows = self.loaded_rows();
                self.current_result.fetch.last = Some(FetchSummary {
                    total_rows: rows,
                    elapsed: now - started,
                    fetch: now - schema_ready,
                    finished_at: chrono::Local::now(),
                });
                if self.plan_requested {
                    self.plan_requested = false;
                    let provider = self.requested_plan_provider.take();
                    let parsed = self
                        .current_result
                        .grid
                        .pager
                        .as_ref()
                        .ok_or_else(|| anyhow::anyhow!("EXPLAIN returned no plan"))
                        .and_then(|pager| super::query_plan::parse_plan_for(provider, pager));
                    match parsed {
                        Ok(plan) => {
                            self.current_result.query_plan = Some(plan);
                            self.current_result.show_plan = true;
                        }
                        Err(error) => return self.fail_fetch(error.to_string()),
                    }
                }
                QueryStatus::Done { rows, elapsed_ms }
            }
            StreamEvent::Error(e) => self.fail_fetch(e),
        }
    }

    fn fail_fetch(&mut self, error: String) -> QueryStatus {
        self.requested_plan_provider = None;
        // Rows copied before the failure stay; the next scroll to the end retries from there
        self.pending_statements.clear();
        self.plan_requested = false;
        self.current_result.fetch.append = None;
        self.current_result.fetch.started_at = None;
        self.current_result.fetch.schema_ready_at = None;
        self.current_result.last_error = Some(error.clone());
        QueryStatus::Failed(error)
    }

    /// Copies rows that arrived in a "fetch next" pager onto the end of the grid's pager
    fn copy_appended_rows(&mut self) -> Result<(), String> {
        let Some(ref mut append) = self.current_result.fetch.append else {
            return Ok(());
        };
        let (Some(source), Some(target)) = (
            append.pager.as_ref(),
            self.current_result.grid.pager.as_ref(),
        ) else {
            return Ok(());
        };
        if source.num_cols() != target.num_cols()
            || source
                .columns
                .iter()
                .zip(&target.columns)
                .any(|(a, b)| a.name != b.name || a.data_type != b.data_type)
        {
            return Err(
                "The table's columns changed since the first fetch; run the query again."
                    .to_string(),
            );
        }
        let num_cols = source.num_cols() as usize;
        let available = source.total_rows();
        while append.copied < available {
            // An unreadable spilled source page fails the fetch instead of copying NULLs
            source
                .try_with_row(append.copied, |row| {
                    let cells: Vec<Option<&[u8]>> = (0..num_cols).map(|c| row.cell(c)).collect();
                    target.append_cells(&cells)
                })
                .and_then(|appended| appended)
                .map_err(|e| format!("{e:#}"))?;
            append.copied += 1;
        }
        Ok(())
    }
}

impl TabState {
    /// Every change of the transaction state goes through here, so that no lost transaction is
    /// missed. Only the PostgreSQL decisions read the flag.
    pub(super) fn set_transaction_state(&mut self, state: &str) {
        if state == "Session closed"
            && !matches!(self.transaction_state.as_str(), "Idle" | "Session closed")
        {
            self.lost_transaction = true;
        }
        self.transaction_state = state.into();
    }

    pub(super) fn finish_row_save(
        &mut self,
        saved: &ui_grid::Changeset,
        result: Result<u64, String>,
    ) -> bool {
        if let Err(error) = result {
            self.current_result.last_error = Some(format!("Could not save row changes: {error}"));
            return false;
        }
        if self.current_result.grid.changeset != *saved {
            return false;
        }
        self.current_result.last_error = None;
        self.current_result.grid.clear_saved_edits();
        self.close_record_view();
        true
    }

    /// Closes the in-place cell editor without saving typed text and drops any
    /// departure-guard error once no staged changes remain.
    pub(super) fn cancel_cell_edit(&mut self) {
        self.current_result.grid.editing_cell = None;
        super::data_edit::clear_stale_cell_read_error(self);
        super::data_edit::clear_pending_edit_guard_error(self);
    }

    /// Drops every staged edit on this tab and clears any departure-guard error.
    pub(super) fn discard_pending_edits(&mut self) {
        self.current_result.grid.editing_cell = None;
        if self.record_view.as_ref().is_some_and(|view| view.compact) {
            self.leave_record_view();
        }
        let had_rows = !self.current_result.grid.changeset.inserted_rows.is_empty();
        self.current_result
            .grid
            .stage(|changeset| changeset.clear());
        if had_rows {
            self.current_result.grid.selection.clear();
        }
        super::data_edit::clear_pending_edit_guard_error(self);
    }

    /// Undoes (`redo == false`) or redoes the last staged change and clears any
    /// departure-guard error if the changeset returns to clean.
    pub(super) fn step_pending_edits(&mut self, redo: bool) {
        if self.current_result.grid.step_staged_edits(redo)
            && self.record_view.as_ref().is_some_and(|view| view.compact)
        {
            self.leave_record_view();
        }
        super::data_edit::clear_pending_edit_guard_error(self);
    }
}
#[cfg(test)]
mod relocated_tests {
    #[test]
    fn test_property_sections_and_subtabs() {
        use crate::workspace::{PropertySection, TabState, TableSubTab};
        use ui_core::theme::Theme;

        let cache = std::sync::Arc::new(sql_intel::SchemaCache::new().unwrap());
        let mut tab = TabState::table(1, "public", "additionalInfo", Theme::dark(), cache);
        tab.active_subtab = TableSubTab::Properties;

        assert_eq!(tab.active_subtab, TableSubTab::Properties);
        assert_eq!(tab.active_property_section, PropertySection::Columns);
        assert!(!tab.properties_header_collapsed);
    }

    fn sample_table_tab() -> crate::workspace::TabState {
        use ui_core::theme::Theme;
        let cache = std::sync::Arc::new(sql_intel::SchemaCache::new().unwrap());
        crate::workspace::TabState::table(7, "public", "users", Theme::dark(), cache)
    }

    #[test]
    fn next_pages_read_the_filter_and_sort_the_result_started_with() {
        let mut tab = sample_table_tab();
        let started = vec![ui_grid::ColumnOrder {
            column: "id".into(),
            descending: true,
        }];
        tab.filter_sql = "a = 1".into();
        tab.current_result.grid.ordering = started.clone();
        tab.begin_fetch(true, false);
        // Edited after the first page, not yet run.
        tab.filter_sql = "b = 2".into();
        tab.current_result.grid.ordering.clear();
        assert_eq!(tab.table_fetch_source(50), ("a = 1", started.as_slice()));
        tab.begin_fetch(true, true);
        assert_eq!(tab.table_fetch_source(100), ("a = 1", started.as_slice()));
        // A new run starts from what is in the filter bar.
        assert_eq!(tab.table_fetch_source(0), ("b = 2", &[][..]));
        tab.begin_fetch(true, false);
        assert_eq!(tab.table_fetch_source(50), ("b = 2", &[][..]));
    }

    #[test]
    fn test_leaving_text_mode_releases_every_cached_text_view() {
        use crate::workspace::DataViewMode;
        use ui_core::theme::Theme;

        let mut tab = sample_table_tab();
        let stored = super::ResultState::empty(
            ui_grid::VirtualDataGrid::new(None, Theme::dark()),
            super::DEFAULT_FETCH_SIZE,
        );
        tab.results.push(stored);
        tab.set_view_mode(DataViewMode::Text);
        let current = tab.current_result.text_view.get(&tab.current_result.grid);
        let result = &mut tab.results[0];
        result.text_view.get(&result.grid);
        let weak = std::sync::Arc::downgrade(&current);
        drop(current);

        // Staying in Text keeps the cache; Grid releases both results' views.
        tab.set_view_mode(DataViewMode::Text);
        assert!(!tab.current_result.text_view.is_empty());
        tab.set_view_mode(DataViewMode::Grid);
        assert!(tab.current_result.text_view.is_empty());
        assert!(tab.results[0].text_view.is_empty());
        assert!(weak.upgrade().is_none());
    }

    fn sample_script_tab(text: &str) -> crate::workspace::TabState {
        use crate::workspace::{ScriptFile, TabState};
        use ui_core::theme::Theme;
        let cache = std::sync::Arc::new(sql_intel::SchemaCache::new().unwrap());
        let script = ScriptFile {
            path: std::path::PathBuf::from("/tmp/Script-4.sql"),
            connection_id: "pg".to_string(),
            name: "Script-4".to_string(),
            modified: std::time::SystemTime::now(),
            preview: String::new(),
        };
        TabState::script(3, &script, text, Theme::dark(), cache)
    }

    #[test]
    fn test_script_tab_title_text_and_dirty_flag_come_from_its_file() {
        let mut tab = sample_script_tab("SELECT 1;");
        assert_eq!(tab.title, "Script-4");
        assert_eq!(tab.connection_id.as_deref(), Some("pg"));
        assert_eq!(tab.editor.buffer.text(), "SELECT 1;");
        assert!(!tab.is_dirty());
        tab.editor.insert_text("\nSELECT 2;");
        assert!(tab.is_dirty());
        assert!(!sample_table_tab().is_dirty());
    }

    #[test]
    fn test_failed_run_keeps_its_message_until_the_next_run() {
        use db_wire::StreamEvent;

        let mut tab = sample_table_tab();
        tab.begin_fetch(true, false);
        tab.apply_stream_event(StreamEvent::Error(
            "relation \"users\" does not exist".to_string(),
        ));
        assert_eq!(
            tab.current_result.last_error.as_deref(),
            Some("relation \"users\" does not exist")
        );

        tab.begin_fetch(true, false);
        assert_eq!(tab.current_result.last_error, None);
    }

    #[test]
    fn test_script_fetch_query_pages_selects_and_runs_other_statements_as_written() {
        use crate::workspace::script_fetch_query;
        let mut tab = sample_script_tab("");
        tab.current_result.fetch.size = 100;

        tab.current_result.script_sql = Some("SELECT * FROM users;".to_string());
        assert_eq!(
            script_fetch_query(&tab, 0),
            (
                "SELECT * FROM (SELECT * FROM users\n) fastdb_page LIMIT 100".to_string(),
                true
            )
        );
        assert_eq!(
            script_fetch_query(&tab, 100).0,
            "SELECT * FROM (SELECT * FROM users\n) fastdb_page LIMIT 100 OFFSET 100"
        );

        tab.current_result.script_sql = Some("DELETE FROM users WHERE id = 1;".to_string());
        assert_eq!(
            script_fetch_query(&tab, 0),
            ("DELETE FROM users WHERE id = 1;".to_string(), false)
        );

        tab.current_result.script_sql = None;
        assert_eq!(script_fetch_query(&tab, 0), (String::new(), false));
    }

    #[test]
    fn script_result_panel_follows_execution_and_close_lifecycle() {
        let mut tab = super::TabState::blank(70);
        assert!(
            !tab.shows_script_results(),
            "unexecuted SQL must not show a result panel"
        );
        tab.new_script_result("SELECT 1 WHERE FALSE".into());
        assert!(
            tab.shows_script_results(),
            "a running or empty result must remain visible"
        );
        tab.new_script_result("DELETE FROM users WHERE FALSE".into());
        tab.close_result(1);
        assert!(
            tab.shows_script_results(),
            "retained results keep the panel visible"
        );
        tab.close_result(0);
        assert!(
            !tab.shows_script_results(),
            "closing the last result restores the full editor"
        );
    }

    #[test]
    fn script_results_remain_visible_for_empty_commands_errors_and_plans() {
        let mut tab = super::TabState::blank(71);
        tab.new_script_result("SELECT 1 WHERE FALSE".into());
        tab.apply_stream_event(db_wire::StreamEvent::SchemaReady(std::sync::Arc::new(
            db_wire::QueryResultPager::new(vec![db_wire::ColumnMeta::new(
                "id",
                db_wire::DataType::Int4,
            )])
            .unwrap(),
        )));
        assert_eq!(tab.current_result.grid.row_count(), 0);
        assert!(tab.shows_script_results());
        tab.new_script_result("DELETE FROM users WHERE FALSE".into());
        tab.apply_stream_event(db_wire::StreamEvent::CommandComplete {
            affected_rows: Some(0),
        });
        assert!(tab.shows_script_results());
        tab.apply_stream_event(db_wire::StreamEvent::Error("statement failed".into()));
        assert!(tab.shows_script_results());
        tab.new_script_result("EXPLAIN SELECT 1".into());
        tab.current_result.query_plan = Some(
            db_wire::query_plan::QueryPlan::parse(
                br#"[{"Plan":{"Node Type":"Result","Plan Rows":1}}]"#,
            )
            .unwrap(),
        );
        tab.current_result.show_plan = true;
        assert!(tab.shows_script_results());
        tab.result_split.editor_fraction = 0.65;
        tab.select_result(0);
        assert_eq!(tab.result_split.editor_fraction, 0.65);
    }

    fn open_cell_edit(tab: &mut crate::workspace::TabState) {
        tab.current_result.grid.editing_cell = Some(ui_grid::CellEdit {
            row: 0,
            col: 0,
            text: "typing".into(),
            caret: 6,
            anchor: None,
        });
    }

    #[test]
    fn cell_edit_holds_the_keyboard_only_for_an_open_edit_that_the_editor_does_not_own() {
        let mut table = sample_table_tab();
        assert!(!table.cell_edit_holds_keyboard());
        open_cell_edit(&mut table);
        assert!(table.cell_edit_holds_keyboard());
        table.active_subtab = crate::workspace::TableSubTab::Properties;
        assert!(!table.cell_edit_holds_keyboard());

        let mut script = sample_script_tab("");
        open_cell_edit(&mut script);
        assert!(script.editor_focused);
        assert!(!script.cell_edit_holds_keyboard());
        script.editor_focused = false;
        assert!(script.cell_edit_holds_keyboard());
    }

    #[test]
    fn test_script_tabs_start_empty_with_the_editor_focused() {
        let tab = sample_script_tab("");
        assert!(tab.is_script());
        assert!(tab.editor_focused);
        assert_eq!(tab.editor.buffer.text(), "");
        assert!(!sample_table_tab().is_script());
    }

    #[test]
    fn test_stream_events_fill_the_tab_grid_incrementally() {
        use crate::workspace::QueryStatus;
        use db_wire::{ColumnMeta, DataType, QueryResultPager, StreamEvent};
        use std::sync::Arc;

        let mut tab = sample_table_tab();
        let pager = Arc::new(
            QueryResultPager::new(vec![
                ColumnMeta::new("id", DataType::Int4),
                ColumnMeta::new("name", DataType::Text),
            ])
            .unwrap(),
        );

        // The grid shows the result as soon as the schema arrives
        assert_eq!(
            tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&pager))),
            QueryStatus::Running { rows: 0 }
        );
        assert!(Arc::ptr_eq(
            tab.current_result.grid.pager.as_ref().unwrap(),
            &pager
        ));
        assert_eq!(tab.current_result.grid.table_name, "users");

        pager
            .append_row(vec![
                Some(&b"1"[..]),
                Some(&b"a fairly long user name streamed in"[..]),
            ])
            .unwrap();
        pager.append_row(vec![Some(&b"2"[..]), None]).unwrap();
        assert_eq!(
            tab.apply_stream_event(StreamEvent::PageAppended { total_rows: 2 }),
            QueryStatus::Running { rows: 2 }
        );
        assert_eq!(tab.current_result.grid.width_sampled_rows, 2);

        assert_eq!(
            tab.apply_stream_event(StreamEvent::Completed {
                total_rows: 2,
                elapsed_ms: 15
            }),
            QueryStatus::Done {
                rows: 2,
                elapsed_ms: 15
            }
        );
        assert_eq!(tab.current_result.execution_time_ms, Some(15));
    }

    #[test]
    fn test_stream_error_before_schema_keeps_previous_result() {
        use crate::workspace::QueryStatus;
        use db_wire::{ColumnMeta, DataType, QueryResultPager, StreamEvent};
        use std::sync::Arc;

        let mut tab = sample_table_tab();
        let previous =
            Arc::new(QueryResultPager::new(vec![ColumnMeta::new("id", DataType::Int4)]).unwrap());
        tab.current_result.grid.set_pager(Arc::clone(&previous));

        assert_eq!(
            tab.apply_stream_event(StreamEvent::Error("relation does not exist".to_string())),
            QueryStatus::Failed("relation does not exist".to_string())
        );
        assert!(Arc::ptr_eq(
            tab.current_result.grid.pager.as_ref().unwrap(),
            &previous
        ));
    }

    #[test]
    fn test_fetch_next_appends_rows_to_the_current_result() {
        use crate::workspace::QueryStatus;
        use db_wire::{ColumnMeta, DataType, QueryResultPager, StreamEvent};
        use std::sync::Arc;

        let columns = || vec![ColumnMeta::new("id", DataType::Int4)];
        let mut tab = sample_table_tab();
        tab.current_result.fetch.size = 2;

        // First chunk comes back full, so more rows may follow
        let first = Arc::new(QueryResultPager::new(columns()).unwrap());
        tab.begin_fetch(true, false);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&first)));
        first.append_row(vec![Some(&b"1"[..])]).unwrap();
        first.append_row(vec![Some(&b"2"[..])]).unwrap();
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 2,
            elapsed_ms: 3,
        });
        assert!(tab.current_result.fetch.has_more);
        assert!(
            tab.current_result
                .fetch
                .last
                .as_ref()
                .unwrap()
                .message()
                .starts_with("2 row(s) fetched - ")
        );

        // The next chunk lands after the existing rows in the same pager
        let next = Arc::new(QueryResultPager::new(columns()).unwrap());
        tab.begin_fetch(true, true);
        assert_eq!(
            tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&next))),
            QueryStatus::Running { rows: 2 }
        );
        next.append_row(vec![Some(&b"3"[..])]).unwrap();
        assert_eq!(
            tab.apply_stream_event(StreamEvent::PageAppended { total_rows: 1 }),
            QueryStatus::Running { rows: 3 }
        );
        assert_eq!(
            tab.apply_stream_event(StreamEvent::Completed {
                total_rows: 1,
                elapsed_ms: 2
            }),
            QueryStatus::Done {
                rows: 3,
                elapsed_ms: 2
            }
        );

        assert!(Arc::ptr_eq(
            tab.current_result.grid.pager.as_ref().unwrap(),
            &first
        ));
        assert_eq!(first.get_cell(2, 0), Some(b"3".to_vec()));
        assert!(
            !tab.current_result.fetch.has_more,
            "a short chunk means the table is exhausted"
        );
        assert!(!tab.current_result.fetch.is_appending());
        assert!(
            tab.current_result
                .fetch
                .last
                .as_ref()
                .unwrap()
                .message()
                .starts_with("3 row(s) fetched - ")
        );
    }

    #[test]
    fn test_fetch_size_text_falls_back_to_current_size() {
        let mut tab = sample_table_tab();
        tab.current_result.fetch.size_text = "500".to_string();
        tab.current_result.fetch.commit_size_text();
        assert_eq!(tab.current_result.fetch.size, 500);

        tab.current_result.fetch.size_text = "0".to_string();
        tab.current_result.fetch.commit_size_text();
        assert_eq!(
            (
                tab.current_result.fetch.size,
                tab.current_result.fetch.size_text.as_str()
            ),
            (500, "500")
        );
    }

    #[test]
    fn test_row_counts_group_thousands() {
        use crate::workspace::group_thousands;
        assert_eq!(group_thousands(0), "0");
        assert_eq!(group_thousands(999), "999");
        assert_eq!(group_thousands(1400), "1,400");
        assert_eq!(group_thousands(1234567), "1,234,567");
    }
}

#[cfg(test)]
mod append_tests {
    use super::{QueryStatus, TabState};
    use db_wire::{ColumnMeta, DataType, QueryResultPager, StreamEvent};
    use std::sync::Arc;
    #[test]
    fn changed_schema_does_not_append_rows_to_an_existing_result() {
        let cache = Arc::new(sql_intel::SchemaCache::new().unwrap());
        let mut tab = TabState::table(1, "public", "t", ui_core::theme::Theme::dark(), cache);
        let old =
            Arc::new(QueryResultPager::new(vec![ColumnMeta::new("old", DataType::Text)]).unwrap());
        tab.current_result.grid.set_pager(old.clone());
        tab.begin_fetch(true, true);
        let new =
            Arc::new(QueryResultPager::new(vec![ColumnMeta::new("new", DataType::Text)]).unwrap());
        tab.apply_stream_event(StreamEvent::SchemaReady(new.clone()));
        new.append_row([Some(b"value".as_slice())]).unwrap();
        assert!(matches!(
            tab.apply_stream_event(StreamEvent::PageAppended { total_rows: 1 }),
            QueryStatus::Failed(_)
        ));
        assert_eq!(old.total_rows(), 0);
    }

    #[test]
    fn unreadable_spilled_fetch_page_fails_instead_of_appending_nulls() {
        let cache = Arc::new(sql_intel::SchemaCache::new().unwrap());
        let mut tab = TabState::table(1, "public", "t", ui_core::theme::Theme::dark(), cache);
        let columns = || vec![ColumnMeta::new("val", DataType::Text)];
        let old = Arc::new(QueryResultPager::new(columns()).unwrap());
        tab.current_result.grid.set_pager(old.clone());
        tab.begin_fetch(true, true);
        // 300 rows of about 1 KiB seal several pages; page 0 spills under a 2-page budget
        let next = Arc::new(
            QueryResultPager::new(columns())
                .unwrap()
                .with_max_resident_pages(2),
        );
        tab.apply_stream_event(StreamEvent::SchemaReady(next.clone()));
        for row in 0..300u32 {
            let text = format!("{row:06}-{}", "x".repeat(1024));
            next.append_row([Some(text.into_bytes())]).unwrap();
        }
        next.break_spill_file_for_test().unwrap();

        let status = tab.apply_stream_event(StreamEvent::PageAppended { total_rows: 300 });
        let QueryStatus::Failed(error) = status else {
            panic!("expected a failed fetch, got {status:?}");
        };
        assert!(error.contains("row 0"), "{error}");
        assert_eq!(old.total_rows(), 0, "no unreadable row is appended as NULL");
    }
}

#[cfg(test)]
mod save_revision_tests {
    use super::TabState;
    use std::sync::Arc;
    #[test]
    fn an_old_write_completion_does_not_mark_new_edits_saved() {
        let file = super::ScriptFile {
            path: "/tmp/revision-test.sql".into(),
            connection_id: "a".into(),
            name: "revision-test".into(),
            modified: std::time::SystemTime::now(),
            preview: String::new(),
        };
        let mut tab = TabState::script(
            1,
            &file,
            "",
            super::Theme::dark(),
            Arc::new(sql_intel::SchemaCache::new().unwrap()),
        );
        tab.editor.insert_text("old");
        let old_revision = tab.editor.buffer.revision();
        let old_text = tab.editor.buffer.text();
        tab.editor.insert_text("new");
        let latest = tab.editor.buffer.revision();
        let text = tab.editor.buffer.text();
        tab.mark_saved(old_revision, old_text.clone());
        assert!(tab.is_dirty());
        tab.mark_saved(latest, text);
        assert!(!tab.is_dirty());
        tab.mark_saved(old_revision, old_text);
        assert!(!tab.is_dirty());
        tab.editor.buffer.move_left();
        assert_eq!(tab.editor.buffer.revision(), latest);
        tab.editor.undo();
        assert!(tab.is_dirty());
    }
}

#[cfg(test)]
mod row_save_tests {
    #[test]
    fn failure_and_newer_edits_are_retained_until_a_matching_save_succeeds() {
        let mut tab = super::TabState::table(
            1,
            "s",
            "t",
            super::Theme::dark(),
            std::sync::Arc::new(sql_intel::SchemaCache::new().unwrap()),
        );
        tab.current_result
            .grid
            .changeset
            .set_cell(0, 0, None, Some("before".into()));
        let saved = tab.current_result.grid.changeset.clone();
        assert!(!tab.finish_row_save(&saved, Err("conflict".into())));
        assert!(tab.current_result.grid.changeset.is_dirty());
        assert!(
            tab.current_result
                .last_error
                .as_deref()
                .unwrap()
                .contains("conflict")
        );
        tab.current_result
            .grid
            .changeset
            .set_cell(0, 0, None, Some("newer".into()));
        assert!(!tab.finish_row_save(&saved, Ok(1)));
        assert!(tab.current_result.grid.changeset.is_dirty());
        let latest = tab.current_result.grid.changeset.clone();
        assert!(tab.finish_row_save(&latest, Ok(1)));
        assert!(!tab.current_result.grid.changeset.is_dirty());
        assert!(tab.current_result.last_error.is_none());
    }
}

#[cfg(test)]
mod script_result_tests {
    use super::{ColumnMeta, DataType, QueryResultPager, SchemaCache, ScriptFile, TabState, Theme};
    use std::sync::Arc;
    fn tab() -> TabState {
        TabState::script(
            1,
            &ScriptFile {
                path: "/tmp/results.sql".into(),
                connection_id: "a".into(),
                name: "results".into(),
                modified: std::time::SystemTime::now(),
                preview: String::new(),
            },
            "",
            Theme::dark(),
            Arc::new(SchemaCache::new().unwrap()),
        )
    }
    #[test]
    fn a_failed_statement_is_marked_until_the_text_changes_or_sql_runs_again() {
        use crate::workspace::run_source::RunSource;
        let mut tab = tab();
        tab.editor
            .buffer
            .replace_range(0, tab.editor.buffer.len(), "SELECT 1;\nSELECT x;");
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
        // The copy of the script goes with the run
        assert!(tab.run_source.is_none());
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
        tab.editor
            .buffer
            .replace_range(0, tab.editor.buffer.len(), "SELECT x");
        let revision = tab.editor.buffer.revision();
        tab.run_source = Some(RunSource::new(revision, 0..8));
        tab.begin_session_statement("SELECT x".into(), "SELECT x", false);
        tab.finish_failed_run("Script cancelled".into(), false);
        // The copy of the script goes with the run
        assert!(tab.run_source.is_none());
        assert_eq!(tab.failed_range(), None);
        assert_eq!(
            tab.current_result.last_error.as_deref(),
            Some("Script cancelled")
        );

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
        tab.editor
            .buffer
            .replace_range(0, tab.editor.buffer.len(), text);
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
        tab.editor
            .buffer
            .replace_range(0, tab.editor.buffer.len(), template);
        tab.run_source = Some(RunSource::new(
            tab.editor.buffer.revision(),
            0..template.len(),
        ));
        tab.begin_session_statement(
            "SELECT * FROM t WHERE id = 'secret'".into(),
            template,
            false,
        );
        tab.finish_failed_run("failed".into(), true);
        assert_eq!(tab.failed_range(), Some(0..template.len()));
    }

    #[test]
    fn a_failure_after_a_statement_finished_does_not_blame_that_statement() {
        use crate::workspace::run_source::RunSource;
        let mut tab = tab();
        tab.editor
            .buffer
            .replace_range(0, tab.editor.buffer.len(), "SELECT 1; SELECT 2");
        tab.run_source = Some(RunSource::new(tab.editor.buffer.revision(), 0..18));
        tab.begin_session_statement("SELECT 1".into(), "SELECT 1", false);
        tab.apply_stream_event(db_wire::StreamEvent::Completed {
            total_rows: 0,
            elapsed_ms: 0,
        });
        tab.finish_failed_run("Native transaction state is unknown".into(), true);
        assert_eq!(tab.failed_range(), None);
    }

    #[test]
    fn retained_results_move_the_whole_payload_and_keep_the_latest_twenty() {
        let mut tab = TabState::blank(1);
        for index in 0..20 {
            tab.new_script_result(format!("statement {index}"));
        }

        tab.select_result(1);
        let pager = Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("value", DataType::Text)]).unwrap(),
        );
        tab.current_result.grid.refill_pager(pager.clone());
        tab.current_result.fetch.size = 31;
        tab.current_result.fetch.size_text = "31".into();

        tab.new_script_result("statement 20".into());
        assert_eq!(tab.result_count(), 20);
        assert_eq!(tab.active_result, 19);
        assert_eq!(
            tab.current_result.script_sql.as_deref(),
            Some("statement 20")
        );
        assert_eq!(tab.current_result.fetch.size, 31);
        assert!(tab.current_result.grid.pager.is_none());

        tab.select_result(0);
        assert_eq!(
            tab.current_result.script_sql.as_deref(),
            Some("statement 1")
        );
        assert_eq!(tab.current_result.fetch.size, 31);
        assert!(Arc::ptr_eq(
            tab.current_result.grid.pager.as_ref().unwrap(),
            &pager,
        ));
        tab.close_result(0);
        assert_eq!(
            tab.current_result.script_sql.as_deref(),
            Some("statement 2")
        );

        for index in (1..tab.result_count()).rev() {
            tab.close_result(index);
        }
        tab.current_result.fetch.size = 43;
        tab.current_result.fetch.size_text = "uncommitted text".into();
        tab.close_result(0);
        assert_eq!(tab.result_count(), 0);
        assert_eq!(tab.active_result, 0);
        assert_eq!(tab.current_result.fetch.size, 43);
        assert_eq!(tab.current_result.fetch.size_text, "43");
        assert!(tab.current_result.grid.pager.is_none());
        assert!(tab.current_result.script_sql.is_none());
    }

    #[test]
    fn closing_results_preserves_selection_and_clears_the_last_result() {
        let mut tab = tab();
        for n in 0..4 {
            tab.new_script_result(format!("select {n}"));
        }
        tab.close_result(99);
        assert_eq!(tab.result_count(), 4);
        tab.close_result(1);
        assert_eq!(tab.active_result, 2);
        assert_eq!(tab.current_result.script_sql.as_deref(), Some("select 3"));
        tab.select_result(0);
        tab.close_result(2);
        assert_eq!(tab.active_result, 0);
        assert_eq!(tab.current_result.script_sql.as_deref(), Some("select 0"));
        tab.close_result(0);
        assert_eq!(tab.current_result.script_sql.as_deref(), Some("select 2"));
        tab.close_result(0);
        assert_eq!(tab.result_count(), 0);
        assert_eq!(tab.active_result, 0);
        assert!(tab.current_result.grid.pager.is_none());
        tab.new_script_result("select 4".into());
        assert_eq!(tab.result_count(), 1);
        assert_eq!(tab.current_result.script_sql.as_deref(), Some("select 4"));
    }

    #[test]
    fn closing_selected_last_result_selects_left_neighbor() {
        let mut tab = tab();
        tab.new_script_result("select 1".into());
        tab.new_script_result("select 2".into());
        tab.close_result(1);
        assert_eq!(tab.result_count(), 1);
        assert_eq!(tab.active_result, 0);
        assert_eq!(tab.current_result.script_sql.as_deref(), Some("select 1"));
        tab.current_result.grid.editing_cell = Some(ui_grid::CellEdit {
            row: 0,
            col: 0,
            text: "typing".into(),
            caret: 0,
            anchor: None,
        });
        tab.close_result(0);
        assert_eq!(tab.result_count(), 1);
        assert_eq!(
            tab.current_result.grid.editing_cell.as_ref().unwrap().text,
            "typing"
        );
        assert!(
            tab.current_result
                .last_error
                .as_deref()
                .unwrap()
                .contains("Save or Cancel")
        );
    }

    #[test]
    fn closing_active_result_preserves_unsaved_edits() {
        let mut tab = tab();
        tab.new_script_result("select 1".into());
        tab.current_result
            .grid
            .stage(|changes| changes.set_cell(0, 0, None, Some("pending".into())));
        tab.close_result(0);
        assert_eq!(tab.result_count(), 1);
        assert!(tab.current_result.grid.changeset.is_dirty());
        assert!(
            tab.current_result
                .last_error
                .as_deref()
                .unwrap()
                .contains("Save or Cancel")
        );
    }

    #[test]
    fn dropping_an_object_invalidates_both_current_and_retained_results() {
        let mut tab = tab();
        let driver: Arc<dyn db_wire::DatabaseDriver> =
            Arc::new(db_wire::SqliteDriver::new_memory());
        for sql in ["SELECT 1", "SELECT 2"] {
            tab.new_script_result(sql.into());
            tab.current_result.fetch.has_more = true;
            tab.current_result.query_edit_driver = Some(Arc::downgrade(&driver));
        }

        tab.invalidate_dropped_object_results();
        assert!(tab.schema_stale);
        assert!(!tab.current_result.fetch.has_more);
        assert!(tab.current_result.query_edit_driver.is_none());
        tab.select_result(0);
        assert_eq!(tab.current_result.script_sql.as_deref(), Some("SELECT 1"));
        assert!(!tab.current_result.fetch.has_more);
        assert!(tab.current_result.query_edit_driver.is_none());
    }

    #[test]
    fn staged_query_edits_block_result_switching_and_save_invalidates_rows() {
        let mut tab = tab();
        tab.new_script_result("SELECT 1".into());
        tab.new_script_result("SELECT 2".into());
        let selected = tab.active_result;
        tab.current_result
            .grid
            .stage(|changes| changes.set_cell(0, 0, None, Some("pending".into())));
        tab.select_result(0);
        assert_eq!(tab.active_result, selected);
        assert_eq!(tab.current_result.script_sql.as_deref(), Some("SELECT 2"));
        assert!(
            tab.current_result
                .last_error
                .as_deref()
                .unwrap()
                .contains("Save or Cancel")
        );
        let revision = tab.current_result.grid.changeset_revision();
        let saved = tab.current_result.grid.changeset.clone();
        assert!(tab.finish_row_save(&saved, Ok(1)));
        assert_ne!(tab.current_result.grid.changeset_revision(), revision);
        tab.select_result(0);
        assert_eq!(tab.active_result, 0);
    }

    #[test]
    fn sqlite_script_streams_individual_results_and_stops_after_an_error() {
        let driver = db_wire::create_driver(db_wire::ConnectionConfig {
            driver: db_wire::DbDriverKind::Sqlite,
            database: ":memory:".into(),
            ..Default::default()
        })
        .unwrap();
        let mut tab = tab();
        tab.pending_statements = sql_intel::split_script(
            "create table t (v text); insert into t values ('a;b'); select * from t; select missing from t; insert into t values ('must not run');"
        ).unwrap().into();
        while let Some(sql) = tab.pending_statements.pop_front() {
            tab.execution_log.start(&sql);
            tab.new_script_result(sql.clone());
            tab.begin_fetch(false, false);
            let (sender, receiver) = flume::unbounded();
            let _ = db_wire::get_runtime().block_on(driver.execute_streaming(&sql, sender));
            for event in receiver.drain() {
                tab.apply_stream_event(event);
            }
        }
        assert_eq!(tab.result_count(), 4);
        assert!(tab.current_result.last_error.is_some());
        assert!(!tab.current_result.fetch.has_more);
        tab.select_result(2);
        assert_eq!(tab.loaded_rows(), 1);
        assert!(tab.current_result.last_error.is_none());
        assert_eq!(
            tab.current_result
                .grid
                .pager
                .as_ref()
                .unwrap()
                .get_cell(0, 0)
                .as_deref(),
            Some(b"a;b".as_slice())
        );
        assert_eq!(tab.connection_id.as_deref(), Some("a"));
        let entries: Vec<_> = tab.execution_log.messages().collect();
        assert_eq!(entries.len(), 4);
        assert!(entries[1].contains("1 row(s) affected"));
        assert!(entries[2].contains("1 row(s) returned"));
        assert!(entries[3].contains("no such column: missing"));
        tab.select_result(1);
        assert_eq!(tab.current_result.affected_rows, Some(Some(1)));
        tab.select_result(2);
        assert_eq!(tab.current_result.affected_rows, None);
    }

    #[test]
    fn result_eviction_does_not_remove_tab_execution_feedback() {
        let mut tab = tab();
        assert!(tab.statement_timeout().is_none());
        tab.timeout_index = 2;
        assert_eq!(
            tab.statement_timeout(),
            Some(std::time::Duration::from_secs(30))
        );
        for n in 0..25 {
            let sql = format!("UPDATE t SET v = {n}");
            tab.begin_session_statement(sql.clone(), &sql, false);
            tab.apply_stream_event(db_wire::StreamEvent::CommandComplete {
                affected_rows: Some(n),
            });
            tab.apply_stream_event(db_wire::StreamEvent::Completed {
                total_rows: 0,
                elapsed_ms: 1,
            });
        }
        assert_eq!(tab.result_count(), 20);
        assert_eq!(tab.execution_log.messages().count(), 25);
        assert!(
            tab.execution_log
                .messages()
                .next()
                .unwrap()
                .contains("v = 0")
        );
        tab.select_result(0);
        assert_eq!(tab.current_result.affected_rows, Some(Some(5)));
    }

    #[test]
    fn result_switching_preserves_order_sql_errors_fetch_size_and_pagers() {
        let mut tab = tab();
        for n in 0..4 {
            tab.new_script_result(format!("select {n}"));
            tab.current_result.fetch.size = n + 10;
            tab.current_result.last_error = Some(n.to_string());
            let pager = Arc::new(
                QueryResultPager::new(vec![ColumnMeta::new(format!("col{n}"), DataType::Text)])
                    .unwrap(),
            );
            tab.current_result.grid.refill_pager(pager);
        }
        for index in [0, 3, 1, 2, 0, 2, 3] {
            tab.select_result(index);
            assert_eq!(
                tab.current_result.script_sql.as_deref(),
                Some(format!("select {index}").as_str())
            );
            assert_eq!(tab.current_result.fetch.size, index + 10);
            assert_eq!(
                tab.current_result.last_error.as_deref(),
                Some(index.to_string().as_str())
            );
            assert_eq!(
                tab.current_result.grid.pager.as_ref().unwrap().columns[0].name,
                format!("col{index}")
            );
        }
        tab.select_result(99);
        assert_eq!(tab.active_result, 3);
        for n in 0..30 {
            tab.new_script_result(format!("select {n}"));
        }
        assert_eq!(tab.result_count(), 20);
    }
}

#[cfg(test)]
mod query_plan_tests {
    use super::{QueryStatus, TabState};
    use db_wire::{ColumnMeta, DataType, QueryResultPager, StreamEvent};
    use std::sync::Arc;

    fn tab() -> TabState {
        TabState::blank(42)
    }

    #[test]
    fn plan_viewport_and_comparison_belong_to_each_result() {
        let mut tab = tab();
        tab.new_script_result("first plan".into());
        let first = gpui::point(gpui::px(-10.0), gpui::px(-200.0));
        tab.current_result.plan_scroll.set_offset(first);
        tab.current_result.plan_comparison = Some("first comparison".into());
        tab.new_script_result("second plan".into());
        assert_eq!(
            tab.current_result.plan_scroll.offset(),
            gpui::point(gpui::px(0.0), gpui::px(0.0))
        );
        let second = gpui::point(gpui::px(-20.0), gpui::px(-300.0));
        tab.current_result.plan_scroll.set_offset(second);
        tab.current_result.plan_comparison = Some("second comparison".into());
        tab.select_result(0);
        assert_eq!(tab.current_result.plan_scroll.offset(), first);
        assert_eq!(
            tab.current_result
                .plan_comparison
                .as_ref()
                .map(|text| text.to_string()),
            Some("first comparison".to_string())
        );
        tab.select_result(1);
        assert_eq!(tab.current_result.plan_scroll.offset(), second);
        assert_eq!(
            tab.current_result
                .plan_comparison
                .as_ref()
                .map(|text| text.to_string()),
            Some("second comparison".to_string())
        );
        tab.close_result(1);
        tab.close_result(0);
        assert!(tab.current_result.plan_comparison.is_none());
        assert_eq!(
            tab.current_result.plan_scroll.offset(),
            gpui::point(gpui::px(0.0), gpui::px(0.0))
        );
    }

    fn complete_plan(tab: &mut TabState, json: &[u8]) -> QueryStatus {
        let pager = Arc::new(
            QueryResultPager::new(vec![ColumnMeta::new("QUERY PLAN", DataType::Json)]).unwrap(),
        );
        pager.append_row([Some(json.to_vec())]).unwrap();
        tab.apply_stream_event(StreamEvent::SchemaReady(pager));
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 1,
            elapsed_ms: 2,
        })
    }

    #[test]
    fn session_plan_intent_survives_initialization_and_result_switching() {
        let mut tab = tab();
        tab.begin_session_statement(
            "EXPLAIN (FORMAT JSON) SELECT 1".into(),
            "EXPLAIN (FORMAT JSON) SELECT 1",
            true,
        );
        assert!(tab.plan_requested);
        assert!(matches!(
            complete_plan(&mut tab, br#"[{"Plan":{"Node Type":"Result"}}]"#),
            QueryStatus::Done { .. }
        ));
        assert!(tab.current_result.show_plan);
        tab.begin_session_statement("SELECT 2".into(), "SELECT 2", false);
        assert!(!tab.plan_requested);
        assert!(tab.current_result.query_plan.is_none());
        tab.select_result(0);
        assert!(tab.current_result.query_plan.is_some());
        tab.select_result(1);
        assert!(!tab.plan_requested);
        tab.begin_session_statement(
            "EXPLAIN SELECT missing".into(),
            "EXPLAIN SELECT missing",
            true,
        );
        tab.apply_stream_event(StreamEvent::Error("relation missing".into()));
        assert!(!tab.plan_requested);
        assert!(!tab.current_result.show_plan);
    }

    #[test]
    fn begin_session_statement_keeps_executable_sql_and_logs_template() {
        let mut tab = tab();
        tab.begin_session_statement(
            "SELECT * FROM items WHERE tag = 'secret_val'".into(),
            "SELECT * FROM items WHERE tag = :tag",
            false,
        );
        assert_eq!(
            tab.current_result.script_sql.as_deref(),
            Some("SELECT * FROM items WHERE tag = 'secret_val'")
        );
        let entry = tab.execution_log.messages().next().expect("logged entry");
        assert!(entry.contains(":tag"), "{entry}");
        assert!(!entry.contains("secret_val"));
    }

    #[test]
    fn completion_builds_plan_and_next_execution_clears_it() {
        let mut tab = tab();
        tab.begin_fetch(false, false);
        tab.plan_requested = true;
        let status = complete_plan(
            &mut tab,
            br#"[{"Plan":{"Node Type":"Result","Plan Rows":1}}]"#,
        );
        assert!(matches!(status, QueryStatus::Done { .. }));
        assert!(tab.current_result.query_plan.is_some());
        assert!(tab.current_result.show_plan);
        assert!(!tab.plan_requested);
        assert!(!tab.current_result.fetch.has_more);
        // The raw plan remains available without re-execution.
        assert_eq!(
            tab.current_result.grid.pager.as_ref().unwrap().total_rows(),
            1
        );
        tab.begin_fetch(true, false);
        assert!(tab.current_result.query_plan.is_none());
        assert!(!tab.current_result.show_plan);
        assert!(!tab.plan_requested);
    }

    #[test]
    fn switching_results_restores_the_matching_plan() {
        let mut tab = tab();
        tab.new_script_result("EXPLAIN (FORMAT JSON) SELECT 1".into());
        tab.begin_fetch(false, false);
        tab.plan_requested = true;
        complete_plan(&mut tab, br#"[{"Plan":{"Node Type":"Result"}}]"#);
        tab.new_script_result("SELECT 2".into());
        tab.begin_fetch(false, false);
        assert!(tab.current_result.query_plan.is_none());
        assert!(!tab.current_result.show_plan);
        tab.select_result(0);
        assert!(tab.current_result.query_plan.is_some());
        assert!(tab.current_result.show_plan);
        tab.select_result(1);
        assert!(tab.current_result.query_plan.is_none());
        assert!(!tab.current_result.show_plan);
    }

    #[test]
    fn failed_and_malformed_plans_do_not_leave_pending_state() {
        let mut tab = tab();
        tab.begin_fetch(false, false);
        tab.plan_requested = true;
        assert!(matches!(
            complete_plan(&mut tab, b"{}"),
            QueryStatus::Failed(_)
        ));
        assert!(tab.current_result.query_plan.is_none());
        assert!(!tab.plan_requested);
        assert!(tab.current_result.last_error.is_some());
        tab.begin_fetch(false, false);
        tab.plan_requested = true;
        tab.apply_stream_event(StreamEvent::Error("cancelled".into()));
        assert!(!tab.plan_requested);
        assert!(!tab.current_result.show_plan);
    }
}
