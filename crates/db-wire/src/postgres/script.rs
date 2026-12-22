use super::transaction_state::{StatementKind, TransactionState};
use super::*;
use crate::script::ScriptSession;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio_postgres::error::Severity;

/// Reported when the server answers COMMIT by rolling back a transaction that had already failed.
const FAILED_COMMIT_ERROR: &str =
    "The transaction had already failed, so the server rolled it back; its changes were not saved";

pub(super) struct PostgresScriptSession {
    client: tokio::sync::Mutex<Option<Client>>,
    cancellation: PgCancellation,
    notices: NoticeTarget,
    read_only: bool,
    transfer_relation: std::sync::atomic::AtomicU32,
    transaction: Mutex<TransactionState>,
    /// Set for good once the connection is lost, which also ends any transaction.
    closed: AtomicBool,
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl PostgresScriptSession {
    pub(super) fn new(
        connection: EstablishedConnection,
        notices: NoticeTarget,
        read_only: bool,
    ) -> Self {
        Self {
            client: tokio::sync::Mutex::new(Some(connection.client)),
            cancellation: connection.cancellation,
            notices,
            read_only,
            transfer_relation: std::sync::atomic::AtomicU32::new(0),
            transaction: Mutex::new(TransactionState::Idle),
            closed: AtomicBool::new(false),
            task: Mutex::new(Some(connection.task)),
        }
    }

    fn record_success(&self, kind: StatementKind) {
        let mut state = self.transaction.lock();
        *state = state.after_success(kind);
    }

    fn record_error(&self, client: &Client, error: &anyhow::Error) {
        let error = error.downcast_ref::<tokio_postgres::Error>();
        if connection_lost(client, error) {
            self.closed.store(true, Ordering::SeqCst);
            return;
        }
        let mut state = self.transaction.lock();
        *state = state.after_error(error.and_then(tokio_postgres::Error::code));
    }

    /// Records the error of a statement that was sent, and asks the server for the state where
    /// the error alone does not tell it.
    async fn record_statement_error(
        &self,
        client: &Client,
        kind: StatementKind,
        error: &anyhow::Error,
    ) {
        self.record_error(client, error);
        let unknown = match *self.transaction.lock() {
            TransactionState::Idle => false,
            // Still active means a client-side error, which may have hidden one of the server.
            TransactionState::Active => true,
            // The error code does not tell whether a failed commit ended the transaction.
            TransactionState::Failed => matches!(kind, StatementKind::Commit { .. }),
        };
        if unknown && !self.is_closed() {
            self.probe_transaction(client).await;
        }
    }

    /// Asks the server whether it still accepts statements. SHOW takes no snapshot, so SET
    /// TRANSACTION stays possible.
    async fn probe_transaction(&self, client: &Client) {
        let answer = async {
            crate::sql_observer::observe!("PostgreSQL", "SHOW transaction_isolation", |query| {
                client.batch_execute(query).await
            })
        }
        .await;
        let accepted = match &answer {
            Ok(()) => true,
            Err(error) if error.code().is_some() && !connection_lost(client, Some(error)) => false,
            // Without an answer the state stays unknown, so the session must not be used again.
            Err(_) => return self.closed.store(true, Ordering::SeqCst),
        };
        let mut state = self.transaction.lock();
        *state = state.after_probe(accepted);
    }

    /// Sends a commit the server can only answer with a rollback, so that the transaction ends,
    /// and reports that as an error.
    async fn commit_failed_transaction(
        &self,
        client: &Client,
        sql: &str,
        kind: StatementKind,
        tx: &flume::Sender<StreamEvent>,
    ) -> Result<()> {
        let mut observation = crate::sql_observer::Statement::start("PostgreSQL", sql);
        let outcome = match client.execute(sql, &[]).await {
            Ok(_) => {
                self.record_success(kind);
                Err(report_error(tx, FAILED_COMMIT_ERROR))
            }
            Err(error) => {
                let reported = report_error(
                    tx,
                    format!("Query execution error: {}", pg_error_message(&error)),
                );
                let error = anyhow::Error::new(error).context(reported.to_string());
                self.record_statement_error(client, kind, &error).await;
                Err(error)
            }
        };
        observation.finish(&outcome, None);
        outcome
    }

    /// Locks the import destination and checks it still matches the captured mapping.
    async fn validate_transfer_target(
        &self,
        client: &Client,
        schema: &str,
        table: &str,
        expected_object_id: Option<&str>,
        columns: &[ColumnMeta],
    ) -> Result<()> {
        let target =
            crate::sql::SqlDialect(crate::DbDriverKind::Postgres).qualified_table(schema, table);
        async {
            crate::sql_observer::observe!(
                "PostgreSQL",
                &format!("LOCK TABLE ONLY {target} IN ROW EXCLUSIVE MODE"),
                |query| client.batch_execute(query).await
            )
        }
        .await?;
        let expected_object_id =
            expected_object_id.context("PostgreSQL import requires a captured table identity")?;
        let ordinary: bool = async { crate::sql_observer::observe!("PostgreSQL", "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2 AND c.oid::text = $3 AND c.relkind = 'r' AND NOT c.relispartition AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits i WHERE i.inhparent = c.oid) AND NOT EXISTS (SELECT 1 FROM pg_catalog.pg_inherits i WHERE i.inhrelid = c.oid))", |query| client.query_one(query,
            &[&schema, &table, &expected_object_id],
        ).await, |_row| Some(1)) }.await?.get(0);
        anyhow::ensure!(
            ordinary,
            "PostgreSQL destination identity changed or is not an ordinary table without inheritance"
        );
        let current = metadata::columns(client, Some(schema), Some(table))
            .await?
            .into_iter()
            .flat_map(|(_, _, columns)| columns)
            .collect::<Vec<_>>();
        for expected in columns {
            anyhow::ensure!(
                current.iter().any(|column| column.name == expected.name
                    && column.data_type == expected.data_type
                    && column.nullable == expected.nullable
                    && column.is_primary_key == expected.is_primary_key
                    && column.default_val == expected.default_val
                    && column.raw_type == expected.raw_type
                    && column.collation == expected.collation
                    && column.is_foreign_key == expected.is_foreign_key),
                "Destination column changed since mapping: {}",
                expected.name
            );
        }
        self.transfer_relation
            .store(expected_object_id.parse()?, Ordering::SeqCst);
        Ok(())
    }
}

/// The server drops the connection after a FATAL or PANIC error, which the client may notice later.
fn connection_lost(client: &Client, error: Option<&tokio_postgres::Error>) -> bool {
    client.is_closed()
        || error
            .and_then(tokio_postgres::Error::as_db_error)
            .and_then(tokio_postgres::error::DbError::parsed_severity)
            .is_some_and(|severity| matches!(severity, Severity::Fatal | Severity::Panic))
}

#[async_trait]
impl ScriptSession for PostgresScriptSession {
    async fn begin_transfer(
        &self,
        schema: &str,
        table: &str,
        expected_object_id: Option<&str>,
        columns: &[ColumnMeta],
    ) -> Result<()> {
        anyhow::ensure!(!self.read_only, "{}", read_only::DENIED);
        let guard = self.client.lock().await;
        let client = guard.as_ref().context("Script session is closed")?;
        let begun = async {
            crate::sql_observer::observe!(
                "PostgreSQL",
                "BEGIN; SET LOCAL lock_timeout = '5s'; SET LOCAL statement_timeout = '30s'",
                |query| client.batch_execute(query,).await
            )
        }
        .await
        .map_err(anyhow::Error::new);
        // An error of the settings leaves the transaction that BEGIN opened.
        self.record_success(StatementKind::Begin);
        begun.inspect_err(|error| self.record_error(client, error))?;
        self.validate_transfer_target(client, schema, table, expected_object_id, columns)
            .await
            .inspect_err(|error| self.record_error(client, error))
    }

