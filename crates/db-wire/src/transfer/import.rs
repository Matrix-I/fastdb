//! Bounded CSV import on a run-owned destination session.
use super::{
    batch::{Batch, MAX_BATCH_ROWS, MAX_PARAMETERS},
    csv::{CsvOptions, CsvReader, MAX_RECORD_BYTES},
    mapping::{Mapping, Value},
    preview::csv_values,
};
use crate::{DataType, DatabaseDriver, script::ScriptSession};
use anyhow::{Result, anyhow, ensure};
use std::{io::Read, sync::Arc, time::Duration};
use tokio::sync::watch;

mod source {
    pub trait Sealed {}
    impl Sealed for std::fs::File {}
    impl<T: AsRef<[u8]>> Sealed for std::io::Cursor<T> {}
}

/// CSV input is a regular file or an in-memory buffer. Socket and pipe readers
/// cannot participate because their blocking reads cannot be cancelled safely.
pub trait CsvSource: Read + Send + source::Sealed {
    fn validate(&self) -> Result<()>;
}

impl CsvSource for std::fs::File {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.metadata()?.is_file(),
            "CSV source must be a regular file"
        );
        Ok(())
    }
}

impl<T: AsRef<[u8]> + Send> CsvSource for std::io::Cursor<T> {
    fn validate(&self) -> Result<()> {
        Ok(())
    }
}

type Record = Result<Option<InputRecord>>;

struct InputRecord {
    number: u64,
    fields: Vec<Value>,
    native_blob_columns: Option<Arc<[bool]>>,
}

struct TransferSource {
    pager: Arc<mem_engine::QueryResultPager>,
    native_blob_columns: Option<Arc<[bool]>>,
}

impl TransferSource {
    fn new(pager: Arc<mem_engine::QueryResultPager>) -> Self {
        let native_blob_columns: Vec<_> = pager
            .columns
            .iter()
            .map(|column| {
                // MySQL streams native BLOB bytes. PostgreSQL and ODBC stream hex text.
                column.data_type == DataType::Bytea
                    && matches!(
                        column.raw_type.as_deref(),
                        Some("tinyblob" | "blob" | "mediumblob" | "longblob")
                    )
            })
            .collect();
        Self {
            pager,
            native_blob_columns: native_blob_columns
                .contains(&true)
                .then(|| native_blob_columns.into()),
        }
    }
}

const STEP_TIMEOUT: Duration = Duration::from_secs(30);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Default)]
pub enum CommitPolicy {
    #[default]
    Atomic,
    PerBatch,
}

