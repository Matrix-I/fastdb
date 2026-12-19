//! Full-source streaming export to CSV or SQL.
use super::csv::{CsvOptions, CsvWriter};
use crate::{DatabaseDriver, StreamEvent, sql::SqlDialect};
use anyhow::{Result, ensure};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use tokio::sync::watch;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullExportFormat {
    Csv,
    Sql,
}

pub struct FullExportSettings {
    pub format: FullExportFormat,
    pub csv_options: CsvOptions,
    pub target_table: String,
    pub dialect: SqlDialect,
}

#[allow(clippy::too_many_arguments)]
fn drain_rows(
    pager: &Option<Arc<mem_engine::QueryResultPager>>,
    total_rows: u64,
    read_rows: &mut u64,
    settings: &FullExportSettings,
    col_list: &str,
    csv_writer: &mut Option<CsvWriter<std::fs::File>>,
    sql_writer: &mut BufWriter<std::fs::File>,
    cancel: &watch::Receiver<bool>,
    progress: &watch::Sender<u64>,
) -> Result<()> {
    if let Some(p) = pager {
        let num_cols = p.num_cols() as usize;
        while *read_rows < total_rows {
            if *cancel.borrow() {
                anyhow::bail!("Export cancelled");
            }
            match settings.format {
                FullExportFormat::Csv => {
                    p.try_with_row(*read_rows, |row| -> Result<()> {
                        // Valid UTF-8 is borrowed from the page; other bytes become hex text
                        let cells: Vec<Option<std::borrow::Cow<'_, str>>> = (0..num_cols)
                            .map(|c| {
                                row.cell(c).map(|cell| match std::str::from_utf8(cell) {
                                    Ok(text) => std::borrow::Cow::Borrowed(text),
                                    Err(_) => std::borrow::Cow::Owned(crate::value::hex_text(cell)),
                                })
                            })
                            .collect();
                        let record_cells: Vec<Option<&str>> =
                            cells.iter().map(|cell| cell.as_deref()).collect();
                        if let Some(cw) = csv_writer {
                            cw.write_record(&record_cells)?;
                        }
                        Ok(())
                    })??;
                }
                FullExportFormat::Sql => {
                    writeln!(
                        sql_writer,
                        "INSERT INTO {} ({}) VALUES (",
                        settings.target_table, col_list
                    )?;
                    p.try_with_row(*read_rows, |row| -> Result<()> {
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
                    })??;
                    writeln!(sql_writer, ");")?;
                }
            }
            *read_rows += 1;
            progress.send_replace(*read_rows);
        }
    }
    Ok(())
}