    async fn insert_batch(&self, batch: crate::transfer::batch::Batch) -> Result<u64> {
        anyhow::ensure!(!self.read_only, "{}", read_only::DENIED);
        let guard = self.client.lock().await;
        let client = guard
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Script session is closed"))?;
        let relation = self.transfer_relation.load(Ordering::SeqCst);
        super::transfer::insert(client, batch, (relation != 0).then_some(relation))
            .await
            .inspect_err(|error| self.record_error(client, error))
    }

    async fn execute_streaming(&self, sql: &str, tx: flume::Sender<StreamEvent>) -> Result<()> {
        let guard = self.client.lock().await;
        let client = guard
            .as_ref()
            .ok_or_else(|| report_error(&tx, "Script session is closed"))?;
        let kind = StatementKind::of(sql);
        // Never call get_or_connect: a lost session is terminal for this run.
        let sql = if self.read_only {
            read_only::prepare(client, sql).await.map_err(|error| {
                self.record_error(client, &error);
                report_error(&tx, format!("{error:#}"))
            })?
        } else {
            sql
        };
        if matches!(kind, StatementKind::Commit { .. }) && self.transaction_failed() {
            return self.commit_failed_transaction(client, sql, kind, &tx).await;
        }
        let result =
            stream_client(client, sql, tx, Instant::now(), &self.notices, None, false).await;
        match &result {
            Ok(()) => self.record_success(kind),
            Err(error) => self.record_statement_error(client, kind, error).await,
        }
        result
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    fn in_transaction(&self) -> Option<bool> {
        (!self.is_closed()).then(|| *self.transaction.lock() != TransactionState::Idle)
    }

    fn transaction_failed(&self) -> bool {
        !self.is_closed() && *self.transaction.lock() == TransactionState::Failed
    }

    async fn cancel_active_query(&self) -> Result<()> {
        self.cancellation.cancel().await
    }

    async fn finish(&self) -> Result<()> {
        let client = self.client.lock().await.take();
        let result = match client {
            Some(client) => match async {
                crate::sql_observer::observe!("PostgreSQL", "ROLLBACK", |query| client
                    .batch_execute(query)
                    .await)
            }
            .await
            {
                Ok(()) => Ok(()),
                Err(error)
                    if error.is_closed()
                        || error.code()
                            == Some(&tokio_postgres::error::SqlState::QUERY_CANCELED)
                        || pg_error_message(&error).contains("canceling statement") =>
                {
                    Ok(())
                }
                Err(error) => Err(anyhow::anyhow!(pg_error_message(&error))),
            },
            None => Ok(()),
        };
        self.abort();
        result
    }

    fn abort(&self) {
        if let Some(task) = self.task.lock().take() {
            task.abort();
        }
    }
}

impl Drop for PostgresScriptSession {
    fn drop(&mut self) {
        self.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Option<ConnectionConfig> {
        let Ok(port) = std::env::var("FASTDB_TEST_PG_PORT") else {
            assert!(
                std::env::var_os("FASTDB_REQUIRE_DB_TESTS").is_none(),
                "FASTDB_TEST_PG_PORT required"
            );
            eprintln!("skipped: FASTDB_TEST_PG_PORT not set");
            return None;
        };
        let env = |name| std::env::var(format!("FASTDB_TEST_PG_{name}")).ok();
        Some(ConnectionConfig {
            host: env("HOST").unwrap_or_else(|| "127.0.0.1".into()),
            port: port.parse().unwrap(),
            user: env("USER").unwrap_or_else(|| "postgres".into()),
            password: env("PASSWORD"),
            database: "postgres".into(),
            use_unix_socket: false,
            ..ConnectionConfig::default()
        })
    }

    #[test]
    fn a_fatal_error_loses_the_connection_before_the_client_notices() {
        let Some(config) = config() else {
            return;
        };
        crate::get_runtime().block_on(async {
            let (ended, _task) = PostgresDriver::connect_with_task(config.clone())
                .await
                .unwrap();
            let (open, _task) = PostgresDriver::connect_with_task(config).await.unwrap();
            let fatal = ended
                .batch_execute("SELECT pg_terminate_backend(pg_backend_pid())")
                .await
                .unwrap_err();
            let ordinary = open.batch_execute("SELECT 1 / 0").await.unwrap_err();
            // The open client stands in for one that has not read the end of the stream yet.
            assert!(connection_lost(&open, Some(&fatal)), "{fatal:?}");
            assert!(!connection_lost(&open, Some(&ordinary)), "{ordinary:?}");
            assert!(!connection_lost(&open, None));
        });
    }

    #[test]
    fn read_only_preparation_records_a_failure_the_client_missed() {
        let Some(mut config) = config() else {
            return;
        };
        config.read_only = true;
        crate::get_runtime().block_on(async {
            let notices = NoticeTarget::default();
            let connection = PostgresDriver::connect_with_notices(config, notices.clone())
                .await
                .unwrap();
            let session = PostgresScriptSession::new(connection, notices, true);
            let run = async |sql: &str| {
                let (tx, _rx) = flume::unbounded();
                session.execute_streaming(sql, tx).await
            };
            run("BEGIN").await.unwrap();
            // Fails the transaction without the session noticing.
            let guard = session.client.lock().await;
            let client = guard.as_ref().unwrap();
            client.batch_execute("SELECT 1 / 0").await.unwrap_err();
            drop(guard);
            assert!(!session.transaction_failed());

            run("SELECT 1").await.unwrap_err();
            assert!(session.transaction_failed());
            session.finish().await.unwrap();
        });
    }
}