pub struct ImportSettings {
    pub schema: String,
    pub table: String,
    pub expected_object_id: Option<String>,
    pub csv: CsvOptions,
    pub mapping: Mapping,
    pub commit: CommitPolicy,
    pub skip_invalid_values: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportProgress {
    pub processed: u64,
    pub rejected: u64,
    pub committed: u64,
    pub committed_batches: u64,
}

#[derive(Debug, Default)]
pub struct ImportOutcome {
    pub progress: ImportProgress,
    pub error: Option<anyhow::Error>,
    pub cleanup_error: Option<anyhow::Error>,
    /// A problem that left the written data as reported, so the run still counts as a success
    pub warning: Option<anyhow::Error>,
    pub cancelled: bool,
    pub commit_unknown: bool,
}

pub struct ImportControl {
    cancel: watch::Sender<bool>,
    progress: watch::Sender<ImportProgress>,
}

impl Default for ImportControl {
    fn default() -> Self {
        Self {
            cancel: watch::channel(false).0,
            progress: watch::channel(ImportProgress::default()).0,
        }
    }
}

impl ImportControl {
    pub fn cancel(&self) {
        self.cancel.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    pub fn progress(&self) -> watch::Receiver<ImportProgress> {
        self.progress.subscribe()
    }

    async fn cancelled(&self) {
        let mut state = self.cancel.subscribe();
        let _ = state.wait_for(|cancelled| *cancelled).await;
    }

    async fn step<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        tokio::select! {
            biased;
            _ = self.cancelled() => Err(anyhow!("Import cancelled")),
            result = tokio::time::timeout(STEP_TIMEOUT, work) => result.map_err(|_| anyhow!("Import step timed out"))?,
        }
    }
}

/// The destination must acknowledge closure before the returned outcome is final.
pub async fn run_csv_import(
    driver: Arc<dyn DatabaseDriver>,
    input: impl CsvSource + 'static,
    settings: ImportSettings,
    control: Arc<ImportControl>,
) -> ImportOutcome {
    match crate::run_on_shared_runtime(async move {
        Ok(run_import(driver, input, settings, control).await)
    })
    .await
    {
        Ok(outcome) => outcome,
        Err(error) => ImportOutcome {
            error: Some(error),
            ..Default::default()
        },
    }
}

/// Transfer rows from a source database query to a destination table on a run-owned session.
pub async fn run_table_transfer(
    source_driver: Arc<dyn DatabaseDriver>,
    source_sql: String,
    dest_driver: Arc<dyn DatabaseDriver>,
    settings: ImportSettings,
    control: Arc<ImportControl>,
) -> ImportOutcome {
    match crate::run_on_shared_runtime(async move {
        Ok(run_transfer(source_driver, source_sql, dest_driver, settings, control).await)
    })
    .await
    {
        Ok(outcome) => outcome,
        Err(error) => ImportOutcome {
            error: Some(error),
            ..Default::default()
        },
    }
}

/// Sends the rows the source has appended up to `total_rows`; false once the writer is gone.
async fn drain_stream_rows(
    source: Option<&TransferSource>,
    total_rows: u64,
    read_rows: &mut u64,
    record_num: &mut u64,
    cancel: &ImportControl,
    sender: &flume::Sender<Record>,
) -> Result<bool> {
    if let Some(source) = source {
        let pager = &source.pager;
        let num_cols = usize::from(pager.num_cols());
        while *read_rows < total_rows {
            if *cancel.cancel.borrow() {
                break;
            }
            *record_num += 1;
            // An unreadable spilled page fails the transfer instead of sending NULLs
            let fields = pager.try_with_row(*read_rows, |row| {
                (0..num_cols)
                    .map(|column| match row.cell(column) {
                        None => Value::Null,
                        Some(bytes) => match std::str::from_utf8(bytes) {
                            Ok(s) => Value::Text(s.to_owned()),
                            Err(_) => Value::Binary(bytes.to_vec()),
                        },
                    })
                    .collect::<Vec<_>>()
            })?;
            *read_rows += 1;
            if sender
                .send_async(Ok(Some(InputRecord {
                    number: *record_num,
                    fields,
                    native_blob_columns: source.native_blob_columns.clone(),
                })))
                .await
                .is_err()
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// The source query task. Dropping it stops the query, as cancelling the transfer does.
struct SourceQuery(tokio::task::JoinHandle<Result<()>>);

impl SourceQuery {
    /// Stops the query task and waits until its future is dropped. The caller drops the event
    /// receiver first: abort cannot interrupt a driver blocked on a full event channel inside
    /// poll, but a dropped receiver fails that send. Blocking workers a driver spawned itself
    /// (SQLite, ODBC) are not stopped by this and may keep running after the task ends.
    async fn stop(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for SourceQuery {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How the source event stream ended.
enum SourceEnd {
    Completed,
    /// The driver closed the stream, or the transfer was cancelled
    Closed,
    /// The writer finished or failed, so nothing reads the remaining rows
    WriterGone,
}

async fn read_events(
    event_rx: &flume::Receiver<crate::StreamEvent>,
    writer_done: &mut tokio::sync::oneshot::Receiver<()>,
    query: &SourceQuery,
    cancel: &ImportControl,
    sender: &flume::Sender<Record>,
) -> Result<SourceEnd> {
    let mut source = None;
    let mut read_rows: u64 = 0;
    let mut record_num: u64 = 0;
    loop {
        let event = tokio::select! {
            biased;
            _ = &mut *writer_done => return Ok(SourceEnd::WriterGone),
            event = event_rx.recv_async() => match event {
                Ok(event) => event,
                Err(_) => return Ok(SourceEnd::Closed),
            },
        };
        if *cancel.cancel.borrow() {
            query.0.abort();
            return Ok(SourceEnd::Closed);
        }
        match event {
            crate::StreamEvent::SchemaReady(pager) => {
                source = Some(TransferSource::new(pager));
            }
            crate::StreamEvent::PageAppended { total_rows } => {
                if !drain_stream_rows(
                    source.as_ref(),
                    total_rows,
                    &mut read_rows,
                    &mut record_num,
                    cancel,
                    sender,
                )
                .await?
                {
                    return Ok(SourceEnd::WriterGone);
                }
            }
            crate::StreamEvent::Completed { total_rows, .. } => {
                if !drain_stream_rows(
                    source.as_ref(),
                    total_rows,
                    &mut read_rows,
                    &mut record_num,
                    cancel,
                    sender,
                )
                .await?
                {
                    return Ok(SourceEnd::WriterGone);
                }
                return Ok(SourceEnd::Completed);
            }
            crate::StreamEvent::Error(err) => return Err(anyhow!(err)),
            _ => {}
        }
    }
}

/// Streams the source query into `sender`, ending with the end-of-source marker only when the
/// whole result was read; every failure is sent down `sender` so it becomes the transfer's main
/// error instead of the receiver seeing the channel close. The query stops as soon as it fails
/// or `writer_done` resolves, instead of being read to the end. Returns a problem that did not
/// fail the transfer, for the outcome's warning.
async fn read_source(
    source_driver: Arc<dyn DatabaseDriver>,
    source_sql: String,
    cancel: &ImportControl,
    sender: &flume::Sender<Record>,
    mut writer_done: tokio::sync::oneshot::Receiver<()>,
) -> Option<anyhow::Error> {
    let (event_tx, event_rx) = flume::bounded(32);
    let query = SourceQuery(tokio::spawn(async move {
        source_driver.execute_streaming(&source_sql, event_tx).await
    }));
    let end = read_events(&event_rx, &mut writer_done, &query, cancel, sender).await;
    // Every path below waits for the query task, and only the receiver going away releases a
    // driver blocked sending an event
    drop(event_rx);
    let completed = match end {
        Ok(SourceEnd::WriterGone) => {
            query.stop().await;
            return None;
        }
        Err(error) => {
            // Stop the query at once: the send can wait on a busy writer while an async driver
            // keeps pulling rows. The writer still gets the cause before the reader waits for
            // the query to end.
            query.0.abort();
            let _ = sender.send_async(Err(error)).await;
            query.stop().await;
            return None;
        }
        Ok(SourceEnd::Completed) => true,
        Ok(SourceEnd::Closed) => false,
    };
    let (result, warning) = finish_source(query, completed, cancel, writer_done).await?;
    let _ = sender.send_async(result.map(|()| None)).await;
    warning
}

/// Waits for a query whose stream ended, failing the transfer unless the whole result was read.
/// Returns None once the writer is gone, which stops the query. The writer waits for this
/// result before it commits, so a query that does not return within CLEANUP_TIMEOUT (well under
/// the writer's STEP_TIMEOUT) is stopped instead; its rows were already read, so that is only a
/// warning (the second value) and the transfer's result stands.
async fn finish_source(
    mut query: SourceQuery,
    completed: bool,
    cancel: &ImportControl,
    mut writer_done: tokio::sync::oneshot::Receiver<()>,
) -> Option<(Result<()>, Option<anyhow::Error>)> {
    let joined = tokio::select! {
        biased;
        _ = &mut writer_done => None,
        joined = tokio::time::timeout(CLEANUP_TIMEOUT, &mut query.0) => Some(joined),
    };
    let (joined, warning) = match joined {
        None => {
            query.stop().await;
            return None;
        }
        Some(Ok(joined)) => (Some(joined), None),
        Some(Err(_)) => {
            // Dropping the query aborts it without waiting on a driver that may never yield
            drop(query);
            let error = anyhow!("Source query did not end after its result stream; stopped it");
            (None, Some(error))
        }
    };
    Some((source_end_result(joined, completed, cancel), warning))
}

/// The transfer's verdict on a source whose stream ended; `joined` is None when the query was
/// stopped because it did not return.
fn source_end_result(
    joined: Option<std::result::Result<Result<()>, tokio::task::JoinError>>,
    completed: bool,
    cancel: &ImportControl,
) -> Result<()> {
    // A driver may fail without a StreamEvent::Error; that must not look like a normal end
    match joined {
        Some(Ok(Err(error))) => return Err(error.context("Source query failed")),
        Some(Err(join_err)) if !join_err.is_cancelled() => {
            return Err(anyhow!("Source query task failed: {join_err}"));
        }
        _ => {}
    }
    // A stream that ends early must not commit a partial result as a complete transfer
    if !completed && !*cancel.cancel.borrow() {
        return Err(anyhow!("Query stream closed before completion"));
    }
    Ok(())
}

async fn run_transfer(
    source_driver: Arc<dyn DatabaseDriver>,
    source_sql: String,
    dest_driver: Arc<dyn DatabaseDriver>,
    settings: ImportSettings,
    control: Arc<ImportControl>,
) -> ImportOutcome {
    let mut outcome = ImportOutcome::default();
    if dest_driver.is_read_only() || !dest_driver.supports_transfer() {
        outcome.error = Some(anyhow!("Destination does not support transfer writes"));
        return outcome;
    }
    let session = match control.step(dest_driver.open_script_session()).await {
        Ok(session) => SessionGuard(session),
        Err(error) => {
            outcome.cancelled = *control.cancel.borrow();
            outcome.error = Some(error);
            return outcome;
        }
    };
    let (sender, records) = flume::bounded(1);
    let (writer_done_tx, writer_done) = tokio::sync::oneshot::channel();
    let cancel = control.clone();
    let mut reader = crate::get_runtime().spawn(async move {
        read_source(source_driver, source_sql, &cancel, &sender, writer_done).await
    });

    if let Err(error) = import(
        session.0.as_ref(),
        &records,
        settings,
        &control,
        &mut outcome,
    )
    .await
    {
        outcome.error = Some(error);
    }
    drop(records);
    // Whatever ended the write, the rest of the source is not needed
    drop(writer_done_tx);
    control.progress.send_replace(outcome.progress);
    outcome.cancelled = *control.cancel.borrow();
    outcome.cleanup_error = match tokio::time::timeout(CLEANUP_TIMEOUT, session.0.finish()).await {
        Ok(result) => result.err(),
        Err(_) => Some(anyhow!("Transfer session cleanup timed out")),
    };
    let reader_error = match tokio::time::timeout(CLEANUP_TIMEOUT, &mut reader).await {
        Ok(Ok(warning)) => {
            outcome.warning = warning;
            None
        }
        // A panicked reader drops the channel, so the receiver's "closed channel" is only a
        // symptom; the panic is the real cause
        Ok(Err(join_err)) if !join_err.is_cancelled() => {
            record_reader_panic(&mut outcome, &join_err);
            None
        }
        Ok(Err(join_err)) => Some(anyhow!("Source reader task failed: {join_err}")),
        Err(_) => {
            // Every reader wait that can outlast this timeout has already aborted its query, so
            // this only frees a reader still waiting on that query's task to end
            reader.abort();
            Some(anyhow!("Source reader cleanup timed out"))
        }
    };
    if outcome.cleanup_error.is_none() {
        outcome.cleanup_error = reader_error;
    }
    outcome
}

/// Files a reader panic as the transfer error when it is the cause, otherwise as the cleanup
/// error (never replacing one already set), so it is not dropped.
fn record_reader_panic(outcome: &mut ImportOutcome, panic: &dyn std::fmt::Display) {
    let error = anyhow!("Source reader task failed: {panic}");
    if reader_failure_is_the_cause(outcome) {
        outcome.error = Some(error);
    } else if outcome.cleanup_error.is_none() {
        outcome.cleanup_error = Some(error);
    }
}

/// Whether a panicked reader should become the transfer's error: not when an earlier
/// destination error or an unknown commit already explains the outcome, nor when the run
/// already committed; a closed channel is only the symptom of the reader dying.
fn reader_failure_is_the_cause(outcome: &ImportOutcome) -> bool {
    match &outcome.error {
        Some(error) => error.downcast_ref::<flume::RecvError>().is_some(),
        None => !outcome.commit_unknown && outcome.progress.committed_batches == 0,
    }
}

async fn run_import(
    driver: Arc<dyn DatabaseDriver>,
    input: impl CsvSource + 'static,
    settings: ImportSettings,
    control: Arc<ImportControl>,
) -> ImportOutcome {
    let mut outcome = ImportOutcome::default();
    if driver.is_read_only() || !driver.supports_transfer() {
        outcome.error = Some(anyhow!("Destination does not support transfer writes"));
        return outcome;
    }
    let session = match control.step(driver.open_script_session()).await {
        Ok(session) => SessionGuard(session),
        Err(error) => {
            outcome.cancelled = *control.cancel.borrow();
            outcome.error = Some(error);
            return outcome;
        }
    };
    let (sender, records) = flume::bounded(1);
    let options = settings.csv.clone();
    let reader = crate::get_runtime().spawn_blocking(move || {
        let read = || -> Result<()> {
            input.validate()?;
            let mut csv = CsvReader::new(input, options)?;
            while let Some(fields) = csv.next_record()? {
                if sender
                    .send(Ok(Some(InputRecord {
                        number: csv.record_number(),
                        fields: csv_values(fields),
                        native_blob_columns: None,
                    })))
                    .is_err()
                {
                    return Ok(());
                }
            }
            let _ = sender.send(Ok(None));
            Ok(())
        };
        if let Err(error) = read() {
            let _ = sender.send(Err(error));
        }
    });
    if let Err(error) = import(
        session.0.as_ref(),
        &records,
        settings,
        &control,
        &mut outcome,
    )
    .await
    {
        outcome.error = Some(error);
    }
    drop(records);
    control.progress.send_replace(outcome.progress);
    outcome.cancelled = *control.cancel.borrow();
    outcome.cleanup_error = match tokio::time::timeout(CLEANUP_TIMEOUT, session.0.finish()).await {
        Ok(result) => result.err(),
        Err(_) => Some(anyhow!("Import session cleanup timed out")),
    };
    // Dropping the receiver releases a producer waiting on backpressure.
    let reader_error = match tokio::time::timeout(CLEANUP_TIMEOUT, reader).await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(anyhow!("CSV reader worker failed: {error}")),
        Err(_) => Some(anyhow!("CSV reader cleanup timed out")),
    };
    if outcome.cleanup_error.is_none() {
        outcome.cleanup_error = reader_error;
    }
    outcome
}

struct SessionGuard(Arc<dyn ScriptSession>);
impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn import(
    session: &dyn ScriptSession,
    records: &flume::Receiver<Record>,
    settings: ImportSettings,
    control: &ImportControl,
    outcome: &mut ImportOutcome,
) -> Result<()> {
    let columns = settings
        .mapping
        .columns()
        .iter()
        .map(|column| column.target.name.clone())
        .collect::<Vec<_>>();
    let row_limit = MAX_BATCH_ROWS.min(MAX_PARAMETERS / columns.len());
    let mut rows = Vec::with_capacity(row_limit);
    let mut bytes = 0;
    let mut pending = (0, 0);
    loop {
        let next = control.step(async { records.recv_async().await? }).await?;
        let finished = next.is_none();
        let converted = if let Some(record) = next {
            outcome.progress.processed += 1;
            match settings.mapping.convert_record(
                &record.fields,
                record.native_blob_columns.as_deref().unwrap_or_default(),
            ) {
                Ok(row) => Some(row),
                Err(_) if settings.skip_invalid_values => {
                    outcome.progress.rejected += 1;
                    None
                }
                Err(error) => return Err(error.context(format!("CSV record {}", record.number))),
            }
        } else {
            None
        };
        let size = converted
            .as_ref()
            .map_or(0, |row| row.iter().map(Value::byte_len).sum::<usize>());
        if !rows.is_empty() && (finished || bytes + size > MAX_RECORD_BYTES) {
            write_batch(
                session,
                &settings,
                &columns,
                std::mem::take(&mut rows),
                control,
                outcome,
                &mut pending,
            )
            .await?;
            bytes = 0;
        }
        if let Some(row) = converted {
            rows.push(row);
            bytes += size;
            if rows.len() == row_limit {
                write_batch(
                    session,
                    &settings,
                    &columns,
                    std::mem::take(&mut rows),
                    control,
                    outcome,
                    &mut pending,
                )
                .await?;
                bytes = 0;
            }
        }
        control.progress.send_replace(outcome.progress);
        if finished {
            if pending.1 == 0 && outcome.progress.committed_batches == 0 {
                control
                    .step(
                        session.begin_transfer(
                            &settings.schema,
                            &settings.table,
                            settings.expected_object_id.as_deref(),
                            &settings
                                .mapping
                                .columns()
                                .iter()
                                .map(|mapping| mapping.target.clone())
                                .collect::<Vec<_>>(),
                        ),
                    )
                    .await?;
            }
            if pending.1 != 0 {
                commit(session, control, outcome, pending).await?;
            }
            return Ok(());
        }
    }
}

async fn write_batch(
    session: &dyn ScriptSession,
    settings: &ImportSettings,
    columns: &[String],
    rows: Vec<Vec<Value>>,
    control: &ImportControl,
    outcome: &mut ImportOutcome,
    pending: &mut (u64, u64),
) -> Result<()> {
    let batch = Batch::new(&settings.schema, &settings.table, columns.to_vec(), rows)?;
    if pending.1 == 0 {
        control
            .step(
                session.begin_transfer(
                    &settings.schema,
                    &settings.table,
                    settings.expected_object_id.as_deref(),
                    &settings
                        .mapping
                        .columns()
                        .iter()
                        .map(|mapping| mapping.target.clone())
                        .collect::<Vec<_>>(),
                ),
            )
            .await?;
    }
    let expected = batch.row_count();
    let inserted = control.step(session.insert_batch(batch)).await?;
    ensure!(
        inserted == expected,
        "Destination inserted {inserted} of {expected} rows"
    );
    pending.0 += inserted;
    pending.1 += 1;
    if matches!(settings.commit, CommitPolicy::PerBatch) {
        commit(session, control, outcome, *pending).await?;
        *pending = (0, 0);
    }
    Ok(())
}

async fn commit(
    session: &dyn ScriptSession,
    control: &ImportControl,
    outcome: &mut ImportOutcome,
    pending: (u64, u64),
) -> Result<()> {
    ensure!(!*control.cancel.borrow(), "Import cancelled before commit");
    outcome.commit_unknown = true;
    let (events, receiver) = flume::bounded(8);
    tokio::time::timeout(STEP_TIMEOUT, async {
        let (result, ()) = tokio::join!(session.execute_streaming("COMMIT", events), async {
            while receiver.recv_async().await.is_ok() {}
        });
        result
    })
    .await
    .map_err(|_| anyhow!("Commit acknowledgement timed out"))??;
    outcome.commit_unknown = false;
    outcome.progress.committed += pending.0;
    outcome.progress.committed_batches += pending.1;
    control.progress.send_replace(outcome.progress);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ColumnMeta, SqliteDriver,
        transfer::{
            export::tests::{BrokenSpillSource, SilentSource},
            mapping::{ColumnMapping, Conversion},
        },
    };

    #[test]
    fn transfer_fails_on_an_unreadable_spilled_source_page_and_writes_nothing() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT)")
                .await
                .unwrap();
            let settings = ImportSettings {
                schema: "main".into(),
                table: "items".into(),
                expected_object_id: None,
                csv: Default::default(),
                mapping: Mapping::new(
                    1,
                    vec![ColumnMapping {
                        source: 0,
                        target: ColumnMeta::new("val", DataType::Text),
                        conversion: Conversion::Text,
                    }],
                )
                .unwrap(),
                commit: CommitPolicy::Atomic,
                skip_invalid_values: false,
            };

            let outcome = run_table_transfer(
                BrokenSpillSource::new(),
                "SELECT val FROM items".into(),
                dest.clone(),
                settings,
                Arc::default(),
            )
            .await;

            let error = outcome.error.as_ref().expect("source reader error");
            assert!(format!("{error:#}").contains("row 0"), "{error:#}");
            assert!(
                !format!("{error:#}").contains("closed channel"),
                "{error:#}"
            );
            assert!(outcome.cleanup_error.is_none(), "{outcome:?}");
            assert_eq!(outcome.progress.committed, 0);
            let (_, rows, _) = dest.execute_query("SELECT val FROM items").await.unwrap();
            assert_eq!(rows, 0, "no unreadable row reaches the destination");
        });
    }

    /// A source whose query fails without emitting a stream event
    struct FailingSource;

    #[async_trait::async_trait]
    impl DatabaseDriver for FailingSource {
        async fn ping(&self) -> Result<()> {
            unreachable!()
        }
        async fn execute_streaming(
            &self,
            _: &str,
            _: flume::Sender<crate::StreamEvent>,
        ) -> Result<()> {
            Err(anyhow!("source connection lost"))
        }
        async fn apply_row_changes(&self, _: &[String]) -> Result<u64> {
            unreachable!()
        }
        async fn cancel_active_query(&self) -> Result<()> {
            unreachable!()
        }
        async fn list_tables(&self) -> Result<Vec<crate::TableSummary>> {
            unreachable!()
        }
        async fn list_columns(&self, _: &str, _: &str) -> Result<Vec<ColumnMeta>> {
            unreachable!()
        }
    }

    #[test]
    fn transfer_fails_when_the_source_query_errors_without_a_stream_event() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT)")
                .await
                .unwrap();
            let settings = ImportSettings {
                schema: "main".into(),
                table: "items".into(),
                expected_object_id: None,
                csv: Default::default(),
                mapping: Mapping::new(
                    1,
                    vec![ColumnMapping {
                        source: 0,
                        target: ColumnMeta::new("val", DataType::Text),
                        conversion: Conversion::Text,
                    }],
                )
                .unwrap(),
                commit: CommitPolicy::Atomic,
                skip_invalid_values: false,
            };