struct AbortOnDrop(Option<tokio::task::JoinHandle<anyhow::Result<()>>>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

/// Streams all rows produced by an explicit query into an atomically replaced CSV or SQL file.
pub async fn run_full_export(
    driver: Arc<dyn DatabaseDriver>,
    sql: String,
    output_path: &Path,
    settings: FullExportSettings,
    cancel: watch::Receiver<bool>,
    progress: watch::Sender<u64>,
) -> Result<u64> {
    let output_path = output_path.to_path_buf();
    crate::run_on_shared_runtime(async move {
        ensure!(!*cancel.borrow(), "Export cancelled before start");
        let parent = output_path.parent().unwrap_or(Path::new("."));
        let temporary = tempfile::NamedTempFile::new_in(parent)?;
        let file_clone = temporary.as_file().try_clone()?;
        let mut sql_writer = BufWriter::new(file_clone);
        let (event_tx, event_rx) = flume::bounded(32);

        let query_task = tokio::spawn({
            let driver = driver.clone();
            let sql = sql.clone();
            async move { driver.execute_streaming(&sql, event_tx).await }
        });
        let mut query_task_guard = AbortOnDrop(Some(query_task));

        let mut pager: Option<Arc<mem_engine::QueryResultPager>> = None;
        let mut read_rows: u64 = 0;
        let mut csv_writer: Option<CsvWriter<std::fs::File>> = None;
        let mut col_list: String = String::new();
        let mut completed = false;

        while let Ok(event) = event_rx.recv_async().await {
            if *cancel.borrow() {
                anyhow::bail!("Export cancelled");
            }
            match event {
                StreamEvent::SchemaReady(p) => {
                    let cols = p.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
                    if settings.format == FullExportFormat::Csv {
                        let file = temporary.as_file().try_clone()?;
                        csv_writer =
                            Some(CsvWriter::new(file, settings.csv_options.clone(), &cols)?);
                    } else {
                        let col_names: Vec<String> = cols
                            .iter()
                            .map(|n| settings.dialect.quote_ident(n))
                            .collect();
                        col_list = col_names.join(", ");
                    }
                    pager = Some(p);
                }
                StreamEvent::PageAppended { total_rows } => {
                    drain_rows(
                        &pager,
                        total_rows,
                        &mut read_rows,
                        &settings,
                        &col_list,
                        &mut csv_writer,
                        &mut sql_writer,
                        &cancel,
                        &progress,
                    )?;
                }
                StreamEvent::Completed { total_rows, .. } => {
                    drain_rows(
                        &pager,
                        total_rows,
                        &mut read_rows,
                        &settings,
                        &col_list,
                        &mut csv_writer,
                        &mut sql_writer,
                        &cancel,
                        &progress,
                    )?;
                    completed = true;
                    break;
                }
                StreamEvent::Error(err) => {
                    anyhow::bail!("{err}");
                }
                _ => {}
            }
        }

        let query_res = query_task_guard.0.take().unwrap().await;
        match query_res {
            Ok(Err(err)) => anyhow::bail!("Source query failed: {err}"),
            Err(join_err) if !join_err.is_cancelled() => {
                anyhow::bail!("Source query task failed: {join_err}")
            }
            _ => {}
        }
        // A stream that ends early must not be persisted as a complete export
        anyhow::ensure!(completed, "Query stream closed before completion");

        if let Some(cw) = csv_writer {
            cw.finish()?;
        } else {
            sql_writer.flush()?;
        }
        temporary.as_file().sync_all()?;
        temporary.persist(output_path)?;
        Ok(read_rows)
    })
    .await
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{ColumnMeta, DataType, TableSummary};
    use async_trait::async_trait;
    use mem_engine::QueryResultPager;

    /// A source whose query result has 1 KiB text rows and whose spilled pages cannot be
    /// read back, so any consumer of row 0 must fail
    pub(in crate::transfer) struct BrokenSpillSource {
        pager: Arc<QueryResultPager>,
    }

    impl BrokenSpillSource {
        pub(in crate::transfer) fn new() -> Arc<Self> {
            let pager = QueryResultPager::new(vec![ColumnMeta::new("val", DataType::Text)])
                .unwrap()
                .with_max_resident_pages(2);
            for row in 0..300u32 {
                let text = format!("{row:06}-{}", "x".repeat(1024));
                pager.append_row([Some(text.into_bytes())]).unwrap();
            }
            pager.break_spill_file_for_test().unwrap();
            Arc::new(Self {
                pager: Arc::new(pager),
            })
        }
    }

    #[async_trait]
    impl DatabaseDriver for BrokenSpillSource {
        async fn ping(&self) -> Result<()> {
            unreachable!()
        }
        async fn execute_streaming(&self, _: &str, tx: flume::Sender<StreamEvent>) -> Result<()> {
            let total_rows = self.pager.total_rows();
            tx.send_async(StreamEvent::SchemaReady(self.pager.clone()))
                .await?;
            tx.send_async(StreamEvent::Completed {
                total_rows,
                elapsed_ms: 0,
            })
            .await?;
            Ok(())
        }
        async fn apply_row_changes(&self, _: &[String]) -> Result<u64> {
            unreachable!()
        }
        async fn cancel_active_query(&self) -> Result<()> {
            unreachable!()
        }
        async fn list_tables(&self) -> Result<Vec<TableSummary>> {
            unreachable!()
        }
        async fn list_columns(&self, _: &str, _: &str) -> Result<Vec<ColumnMeta>> {
            unreachable!()
        }
    }

    /// A source whose query ends cleanly without emitting any stream event
    pub(in crate::transfer) struct SilentSource;

    #[async_trait]
    impl DatabaseDriver for SilentSource {
        async fn ping(&self) -> Result<()> {
            unreachable!()
        }
        async fn execute_streaming(&self, _: &str, _: flume::Sender<StreamEvent>) -> Result<()> {
            Ok(())
        }
        async fn apply_row_changes(&self, _: &[String]) -> Result<u64> {
            unreachable!()
        }
        async fn cancel_active_query(&self) -> Result<()> {
            unreachable!()
        }
        async fn list_tables(&self) -> Result<Vec<TableSummary>> {
            unreachable!()
        }
        async fn list_columns(&self, _: &str, _: &str) -> Result<Vec<ColumnMeta>> {
            unreachable!()
        }
    }

    #[test]
    fn full_export_fails_when_the_stream_ends_without_completion_and_writes_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.out");
        let (_cancel_tx, cancel) = watch::channel(false);
        let (progress, _) = watch::channel(0);
        let settings = FullExportSettings {
            format: FullExportFormat::Csv,
            csv_options: CsvOptions::default(),
            target_table: "items".into(),
            dialect: SqlDialect(crate::DbDriverKind::Sqlite),
        };
        let result = crate::get_runtime().block_on(run_full_export(
            Arc::new(SilentSource),
            "SELECT 1".into(),
            &path,
            settings,
            cancel,
            progress,
        ));
        let err = result.unwrap_err();
        assert!(
            format!("{err:#}").contains("Query stream closed before completion"),
            "{err:#}"
        );
        assert!(!path.exists());
    }

    fn export_broken_source(format: FullExportFormat) -> (Result<u64>, bool) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.out");
        let (_cancel_tx, cancel) = watch::channel(false);
        let (progress, _) = watch::channel(0);
        let settings = FullExportSettings {
            format,
            csv_options: CsvOptions::default(),
            target_table: "items".into(),
            dialect: SqlDialect(crate::DbDriverKind::Sqlite),
        };
        let result = crate::get_runtime().block_on(run_full_export(
            BrokenSpillSource::new(),
            "SELECT val FROM items".into(),
            &path,
            settings,
            cancel,
            progress,
        ));
        (result, path.exists())
    }

    #[test]
    fn full_csv_export_fails_on_an_unreadable_spilled_page_and_writes_no_file() {
        let (result, written) = export_broken_source(FullExportFormat::Csv);
        let err = result.unwrap_err();
        assert!(format!("{err:#}").contains("row 0"), "{err:#}");
        assert!(!written, "a failed export must not create the destination");
    }

    #[test]
    fn full_sql_export_fails_on_an_unreadable_spilled_page_and_writes_no_file() {
        let (result, written) = export_broken_source(FullExportFormat::Sql);
        let err = result.unwrap_err();
        assert!(format!("{err:#}").contains("row 0"), "{err:#}");
        assert!(!written, "a failed export must not create the destination");
    }

    /// A source whose query task panics before emitting any event
    struct PanickingSource;

    #[async_trait]
    impl DatabaseDriver for PanickingSource {
        async fn ping(&self) -> Result<()> {
            unreachable!()
        }
        async fn execute_streaming(&self, _: &str, _: flume::Sender<StreamEvent>) -> Result<()> {
            panic!("driver exploded")
        }
        async fn apply_row_changes(&self, _: &[String]) -> Result<u64> {
            unreachable!()
        }
        async fn cancel_active_query(&self) -> Result<()> {
            unreachable!()
        }
        async fn list_tables(&self) -> Result<Vec<TableSummary>> {
            unreachable!()
        }
        async fn list_columns(&self, _: &str, _: &str) -> Result<Vec<ColumnMeta>> {
            unreachable!()
        }
    }

    #[test]
    fn full_export_fails_when_the_query_task_panics_and_writes_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("export.out");
        let (_cancel_tx, cancel) = watch::channel(false);
        let (progress, _) = watch::channel(0);
        let settings = FullExportSettings {
            format: FullExportFormat::Csv,
            csv_options: CsvOptions::default(),
            target_table: "items".into(),
            dialect: SqlDialect(crate::DbDriverKind::Sqlite),
        };
        let result = crate::get_runtime().block_on(run_full_export(
            Arc::new(PanickingSource),
            "SELECT 1".into(),
            &path,
            settings,
            cancel,
            progress,
        ));
        let err = result.unwrap_err();
        assert!(
            format!("{err:#}").contains("Source query task failed"),
            "{err:#}"
        );
        assert!(!path.exists());
    }
}