            let outcome = run_table_transfer(
                Arc::new(FailingSource),
                "SELECT val FROM items".into(),
                dest,
                settings,
                Arc::default(),
            )
            .await;

            let error = outcome.error.as_ref().expect("a failed source is an error");
            assert!(
                format!("{error:#}").contains("source connection lost"),
                "{error:#}"
            );
            assert!(outcome.cleanup_error.is_none(), "{outcome:?}");
        });
    }

    #[test]
    fn transfer_fails_when_the_source_stream_ends_without_completion() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT)")
                .await
                .unwrap();
            let settings = ImportSettings {
                schema: "main".into(),
                table: "items".into(),
                expected_object_id: None,
                csv: Default::default(),
                mapping: Mapping::new(
                    1,
                    vec![ColumnMapping {
                        source: 0,
                        target: ColumnMeta::new("val", DataType::Text),
                        conversion: Conversion::Text,
                    }],
                )
                .unwrap(),
                commit: CommitPolicy::Atomic,
                skip_invalid_values: false,
            };

            let outcome = run_table_transfer(
                Arc::new(SilentSource),
                "SELECT val FROM items".into(),
                dest,
                settings,
                Arc::default(),
            )
            .await;

            let error = outcome
                .error
                .as_ref()
                .expect("an unfinished source is an error");
            assert!(
                format!("{error:#}").contains("Query stream closed before completion"),
                "{error:#}"
            );
            assert_eq!(outcome.progress.committed, 0);
        });
    }

    /// A source that streams `rows` copies of `value`, optionally reports a stream error, and
    /// then never finishes on its own; `released` turns true once its query future is dropped
    struct StallingSource {
        rows: usize,
        value: &'static str,
        error: Option<&'static str>,
        released: Arc<std::sync::atomic::AtomicBool>,
    }

    struct Released(Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Released {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl StallingSource {
        fn new(rows: usize, value: &'static str, error: Option<&'static str>) -> Arc<Self> {
            Arc::new(Self {
                rows,
                value,
                error,
                released: Arc::default(),
            })
        }

        fn released(&self) -> bool {
            self.released.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl DatabaseDriver for StallingSource {
        async fn ping(&self) -> Result<()> {
            unreachable!()
        }
        async fn execute_streaming(
            &self,
            _: &str,
            tx: flume::Sender<crate::StreamEvent>,
        ) -> Result<()> {
            let _released = Released(self.released.clone());
            let pager = Arc::new(mem_engine::QueryResultPager::new(vec![ColumnMeta::new(
                "val",
                DataType::Text,
            )])?);
            for _ in 0..self.rows {
                pager.append_row([Some(self.value.as_bytes().to_vec())])?;
            }
            let total_rows = pager.total_rows();
            tx.send_async(crate::StreamEvent::SchemaReady(pager))
                .await?;
            if total_rows > 0 {
                tx.send_async(crate::StreamEvent::PageAppended { total_rows })
                    .await?;
            }
            if let Some(error) = self.error {
                tx.send_async(crate::StreamEvent::Error(error.into()))
                    .await?;
            }
            std::future::pending::<()>().await;
            unreachable!()
        }
        async fn apply_row_changes(&self, _: &[String]) -> Result<u64> {
            unreachable!()
        }
        async fn cancel_active_query(&self) -> Result<()> {
            unreachable!()
        }
        async fn list_tables(&self) -> Result<Vec<crate::TableSummary>> {
            unreachable!()
        }
        async fn list_columns(&self, _: &str, _: &str) -> Result<Vec<ColumnMeta>> {
            unreachable!()
        }
    }

    fn text_column_settings() -> ImportSettings {
        ImportSettings {
            schema: "main".into(),
            table: "items".into(),
            expected_object_id: None,
            csv: Default::default(),
            mapping: Mapping::new(
                1,
                vec![ColumnMapping {
                    source: 0,
                    target: ColumnMeta::new("val", DataType::Text),
                    conversion: Conversion::Text,
                }],
            )
            .unwrap(),
            commit: CommitPolicy::Atomic,
            skip_invalid_values: false,
        }
    }

    #[test]
    fn a_failed_write_stops_the_source_query_and_reports_the_write_error() {
        // One batch fills and fails while the source still has rows left to send, and again
        // when it has sent them all and is waiting on a query that has not finished
        for rows in [3 * MAX_BATCH_ROWS, MAX_BATCH_ROWS] {
            crate::get_runtime().block_on(async {
                let dest = Arc::new(SqliteDriver::new_memory());
                dest.execute_schema_ddl("CREATE TABLE items (val TEXT CHECK (val <> 'bad'))")
                    .await
                    .unwrap();
                let source = StallingSource::new(rows, "bad", None);

                let outcome = run_table_transfer(
                    source.clone(),
                    "SELECT val FROM items".into(),
                    dest.clone(),
                    text_column_settings(),
                    Arc::default(),
                )
                .await;

                let error = outcome.error.as_ref().expect("the write error");
                assert!(format!("{error:#}").contains("CHECK"), "{error:#}");
                assert!(outcome.cleanup_error.is_none(), "{rows}: {outcome:?}");
                assert!(source.released(), "{rows}: the source query is stopped");
                assert_eq!(outcome.progress.committed, 0);
                let (_, written, _) = dest.execute_query("SELECT val FROM items").await.unwrap();
                assert_eq!(written, 0);
            });
        }
    }

    #[test]
    fn a_source_stream_error_stops_the_source_query_and_keeps_its_message() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT)")
                .await
                .unwrap();
            let source = StallingSource::new(0, "", Some("source boom"));

            let outcome = run_table_transfer(
                source.clone(),
                "SELECT val FROM items".into(),
                dest,
                text_column_settings(),
                Arc::default(),
            )
            .await;

            let error = outcome.error.as_ref().expect("the source error");
            assert_eq!(format!("{error:#}"), "source boom");
            assert!(outcome.cleanup_error.is_none(), "{outcome:?}");
            assert!(
                source.released(),
                "the source query task is not left running"
            );
        });
    }

    /// A source that sends its events with blocking sends inside poll, as `RowSink::finish` and
    /// `report_error` do, so it stays blocked on a full event channel until the receiver is
    /// dropped. With `broken`, its rows sit on spilled pages that cannot be read back.
    struct BlockingSource {
        rows: usize,
        value: &'static str,
        broken: bool,
        events: usize,
        released: Arc<std::sync::atomic::AtomicBool>,
    }

    impl BlockingSource {
        fn new(rows: usize, value: &'static str, broken: bool, events: usize) -> Arc<Self> {
            Arc::new(Self {
                rows,
                value,
                broken,
                events,
                released: Arc::default(),
            })
        }

        fn released(&self) -> bool {
            self.released.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl DatabaseDriver for BlockingSource {
        async fn ping(&self) -> Result<()> {
            unreachable!()
        }
        async fn execute_streaming(
            &self,
            _: &str,
            tx: flume::Sender<crate::StreamEvent>,
        ) -> Result<()> {
            let _released = Released(self.released.clone());
            let mut pager =
                mem_engine::QueryResultPager::new(vec![ColumnMeta::new("val", DataType::Text)])?;
            if self.broken {
                pager = pager.with_max_resident_pages(2);
            }
            for row in 0..self.rows {
                let value = if self.broken {
                    format!("{row:06}-{}", "x".repeat(1024))
                } else {
                    self.value.to_owned()
                };
                pager.append_row([Some(value.into_bytes())])?;
            }
            if self.broken {
                pager.break_spill_file_for_test()?;
            }
            let total_rows = pager.total_rows();
            // `block_in_place` keeps the other tasks of this worker running, as a driver
            // blocked on one of the runtime's other workers would. A send fails only once the
            // receiver is dropped; the driver then just ends.
            let send = |event| tokio::task::block_in_place(|| tx.send(event)).is_ok();
            if !send(crate::StreamEvent::SchemaReady(Arc::new(pager))) {
                return Ok(());
            }
            for _ in 0..self.events {
                if !send(crate::StreamEvent::PageAppended { total_rows }) {
                    return Ok(());
                }
            }
            send(crate::StreamEvent::Completed {
                total_rows,
                elapsed_ms: 0,
            });
            Ok(())
        }
        async fn apply_row_changes(&self, _: &[String]) -> Result<u64> {
            unreachable!()
        }
        async fn cancel_active_query(&self) -> Result<()> {
            unreachable!()
        }
        async fn list_tables(&self) -> Result<Vec<crate::TableSummary>> {
            unreachable!()
        }
        async fn list_columns(&self, _: &str, _: &str) -> Result<Vec<ColumnMeta>> {
            unreachable!()
        }
    }

    /// More events than the reader's event channel holds, so the source blocks on a send
    const BLOCKING_EVENTS: usize = 100;

    #[test]
    fn a_failed_write_stops_a_source_blocked_on_a_full_event_channel() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT CHECK (val <> 'bad'))")
                .await
                .unwrap();
            let source = BlockingSource::new(3 * MAX_BATCH_ROWS, "bad", false, BLOCKING_EVENTS);

            let outcome = run_table_transfer(
                source.clone(),
                "SELECT val FROM items".into(),
                dest.clone(),
                text_column_settings(),
                Arc::default(),
            )
            .await;

            let error = outcome.error.as_ref().expect("the write error");
            assert!(format!("{error:#}").contains("CHECK"), "{error:#}");
            assert!(outcome.cleanup_error.is_none(), "{outcome:?}");
            assert!(source.released(), "the source query is stopped");
            let (_, written, _) = dest.execute_query("SELECT val FROM items").await.unwrap();
            assert_eq!(written, 0);
        });
    }

    #[test]
    fn an_unreadable_source_page_is_the_error_even_when_the_source_is_blocked() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT)")
                .await
                .unwrap();
            let source = BlockingSource::new(300, "", true, BLOCKING_EVENTS);

            let outcome = run_table_transfer(
                source.clone(),
                "SELECT val FROM items".into(),
                dest.clone(),
                text_column_settings(),
                Arc::default(),
            )
            .await;

            let error = outcome.error.as_ref().expect("the source error");
            assert!(format!("{error:#}").contains("row 0"), "{error:#}");
            assert!(outcome.cleanup_error.is_none(), "{outcome:?}");
            assert!(source.released(), "the source query is stopped");
            let (_, written, _) = dest.execute_query("SELECT val FROM items").await.unwrap();
            assert_eq!(written, 0);
        });
    }

    #[test]
    fn a_cancelled_read_stops_a_source_blocked_on_a_full_event_channel() {
        crate::get_runtime().block_on(async {
            let source = BlockingSource::new(1, "x", false, BLOCKING_EVENTS);
            let control = ImportControl::default();
            control.cancel();
            let (sender, _records) = flume::bounded(1);
            let (_writer_done_tx, writer_done) = tokio::sync::oneshot::channel();

            // Only a bound on the hang this test is about; a passing run returns at once
            let read = tokio::time::timeout(
                CLEANUP_TIMEOUT,
                read_source(
                    source.clone(),
                    String::new(),
                    &control,
                    &sender,
                    writer_done,
                ),
            )
            .await;

            assert!(read.is_ok(), "the cancelled reader returns");
            assert!(source.released(), "the source query is stopped");
        });
    }

    /// A source that sends its rows, then either Completed or an Error, and then never
    /// finishes; `released` resolves once its query future is dropped. With `hold`, it first
    /// blocks inside poll until the test releases it, so an abort cannot take effect until then.
    struct ParkedSource {
        rows: usize,
        error: Option<&'static str>,
        released: std::sync::Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        hold: std::sync::Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    }

    struct ReleasedSignal(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for ReleasedSignal {
        fn drop(&mut self) {
            if let Some(signal) = self.0.take() {
                let _ = signal.send(());
            }
        }
    }

    impl ParkedSource {
        fn new(
            rows: usize,
            error: Option<&'static str>,
        ) -> (Arc<Self>, tokio::sync::oneshot::Receiver<()>) {
            let (released, on_release) = tokio::sync::oneshot::channel();
            let source = Arc::new(Self {
                rows,
                error,
                released: std::sync::Mutex::new(Some(released)),
                hold: std::sync::Mutex::default(),
            });
            (source, on_release)
        }

        /// A completing source held inside poll until the returned sender is used or dropped
        fn held(
            rows: usize,
        ) -> (
            Arc<Self>,
            tokio::sync::oneshot::Receiver<()>,
            std::sync::mpsc::Sender<()>,
        ) {
            let (source, on_release) = Self::new(rows, None);
            let (release, hold) = std::sync::mpsc::channel();
            *source.hold.lock().unwrap() = Some(hold);
            (source, on_release, release)
        }
    }

    #[async_trait::async_trait]
    impl DatabaseDriver for ParkedSource {
        async fn ping(&self) -> Result<()> {
            unreachable!()
        }
        async fn execute_streaming(
            &self,
            _: &str,
            tx: flume::Sender<crate::StreamEvent>,
        ) -> Result<()> {
            let _released = ReleasedSignal(self.released.lock().unwrap().take());
            let pager = Arc::new(mem_engine::QueryResultPager::new(vec![ColumnMeta::new(
                "val",
                DataType::Text,
            )])?);
            for _ in 0..self.rows {
                pager.append_row([Some(b"bad".to_vec())])?;
            }
            let total_rows = pager.total_rows();
            tx.send_async(crate::StreamEvent::SchemaReady(pager))
                .await?;
            let last = match self.error {
                Some(error) => crate::StreamEvent::Error(error.into()),
                None => crate::StreamEvent::Completed {
                    total_rows,
                    elapsed_ms: 0,
                },
            };
            tx.send_async(last).await?;
            let hold = self.hold.lock().unwrap().take();
            if let Some(hold) = hold {
                let _ = tokio::task::block_in_place(|| hold.recv());
            }
            std::future::pending::<()>().await;
            unreachable!()
        }
        async fn apply_row_changes(&self, _: &[String]) -> Result<u64> {
            unreachable!()
        }
        async fn cancel_active_query(&self) -> Result<()> {
            unreachable!()
        }
        async fn list_tables(&self) -> Result<Vec<crate::TableSummary>> {
            unreachable!()
        }
        async fn list_columns(&self, _: &str, _: &str) -> Result<Vec<ColumnMeta>> {
            unreachable!()
        }
    }

    #[test]
    fn a_reader_stuck_after_cleanup_timeout_is_aborted_with_its_source_query() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT CHECK (val <> 'bad'))")
                .await
                .unwrap();
            // The write fails while the source query is blocked inside poll, so stopping the
            // query cannot finish and only the cleanup timeout ends the reader waiting on it
            let (source, on_release, release) = ParkedSource::held(MAX_BATCH_ROWS);

            let outcome = run_table_transfer(
                source,
                "SELECT val FROM items".into(),
                dest,
                text_column_settings(),
                Arc::default(),
            )
            .await;

            // The failed write stays the main error; the stuck reader is only a cleanup problem
            let error = outcome.error.as_ref().expect("the write error");
            assert!(format!("{error:#}").contains("CHECK"), "{error:#}");
            let cleanup = outcome
                .cleanup_error
                .as_ref()
                .expect("a reader cleanup error");
            assert!(
                format!("{cleanup:#}").contains("Source reader cleanup timed out"),
                "{cleanup:#}"
            );
            // The query was aborted, so it is dropped as soon as it yields again
            release.send(()).unwrap();
            // Only a bound on the leak this test is about; a passing run is released at once
            let released = tokio::time::timeout(CLEANUP_TIMEOUT, on_release).await;
            assert!(
                matches!(released, Ok(Ok(()))),
                "the timed-out reader's source query is dropped"
            );
        });
    }

    #[test]
    fn a_source_that_hangs_after_completing_still_commits_its_rows() {
        crate::get_runtime().block_on(async {
            let dest = Arc::new(SqliteDriver::new_memory());
            dest.execute_schema_ddl("CREATE TABLE items (val TEXT)")
                .await
                .unwrap();
            let (source, on_release) = ParkedSource::new(3, None);

            let outcome = run_table_transfer(
                source,
                "SELECT val FROM items".into(),
                dest.clone(),
                text_column_settings(),
                Arc::default(),
            )
            .await;

            // Every row was read, so the hung query is only a warning, not a failure
            assert!(outcome.error.is_none(), "{outcome:?}");
            assert!(outcome.cleanup_error.is_none(), "{outcome:?}");
            let warning = outcome.warning.as_ref().expect("a source warning");
            assert!(
                format!("{warning:#}").contains("Source query did not end after its result stream"),
                "{warning:#}"
            );
            assert_eq!(outcome.progress.processed, 3);
            let (_, written, _) = dest.execute_query("SELECT val FROM items").await.unwrap();
            assert_eq!(written, 3);
            // Only a bound on the leak this test is about; a passing run is released at once
            let released = tokio::time::timeout(CLEANUP_TIMEOUT, on_release).await;
            assert!(
                matches!(released, Ok(Ok(()))),
                "the hung source query is dropped"
            );
        });
    }

    #[test]
    fn a_source_error_stops_the_query_before_the_writer_takes_the_error() {
        crate::get_runtime().block_on(async {
            let (source, on_release) = ParkedSource::new(0, Some("source boom"));
            let (sender, records) = flume::bounded(1);
            // A full record channel holds the reader on its error send, as a busy writer does
            sender.send(Ok(None)).unwrap();
            let (_writer_done_tx, writer_done) = tokio::sync::oneshot::channel();
            let reader = tokio::spawn(async move {
                let control = ImportControl::default();
                read_source(source, String::new(), &control, &sender, writer_done).await;
            });

            // Only a bound on the wait this test is about; a passing run is released at once
            let released = tokio::time::timeout(CLEANUP_TIMEOUT, on_release).await;
            assert!(
                matches!(released, Ok(Ok(()))),
                "the source query stops while the writer is busy"
            );
            assert!(matches!(records.recv_async().await, Ok(Ok(None))));
            let error = records
                .recv_async()
                .await
                .unwrap()
                .err()
                .expect("the source error");
            assert_eq!(format!("{error:#}"), "source boom");
            reader.await.unwrap();
        });
    }

    #[test]
    fn a_reader_panic_does_not_hide_an_earlier_error_or_a_commit() {
        let outcome =
            |error: Option<anyhow::Error>, commit_unknown, committed_batches| ImportOutcome {
                progress: ImportProgress {
                    committed_batches,
                    ..Default::default()
                },
                error,
                commit_unknown,
                ..Default::default()
            };
        assert!(reader_failure_is_the_cause(&outcome(None, false, 0)));
        assert!(reader_failure_is_the_cause(&outcome(
            Some(anyhow::Error::new(flume::RecvError::Disconnected)),
            false,
            0
        )));
        assert!(!reader_failure_is_the_cause(&outcome(
            Some(anyhow!("destination write failed")),
            false,
            0
        )));
        assert!(!reader_failure_is_the_cause(&outcome(None, true, 0)));
        assert!(!reader_failure_is_the_cause(&outcome(None, false, 1)));
    }

    #[test]
    fn a_reader_panic_that_is_not_the_cause_lands_in_cleanup_error() {
        let mut outcome = ImportOutcome {
            error: Some(anyhow!("destination write failed")),
            ..Default::default()
        };
        record_reader_panic(&mut outcome, &"boom");
        assert!(format!("{:#}", outcome.error.as_ref().unwrap()).contains("destination write"));
        assert!(format!("{:#}", outcome.cleanup_error.as_ref().unwrap()).contains("boom"));

        let mut outcome = ImportOutcome {
            error: Some(anyhow!("destination write failed")),
            cleanup_error: Some(anyhow!("finish failed")),
            ..Default::default()
        };
        record_reader_panic(&mut outcome, &"boom");
        assert!(format!("{:#}", outcome.cleanup_error.as_ref().unwrap()).contains("finish failed"));

        let mut outcome = ImportOutcome::default();
        record_reader_panic(&mut outcome, &"boom");
        assert!(format!("{:#}", outcome.error.as_ref().unwrap()).contains("boom"));
        assert!(outcome.cleanup_error.is_none());
    }
}
