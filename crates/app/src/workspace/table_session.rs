//! Checked table writes on the physical session owned by a table tab.
use super::transaction_mode::FAILED_TRANSACTION_STATE;
use db_wire::script::{ScriptControl, ScriptEvent, TabSession, run_tab_script};
use db_wire::{DatabaseDriver, DbDriverKind, QueryResultPager, StreamEvent};
use std::sync::{Arc, Weak};
use std::time::Duration;

const STATEMENT_TIMEOUT: Duration = Duration::from_secs(15);
const OPEN_AND_STATEMENT_TIMEOUT: Duration = Duration::from_secs(45);
const EVENT_CAPACITY: usize = 64;
const SAVEPOINT: &str = "fastdb_row_batch";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Boundary {
    Save,
    Commit,
    Rollback,
}

#[derive(Default)]
pub(super) struct Statement {
    pub affected: Option<u64>,
    pub active: Option<bool>,
    pub pager: Option<Arc<QueryResultPager>>,
}

impl std::fmt::Debug for Statement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Statement")
            .field("affected", &self.affected)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(super) struct StatementError {
    message: String,
    /// The transaction state the driver reported last, if it reported any.
    state: Option<&'static str>,
}

impl std::fmt::Display for StatementError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub(super) struct Outcome {
    pub state: String,
    pub error: Option<String>,
}

impl Outcome {
    fn success(active: bool) -> Self {
        Self {
            state: if active { "In transaction" } else { "Idle" }.into(),
            error: None,
        }
    }
    pub(super) fn failed(state: &str, error: String) -> Self {
        Self {
            state: state.into(),
            error: Some(error),
        }
    }
}

pub(super) async fn statement(
    driver: Arc<dyn DatabaseDriver>,
    owner: Weak<TabSession>,
    sql: String,
) -> Result<Statement, StatementError> {
    let (tx, rx) = flume::bounded(EVENT_CAPACITY);
    let control = Arc::new(ScriptControl::with_timeout(Some(STATEMENT_TIMEOUT)));
    let run = run_tab_script(driver, vec![sql], control, tx, owner.clone());
    let collect = async move {
        let mut result = Statement::default();
        let mut finished = None;
        let mut stream_error = None;
        let mut state = None;
        while let Ok(event) = rx.recv_async().await {
            match event {
                ScriptEvent::Stream(StreamEvent::SchemaReady(pager)) => result.pager = Some(pager),
                ScriptEvent::Stream(StreamEvent::CommandComplete { affected_rows }) => {
                    result.affected = affected_rows
                }
                ScriptEvent::Stream(StreamEvent::Error(error)) => stream_error = Some(error),
                ScriptEvent::TransactionState { active } => {
                    result.active = Some(active);
                    state = Some(if active { "In transaction" } else { "Idle" });
                }
                ScriptEvent::TransactionFailed => state = Some(FAILED_TRANSACTION_STATE),
                ScriptEvent::CleaningUp => state = Some("Session closed"),
                ScriptEvent::Finished(outcome) => {
                    finished = Some(outcome);
                    break;
                }
                _ => {}
            }
        }
        let failed = |message| StatementError { message, state };
        let outcome =
            finished.ok_or_else(|| failed("Table session stopped before completion".into()))?;
        if outcome.cancelled || outcome.cleanup_error.is_some() {
            return Err(failed(format!(
                "Table session closed: {}",
                outcome
                    .error
                    .or(outcome.cleanup_error)
                    .unwrap_or_else(|| "operation cancelled".into())
            )));
        }
        if let Some(error) = outcome.error.or(stream_error) {
            return Err(failed(error));
        }
        Ok(result)
    };
    match tokio::time::timeout(OPEN_AND_STATEMENT_TIMEOUT, async {
        let (_, result) = tokio::join!(run, collect);
        result
    })
    .await
    {
        Ok(result) => result,
        Err(_) => {
            if let Some(owner) = owner.upgrade() {
                owner.close();
            }
            Err(StatementError {
                message:
                    "Table session timed out and was closed; transaction outcome may be uncertain"
                        .into(),
                state: Some("Session closed"),
            })
        }
    }
}

fn savepoint_sql(provider: DbDriverKind) -> (String, String, Option<String>) {
    match provider {
        DbDriverKind::SqlServer => (
            format!("SAVE TRANSACTION {SAVEPOINT}"),
            format!("ROLLBACK TRANSACTION {SAVEPOINT}"),
            None,
        ),
        DbDriverKind::Oracle => (
            format!("SAVEPOINT {SAVEPOINT}"),
            format!("ROLLBACK TO {SAVEPOINT}"),
            None,
        ),
        DbDriverKind::Db2 => (
            format!("SAVEPOINT {SAVEPOINT} ON ROLLBACK RETAIN CURSORS"),
            format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}"),
            Some(format!("RELEASE SAVEPOINT {SAVEPOINT}")),
        ),
        _ => (
            format!("SAVEPOINT {SAVEPOINT}"),
            format!("ROLLBACK TO SAVEPOINT {SAVEPOINT}"),
            Some(format!("RELEASE SAVEPOINT {SAVEPOINT}")),
        ),
    }
}

/// The outcome of a batch that could not set its savepoint, so none of its edits ran.
fn savepoint_failure(
    owner: &Weak<TabSession>,
    provider: DbDriverKind,
    initial_state: &str,
    error: StatementError,
) -> Outcome {
    if provider != DbDriverKind::Postgres {
        return Outcome::failed("In transaction", error.message);
    }
    if initial_state == "In transaction" {
        return Outcome::failed(error.state.unwrap_or("Session closed"), error.message);
    }
    // The batch opened the transaction itself, so closing the session loses nothing earlier.
    // Auto-Commit offers no Rollback to end it otherwise.
    if let Some(owner) = owner.upgrade() {
        owner.close();
    }
    Outcome::failed(
        "Session closed",
        format!("Batch could not start; session closed: {error}"),
    )
}

pub(super) async fn apply(
    driver: Arc<dyn DatabaseDriver>,
    owner: Weak<TabSession>,
    provider: DbDriverKind,
    initial_state: String,
    statements: Vec<String>,
    boundary: Boundary,
) -> Outcome {
    let mut active = match initial_state.as_str() {
        "Idle" | "Session closed" => false,
        "In transaction" => true,
        _ if boundary == Boundary::Rollback => true,
        _ => {
            return Outcome::failed(
                &initial_state,
                "Transaction state requires Rollback before saving table edits".into(),
            );
        }
    };
    if boundary == Boundary::Rollback {
        if active && let Err(error) = statement(driver, owner.clone(), "ROLLBACK".into()).await {
            if let Some(owner) = owner.upgrade() {
                owner.close();
            }
            return Outcome::failed(
                "Session closed",
                format!("Rollback could not be confirmed; reload the table: {error}"),
            );
        }
        return Outcome::success(false);
    }
    if !statements.is_empty() {
        if !active {
            match statement(driver.clone(), owner.clone(), "BEGIN".into()).await {
                Ok(_) => active = true,
                Err(error) => {
                    let state = error
                        .state
                        .filter(|_| provider == DbDriverKind::Postgres)
                        .unwrap_or(&initial_state);
                    return Outcome::failed(state, error.message);
                }
            }
        }
        let (save, rollback, release) = savepoint_sql(provider);
        if let Err(error) = statement(driver.clone(), owner.clone(), save).await {
            return savepoint_failure(&owner, provider, &initial_state, error);
        }
        let mut failure = None;
        for sql in statements {
            match statement(driver.clone(), owner.clone(), sql).await {
                Ok(result) if result.affected == Some(1) => {}
                Ok(result) => {
                    failure = Some(format!(
                        "Edit affected {:?} rows; expected exactly one",
                        result.affected
                    ));
                    break;
                }
                // Rolling back to the savepoint would open a new connection just to fail.
                Err(error)
                    if provider == DbDriverKind::Postgres
                        && error.state == Some("Session closed") =>
                {
                    return Outcome::failed(
                        "Session closed",
                        format!("{error}; the session was closed. Reload before retrying."),
                    );
                }
                Err(error) => {
                    failure = Some(error.message);
                    break;
                }
            }
        }
        if let Some(error) = failure {
            let recovered = statement(driver.clone(), owner.clone(), rollback).await;
            if recovered.is_ok() {
                if let Some(release) = release
                    && let Err(cleanup) = statement(driver.clone(), owner.clone(), release).await
                {
                    if let Some(owner) = owner.upgrade() {
                        owner.close();
                    }
                    return Outcome::failed(
                        "Session closed",
                        format!("{error}; batch cleanup failed; transaction closed: {cleanup}"),
                    );
                }
                let opened_here = initial_state == "Idle"
                    || (provider == DbDriverKind::Postgres && initial_state == "Session closed");
                if opened_here && boundary == Boundary::Commit {
                    let _ = statement(driver, owner, "ROLLBACK".into()).await;
                    return Outcome::failed("Idle", error);
                }
                let explanation = if initial_state == "In transaction" {
                    format!(
                        "{error}. This batch was rolled back; earlier saved edits remain uncommitted."
                    )
                } else {
                    format!("{error}. This batch was rolled back.")
                };
                return Outcome::failed("In transaction", explanation);
            }
            if let Some(owner) = owner.upgrade() {
                owner.close();
            }
            return Outcome::failed(
                "Session closed",
                format!(
                    "{error}; batch rollback failed; the session was closed. Reload before retrying."
                ),
            );
        }
        if let Some(release) = release
            && let Err(error) = statement(driver.clone(), owner.clone(), release).await
        {
            if let Some(owner) = owner.upgrade() {
                owner.close();
            }
            return Outcome::failed(
                "Session closed",
                format!("Batch cleanup failed; session closed: {error}"),
            );
        }
    }
    if boundary == Boundary::Commit && active {
        if let Err(error) = statement(driver, owner.clone(), "COMMIT".into()).await {
            // Idle on an open session: the server ended the transaction, for example because of a
            // deferred constraint, so the outcome is certain and the session stays usable.
            if provider == DbDriverKind::Postgres && error.state == Some("Idle") {
                let earlier_edits = if initial_state == "In transaction" {
                    ", so any edits saved earlier in this transaction were not saved"
                } else {
                    ""
                };
                return Outcome::failed(
                    "Idle",
                    format!(
                        "The server rolled back the commit{earlier_edits}; reload the table: {error}"
                    ),
                );
            }
            if let Some(owner) = owner.upgrade() {
                owner.close();
            }
            return Outcome::failed(
                "Session closed",
                format!("Commit could not be confirmed; reload before retrying: {error}"),
            );
        }
        active = false;
    }
    Outcome::success(active)
}

#[cfg(test)]
mod tests {
    use super::{
        Boundary, FAILED_TRANSACTION_STATE, StatementError, apply, savepoint_failure, statement,
    };
    use crate::workspace::TabState;
    use crate::workspace::table_transaction::TableAction;
    use db_wire::script::{ScriptEvent, TabSession, run_tab_script};
    use db_wire::{ConnectionConfig, DatabaseDriver, DbDriverKind, StreamEvent, create_driver};
    use std::sync::Arc;

    #[test]
    fn manual_table_save_commit_rollback_and_failed_batches_use_one_session() {
        db_wire::get_runtime().block_on(async {
            let file = tempfile::NamedTempFile::new().unwrap();
            let driver = create_driver(ConnectionConfig {
                driver: DbDriverKind::Sqlite,
                database: file.path().to_string_lossy().into_owned(),
                ..Default::default()
            })
            .unwrap();
            let owner = Arc::new(TabSession::default());
            let other = Arc::new(TabSession::default());
            let run = |sql: &str| statement(driver.clone(), Arc::downgrade(&owner), sql.to_owned());
            run("CREATE TABLE values_test (id INTEGER PRIMARY KEY, value TEXT NOT NULL UNIQUE)")
                .await
                .unwrap();
            run("INSERT INTO values_test VALUES (1, 'original'), (2, 'second')")
                .await
                .unwrap();
            let read_other = || {
                statement(
                    driver.clone(),
                    Arc::downgrade(&other),
                    "SELECT value FROM values_test WHERE id = 1".into(),
                )
            };
            let saved = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                "Idle".into(),
                vec!["UPDATE values_test SET value = 'saved' WHERE id = 1".into()],
                Boundary::Save,
            )
            .await;
            assert!(saved.error.is_none(), "{:?}", saved.error);
            assert_eq!(saved.state, "In transaction");
            assert_eq!(
                run("SELECT value FROM values_test WHERE id = 1")
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"saved"
            );
            assert_eq!(
                read_other()
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"original"
            );
            let failed = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                saved.state.clone(),
                vec![
                    "UPDATE values_test SET value = 'partial' WHERE id = 1".into(),
                    "UPDATE values_test SET value = 'missing' WHERE id = 99".into(),
                ],
                Boundary::Commit,
            )
            .await;
            assert!(failed.error.unwrap().contains("expected exactly one"));
            assert_eq!(
                run("SELECT value FROM values_test WHERE id = 1")
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"saved"
            );
            let committed = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                "In transaction".into(),
                vec!["UPDATE values_test SET value = 'committed' WHERE id = 1".into()],
                Boundary::Commit,
            )
            .await;
            assert!(committed.error.is_none(), "{:?}", committed.error);
            assert_eq!(committed.state, "Idle");
            assert_eq!(
                read_other()
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"committed"
            );
            let saved = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                "Idle".into(),
                vec!["UPDATE values_test SET value = 'discard' WHERE id = 1".into()],
                Boundary::Save,
            )
            .await;
            assert!(saved.error.is_none());
            let rolled_back = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                saved.state,
                vec![],
                Boundary::Rollback,
            )
            .await;
            assert!(rolled_back.error.is_none());
            assert_eq!(
                read_other()
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"committed"
            );
            let invalid = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                "Idle".into(),
                vec![
                    "UPDATE values_test SET value = 'partial' WHERE id = 1".into(),
                    "UPDATE values_test SET value = NULL WHERE id = 2".into(),
                ],
                Boundary::Save,
            )
            .await;
            assert!(invalid.error.is_some());
            assert_eq!(
                run("SELECT value FROM values_test WHERE id = 1")
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"committed"
            );
            owner.close();
        });
    }

    #[test]
    fn autocommit_mode_immediate_commit_and_batch_failure_rolls_back() {
        db_wire::get_runtime().block_on(async {
            let file = tempfile::NamedTempFile::new().unwrap();
            let driver = create_driver(ConnectionConfig {
                driver: DbDriverKind::Sqlite,
                database: file.path().to_string_lossy().into_owned(),
                ..Default::default()
            })
            .unwrap();
            let owner = Arc::new(TabSession::default());
            let other = Arc::new(TabSession::default());
            let run = |sql: &str| statement(driver.clone(), Arc::downgrade(&owner), sql.to_owned());
            let read_other = || {
                statement(
                    driver.clone(),
                    Arc::downgrade(&other),
                    "SELECT name FROM auto_test WHERE id = 1".into(),
                )
            };
            run("CREATE TABLE auto_test (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE)")
                .await
                .unwrap();
            run("INSERT INTO auto_test VALUES (1, 'original')")
                .await
                .unwrap();

            // Auto-commit save: immediate commit
            let committed = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                "Idle".into(),
                vec!["UPDATE auto_test SET name = 'auto_saved' WHERE id = 1".into()],
                Boundary::Commit,
            )
            .await;
            assert!(committed.error.is_none());
            assert_eq!(committed.state, "Idle");
            assert_eq!(
                read_other()
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"auto_saved"
            );

            // Failing batch in Auto-Commit mode: rolls back to Idle
            let failed = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                "Idle".into(),
                vec![
                    "UPDATE auto_test SET name = 'partial' WHERE id = 1".into(),
                    "UPDATE auto_test SET name = NULL WHERE id = 1".into(),
                ],
                Boundary::Commit,
            )
            .await;
            assert!(failed.error.is_some());
            assert_eq!(failed.state, "Idle");
            // No partial writes committed
            assert_eq!(
                read_other()
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"auto_saved"
            );
            owner.close();
            other.close();
        });
    }

    #[test]
    fn independent_tab_ownership_and_concurrent_transactions() {
        db_wire::get_runtime().block_on(async {
            let file = tempfile::NamedTempFile::new().unwrap();
            let driver = create_driver(ConnectionConfig {
                driver: DbDriverKind::Sqlite,
                database: file.path().to_string_lossy().into_owned(),
                ..Default::default()
            })
            .unwrap();
            let tab1 = Arc::new(TabSession::default());
            let tab2 = Arc::new(TabSession::default());
            let run1 = |sql: &str| statement(driver.clone(), Arc::downgrade(&tab1), sql.to_owned());
            let run2 = |sql: &str| statement(driver.clone(), Arc::downgrade(&tab2), sql.to_owned());

            run1("CREATE TABLE concurrent_test (id INTEGER PRIMARY KEY, val TEXT NOT NULL)")
                .await
                .unwrap();
            run1("INSERT INTO concurrent_test VALUES (1, 'one'), (2, 'two')")
                .await
                .unwrap();

            // Tab 1 starts manual transaction and updates row 1
            let save1 = apply(
                driver.clone(),
                Arc::downgrade(&tab1),
                DbDriverKind::Sqlite,
                "Idle".into(),
                vec!["UPDATE concurrent_test SET val = 'one_t1' WHERE id = 1".into()],
                Boundary::Save,
            )
            .await;
            assert!(save1.error.is_none());
            assert_eq!(save1.state, "In transaction");

            // Tab 1 sees uncommitted write (read-your-writes)
            assert_eq!(
                run1("SELECT val FROM concurrent_test WHERE id = 1")
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"one_t1"
            );
            // Tab 2 still sees original write (isolation)
            assert_eq!(
                run2("SELECT val FROM concurrent_test WHERE id = 1")
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"one"
            );

            // Tab 1 commits
            let commit1 = apply(
                driver.clone(),
                Arc::downgrade(&tab1),
                DbDriverKind::Sqlite,
                "In transaction".into(),
                vec![],
                Boundary::Commit,
            )
            .await;
            assert!(commit1.error.is_none());
            assert_eq!(commit1.state, "Idle");

            // Tab 2 now sees committed write from Tab 1
            assert_eq!(
                run2("SELECT val FROM concurrent_test WHERE id = 1")
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0)
                    .unwrap(),
                b"one_t1"
            );

            tab1.close();
            tab2.close();
        });
    }

    #[test]
    fn session_loss_and_abort_fails_cleanly() {
        db_wire::get_runtime().block_on(async {
            let file = tempfile::NamedTempFile::new().unwrap();
            let driver = create_driver(ConnectionConfig {
                driver: DbDriverKind::Sqlite,
                database: file.path().to_string_lossy().into_owned(),
                ..Default::default()
            })
            .unwrap();
            let owner = Arc::new(TabSession::default());
            let run = |sql: &str| statement(driver.clone(), Arc::downgrade(&owner), sql.to_owned());
            run("CREATE TABLE loss_test (id INTEGER PRIMARY KEY, val TEXT)")
                .await
                .unwrap();

            // Open transaction
            let saved = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Sqlite,
                "Idle".into(),
                vec!["INSERT INTO loss_test VALUES (1, 'test')".into()],
                Boundary::Save,
            )
            .await;
            assert!(saved.error.is_none());
            assert_eq!(saved.state, "In transaction");

            // Session owner is dropped (e.g. tab closed or session lost)
            let weak_owner = Arc::downgrade(&owner);
            drop(owner);

            // Next statement fails cleanly
            let next = statement(driver.clone(), weak_owner.clone(), "SELECT 1".into()).await;
            assert!(next.is_err());
            let err_msg = next.unwrap_err().message;
            assert!(
                err_msg.contains("closed")
                    || err_msg.contains("stopped")
                    || err_msg.contains("cancelled")
            );

            // Next apply fails cleanly
            let next_apply = apply(
                driver.clone(),
                weak_owner,
                DbDriverKind::Sqlite,
                "In transaction".into(),
                vec!["INSERT INTO loss_test VALUES (2, 'lost')".into()],
                Boundary::Commit,
            )
            .await;
            assert!(next_apply.error.is_some());
        });
    }

    #[test]
    fn live_provider_table_transactions() {
        for (prefix, provider) in [
            ("MYSQL", DbDriverKind::MySql),
            ("PG", DbDriverKind::Postgres),
        ] {
            let env = |key: &str| std::env::var(format!("FASTDB_TEST_{prefix}_{key}"));
            let Ok(port) = env("PORT") else {
                assert!(
                    std::env::var_os("FASTDB_REQUIRE_DB_TESTS").is_none(),
                    "FASTDB_TEST_{prefix}_PORT required"
                );
                eprintln!("skipped: FASTDB_TEST_{prefix}_PORT not set");
                continue;
            };
            let config = db_wire::ConnectionConfig {
                driver: provider,
                host: env("HOST").unwrap_or_else(|_| "127.0.0.1".into()),
                port: port.parse().unwrap(),
                database: env("DATABASE").unwrap_or_else(|_| {
                    if provider == DbDriverKind::Postgres {
                        "postgres"
                    } else {
                        "mysql"
                    }
                    .into()
                }),
                user: env("USER").unwrap_or_else(|_| {
                    if provider == DbDriverKind::Postgres {
                        "postgres"
                    } else {
                        "root"
                    }
                    .into()
                }),
                password: env("PASSWORD").ok(),
                use_unix_socket: false,
                ..Default::default()
            };
            db_wire::get_runtime().block_on(async {
                let driver = db_wire::create_driver(config).unwrap();
                let owner = Arc::new(TabSession::default());
                let other = Arc::new(TabSession::default());
                let run =
                    |sql: &str| statement(driver.clone(), Arc::downgrade(&owner), sql.to_owned());
                let read_other = || {
                    statement(
                        driver.clone(),
                        Arc::downgrade(&other),
                        "SELECT name FROM live_tx_test WHERE id = 1".into(),
                    )
                };
                let _ = run("DROP TABLE IF EXISTS live_tx_test").await;
                run("CREATE TABLE live_tx_test (id INT PRIMARY KEY, name VARCHAR(64) NOT NULL)")
                    .await
                    .unwrap();
                run("INSERT INTO live_tx_test VALUES (1, 'initial')")
                    .await
                    .unwrap();

                // Save in manual mode
                let saved = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    "Idle".into(),
                    vec!["UPDATE live_tx_test SET name = 'saved' WHERE id = 1".into()],
                    Boundary::Save,
                )
                .await;
                assert!(saved.error.is_none(), "{:?}", saved.error);
                assert_eq!(saved.state, "In transaction");

                // Read-your-writes
                assert_eq!(
                    run("SELECT name FROM live_tx_test WHERE id = 1")
                        .await
                        .unwrap()
                        .pager
                        .unwrap()
                        .get_cell(0, 0)
                        .unwrap(),
                    b"saved"
                );
                // Isolation
                assert_eq!(
                    read_other()
                        .await
                        .unwrap()
                        .pager
                        .unwrap()
                        .get_cell(0, 0)
                        .unwrap(),
                    b"initial"
                );

                // Batch failure in transaction rolls back to savepoint
                let failed = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    "In transaction".into(),
                    vec!["UPDATE live_tx_test SET name = 'invalid' WHERE id = 99".into()],
                    Boundary::Save,
                )
                .await;
                assert!(failed.error.is_some());
                assert_eq!(failed.state, "In transaction");
                // Earlier saved write is preserved
                assert_eq!(
                    run("SELECT name FROM live_tx_test WHERE id = 1")
                        .await
                        .unwrap()
                        .pager
                        .unwrap()
                        .get_cell(0, 0)
                        .unwrap(),
                    b"saved"
                );

                // Commit
                let committed = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    "In transaction".into(),
                    vec![],
                    Boundary::Commit,
                )
                .await;
                assert!(committed.error.is_none());
                assert_eq!(committed.state, "Idle");
                assert_eq!(
                    read_other()
                        .await
                        .unwrap()
                        .pager
                        .unwrap()
                        .get_cell(0, 0)
                        .unwrap(),
                    b"saved"
                );

                // Rollback test
                let saved2 = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    "Idle".into(),
                    vec!["UPDATE live_tx_test SET name = 'will_revert' WHERE id = 1".into()],
                    Boundary::Save,
                )
                .await;
                assert!(saved2.error.is_none());
                let rolled_back = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    saved2.state,
                    vec![],
                    Boundary::Rollback,
                )
                .await;
                assert!(rolled_back.error.is_none());
                assert_eq!(rolled_back.state, "Idle");
                assert_eq!(
                    read_other()
                        .await
                        .unwrap()
                        .pager
                        .unwrap()
                        .get_cell(0, 0)
                        .unwrap(),
                    b"saved"
                );

                let _ = run("DROP TABLE live_tx_test").await;
                owner.close();
                other.close();
            });
        }
    }

    fn postgres_driver() -> Option<Arc<dyn DatabaseDriver>> {
        let env = |key: &str| std::env::var(format!("FASTDB_TEST_PG_{key}"));
        let Ok(port) = env("PORT") else {
            assert!(
                std::env::var_os("FASTDB_REQUIRE_DB_TESTS").is_none(),
                "FASTDB_TEST_PG_PORT required"
            );
            eprintln!("skipped: FASTDB_TEST_PG_PORT not set");
            return None;
        };
        let config = ConnectionConfig {
            driver: DbDriverKind::Postgres,
            host: env("HOST").unwrap_or_else(|_| "127.0.0.1".into()),
            port: port.parse().unwrap(),
            database: env("DATABASE").unwrap_or_else(|_| "postgres".into()),
            user: env("USER").unwrap_or_else(|_| "postgres".into()),
            password: env("PASSWORD").ok(),
            use_unix_socket: false,
            ..Default::default()
        };
        Some(create_driver(config).unwrap())
    }

    #[test]
    fn postgres_commit_after_a_failed_read_reports_that_edits_were_not_saved() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            let owner = Arc::new(TabSession::default());
            let other = Arc::new(TabSession::default());
            let run_other = |sql: String| statement(driver.clone(), Arc::downgrade(&other), sql);
            let table = format!("fastdb_failed_read_commit_{}", std::process::id());
            run_other(format!(
                "CREATE TABLE {table} AS SELECT 1 AS id, 'original'::text AS name"
            ))
            .await
            .unwrap();

            let saved = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Postgres,
                "Idle".into(),
                vec![format!("UPDATE {table} SET name = 'saved' WHERE id = 1")],
                Boundary::Save,
            )
            .await;
            let read = statement(
                driver.clone(),
                Arc::downgrade(&owner),
                format!("SELECT * FROM {table} WHERE missing_column = 1"),
            )
            .await;
            let refused = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Postgres,
                "In transaction".into(),
                vec![format!("UPDATE {table} SET name = 'late' WHERE id = 1")],
                Boundary::Commit,
            )
            .await;
            let committed = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Postgres,
                "In transaction".into(),
                vec![],
                Boundary::Commit,
            )
            .await;
            let stored = run_other(format!("SELECT name FROM {table} WHERE id = 1"))
                .await
                .unwrap()
                .pager
                .unwrap()
                .get_cell(0, 0);
            owner.close();
            run_other(format!("DROP TABLE {table}")).await.unwrap();
            other.close();

            assert!(saved.error.is_none(), "{:?}", saved.error);
            assert_eq!(saved.state, "In transaction");
            assert!(read.unwrap_err().message.contains("missing_column"));
            assert_eq!(stored.as_deref(), Some(b"original".as_slice()));
            assert!(
                committed
                    .error
                    .as_ref()
                    .is_some_and(|error| error.contains("not saved")),
                "Commit was rolled back by the server but returned state {:?}, error {:?}",
                committed.state,
                committed.error
            );
            assert_eq!(committed.state, "Idle");
            assert!(refused.error.is_some());
            assert_eq!(refused.state, FAILED_TRANSACTION_STATE);
        });
    }

    #[test]
    fn postgres_commit_that_a_deferred_constraint_rejects_keeps_the_session() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            let owner = Arc::new(TabSession::default());
            let run = |sql: &str| statement(driver.clone(), Arc::downgrade(&owner), sql.into());
            // A temporary table exists only in this session, so it also tells whether the
            // session is still the same one afterwards.
            run("CREATE TEMP TABLE parents (id int PRIMARY KEY, \
                 parent int REFERENCES parents DEFERRABLE INITIALLY DEFERRED)")
            .await
            .unwrap();
            let write = |state: &str, sql: &str, boundary| {
                apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    DbDriverKind::Postgres,
                    state.into(),
                    vec![sql.into()],
                    boundary,
                )
            };
            let invalid = "INSERT INTO parents VALUES (1, 99)";
            let rejected = write("Idle", invalid, Boundary::Commit).await;
            let valid = "INSERT INTO parents VALUES (3, 3)";
            let saved = write("Idle", valid, Boundary::Save).await;
            let rejected_later = write("In transaction", invalid, Boundary::Commit).await;
            let valid = "INSERT INTO parents VALUES (2, 2)";
            let accepted = write("Idle", valid, Boundary::Commit).await;
            let stored = run("SELECT string_agg(id::text, ',') FROM parents").await;
            owner.close();

            let error = rejected.error.unwrap();
            assert!(error.contains("rolled back the commit"), "{error}");
            assert!(error.contains("foreign key"), "{error}");
            assert!(!error.contains("saved earlier"), "{error}");
            assert_eq!(rejected.state, "Idle");
            assert!(saved.error.is_none(), "{:?}", saved.error);
            let error = rejected_later.error.unwrap();
            assert!(error.contains("rolled back the commit"), "{error}");
            assert!(
                error.contains("so any edits saved earlier in this transaction were not saved"),
                "{error}"
            );
            assert_eq!(rejected_later.state, "Idle");
            assert!(accepted.error.is_none(), "{:?}", accepted.error);
            assert_eq!(
                stored.unwrap().pager.unwrap().get_cell(0, 0).as_deref(),
                Some(b"2".as_slice())
            );
        });
    }

    /// Ends the server process of `owner`'s session and waits until it is gone.
    async fn terminate_backend(driver: &Arc<dyn DatabaseDriver>, owner: &Arc<TabSession>) {
        let other = Arc::new(TabSession::default());
        let first_cell = async |owner: &Arc<TabSession>, sql: String| {
            let result = statement(driver.clone(), Arc::downgrade(owner), sql).await;
            String::from_utf8(result.unwrap().pager.unwrap().get_cell(0, 0).unwrap()).unwrap()
        };
        let pid = first_cell(owner, "SELECT pg_backend_pid()".into()).await;
        first_cell(&other, format!("SELECT pg_terminate_backend({pid})")).await;
        let gone = format!("SELECT count(*) FROM pg_stat_activity WHERE pid = {pid}");
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while first_cell(&other, gone.clone()).await != "0" {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the terminated backend is still running");
        other.close();
    }

    #[test]
    fn postgres_savepoint_on_a_lost_connection_reports_the_closed_session() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            let owner = Arc::new(TabSession::default());
            let run = |sql: &str| statement(driver.clone(), Arc::downgrade(&owner), sql.into());
            run("BEGIN").await.unwrap();
            terminate_backend(&driver, &owner).await;

            let lost = apply(
                driver.clone(),
                Arc::downgrade(&owner),
                DbDriverKind::Postgres,
                "In transaction".into(),
                vec!["SELECT 1".into()],
                Boundary::Save,
            )
            .await;
            let killed = run("SELECT pg_terminate_backend(pg_backend_pid())").await;
            owner.close();
            assert!(lost.error.is_some());
            assert_eq!(lost.state, "Session closed");
            assert_eq!(killed.unwrap_err().state, Some("Session closed"));
        });
    }

    /// Runs `boundary` on `tab` as the workspace does, writing `sql` when edits are staged.
    async fn act(
        driver: &Arc<dyn DatabaseDriver>,
        tab: &mut TabState,
        boundary: Boundary,
        sql: &str,
    ) -> Option<String> {
        let provider = DbDriverKind::Postgres;
        match tab.plan_table_transaction(provider, boundary) {
            TableAction::Refuse(message) => return Some(message.into()),
            action => assert_eq!(action, TableAction::Run),
        }
        let dirty = tab.current_result.grid.changeset.is_dirty();
        let outcome = apply(
            driver.clone(),
            Arc::downgrade(&tab.tab_session),
            provider,
            tab.transaction_state.clone(),
            dirty.then(|| sql.into()).into_iter().collect(),
            boundary,
        )
        .await;
        let error = tab.record_table_outcome(provider, boundary, outcome);
        if error.is_none() {
            tab.current_result.grid.clear_saved_edits();
        }
        error
    }

    fn stage_edit(tab: &mut TabState) {
        let grid = &mut tab.current_result.grid;
        grid.stage(|changes| changes.set_cell(0, 0, None, Some("edit".into())));
    }

    #[test]
    fn postgres_lost_transaction_is_reported_once_and_keeps_the_staged_edits() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            for repeated in [Boundary::Commit, Boundary::Save] {
                let other = Arc::new(TabSession::default());
                let run_other =
                    |sql: String| statement(driver.clone(), Arc::downgrade(&other), sql);
                let table = format!("fastdb_lost_transaction_{}", std::process::id());
                run_other(format!("CREATE TABLE {table} (name text)"))
                    .await
                    .unwrap();
                let insert = |name: &str| format!("INSERT INTO {table} VALUES ('{name}')");
                let mut tab = TabState::blank(1);

                stage_edit(&mut tab);
                let saved = act(&driver, &mut tab, Boundary::Save, &insert("A")).await;
                stage_edit(&mut tab);
                terminate_backend(&driver, &tab.tab_session).await;
                let lost = act(&driver, &mut tab, Boundary::Commit, &insert("B")).await;
                let lost_state = tab.transaction_state.clone();
                let refused = act(&driver, &mut tab, repeated, &insert("B")).await;
                let kept = tab.current_result.grid.changeset.is_dirty();
                let refused_state = tab.transaction_state.clone();
                let written = act(&driver, &mut tab, repeated, &insert("B")).await;
                let committed = match repeated {
                    Boundary::Save => act(&driver, &mut tab, Boundary::Commit, "").await,
                    _ => None,
                };
                let names = format!("SELECT string_agg(name, ',') FROM {table}");
                let stored = run_other(names)
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0);
                tab.tab_session.close();
                run_other(format!("DROP TABLE {table}")).await.unwrap();
                other.close();

                assert_eq!(saved, None);
                let lost = lost.unwrap();
                assert!(
                    lost.contains("saved earlier in this transaction may be lost"),
                    "{lost}"
                );
                assert_eq!(lost_state, "Session closed");
                let refused = refused.expect("the lost edits were not reported");
                assert!(
                    refused.contains("saved earlier in it may be lost"),
                    "{refused}"
                );
                assert!(kept, "the refusal dropped the staged edits");
                assert_eq!(refused_state, "Session closed");
                assert_eq!(written, None);
                assert_eq!(committed, None);
                assert_eq!(tab.transaction_state, "Idle");
                assert_eq!(stored.as_deref(), Some(b"B".as_slice()), "{repeated:?}");
            }
        });
    }

    /// Reads into `tab` on its session with the event handling of `start_table_query`.
    async fn read_table(driver: &Arc<dyn DatabaseDriver>, tab: &mut TabState, sql: String) {
        let provider = DbDriverKind::Postgres;
        let (tx, rx) = flume::unbounded();
        let owner = Arc::downgrade(&tab.tab_session);
        tab.begin_fetch(true, false);
        run_tab_script(driver.clone(), vec![sql], Default::default(), tx, owner).await;
        let (mut completed, mut stream_error) = (None, None);
        for event in rx.drain() {
            match event {
                ScriptEvent::Stream(event @ StreamEvent::Completed { .. }) => {
                    completed = Some(event)
                }
                ScriptEvent::Stream(StreamEvent::Error(error)) => stream_error = Some(error),
                ScriptEvent::Finished(outcome) => {
                    tab.finish_table_read(provider, outcome, completed.take(), stream_error.take())
                }
                event => assert_eq!(tab.apply_table_read_event(provider, event), None),
            }
        }
    }

    #[test]
    fn postgres_reload_filter_and_sort_do_not_hide_a_lost_transaction() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            for repeated in [Boundary::Commit, Boundary::Save] {
                let other = Arc::new(TabSession::default());
                let run_other =
                    |sql: String| statement(driver.clone(), Arc::downgrade(&other), sql);
                let table = format!("fastdb_lost_reload_{}", std::process::id());
                run_other(format!("CREATE TABLE {table} (name text)"))
                    .await
                    .unwrap();
                let insert = |name: &str| format!("INSERT INTO {table} VALUES ('{name}')");
                let mut tab = TabState::blank(1);

                stage_edit(&mut tab);
                let saved = act(&driver, &mut tab, Boundary::Save, &insert("A")).await;
                terminate_backend(&driver, &tab.tab_session).await;
                let mut reads = Vec::new();
                // The first read finds the lost connection; reload, filter and sort then succeed.
                for clause in ["", "", " WHERE name = 'A'", " ORDER BY name"] {
                    let sql = format!("SELECT * FROM {table}{clause}");
                    read_table(&driver, &mut tab, sql).await;
                    let failed = tab.current_result.last_error.is_some();
                    reads.push((failed, tab.transaction_state.clone(), tab.lost_transaction));
                }
                stage_edit(&mut tab);
                let refused = act(&driver, &mut tab, repeated, &insert("B")).await;
                let kept = tab.current_result.grid.changeset.is_dirty();
                let written = if kept {
                    act(&driver, &mut tab, repeated, &insert("B")).await
                } else {
                    None
                };
                let committed = match repeated {
                    Boundary::Save => act(&driver, &mut tab, Boundary::Commit, "").await,
                    _ => None,
                };
                let names = format!("SELECT string_agg(name, ',') FROM {table}");
                let stored = run_other(names)
                    .await
                    .unwrap()
                    .pager
                    .unwrap()
                    .get_cell(0, 0);
                tab.tab_session.close();
                run_other(format!("DROP TABLE {table}")).await.unwrap();
                other.close();

                assert_eq!(saved, None);
                let read = |failed, state: &str| (failed, state.to_string(), true);
                let idle = read(false, "Idle");
                assert_eq!(
                    reads,
                    [
                        read(true, "Session closed"),
                        idle.clone(),
                        idle.clone(),
                        idle
                    ]
                );
                let refused = refused.expect("the reads hid the lost transaction");
                assert!(
                    refused.contains("saved earlier in it may be lost"),
                    "{refused}"
                );
                assert!(kept, "the refusal dropped the staged edits");
                assert_eq!(written, None);
                assert_eq!(committed, None);
                assert_eq!(stored.as_deref(), Some(b"B".as_slice()), "{repeated:?}");
            }
        });
    }

    #[test]
    fn postgres_auto_commit_save_runs_again_after_a_lost_session() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            let mut tab = TabState::blank(1);
            // Loses the batch's own transaction, first from Idle and then from Session closed.
            let kill = "SELECT pg_terminate_backend(pg_backend_pid())";
            for state in ["Idle", "Session closed"] {
                assert_eq!(tab.transaction_state, state);
                stage_edit(&mut tab);
                let lost = act(&driver, &mut tab, Boundary::Commit, kill)
                    .await
                    .unwrap();
                assert!(!lost.contains("saved earlier"), "{lost}");
                assert!(!tab.lost_transaction);
            }
            // Affects exactly one row, like an edit.
            let edit = "CREATE TEMP TABLE edited AS SELECT 1";
            let written = act(&driver, &mut tab, Boundary::Commit, edit).await;
            tab.tab_session.close();
            assert_eq!(written, None);
            assert_eq!(tab.transaction_state, "Idle");
        });
    }

    // The next tests also pass another provider for the same server: it must keep its outcome.

    #[test]
    fn postgres_failed_batch_after_a_closed_session_ends_its_own_transaction() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            for (provider, state, active) in [
                (DbDriverKind::Postgres, "Idle", false),
                (DbDriverKind::MySql, "In transaction", true),
            ] {
                let owner = Arc::new(TabSession::default());
                let failed = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    "Session closed".into(),
                    vec!["SELECT 1 / 0".into()],
                    Boundary::Commit,
                )
                .await;
                let next = statement(driver.clone(), Arc::downgrade(&owner), "SELECT 1".into())
                    .await
                    .unwrap();
                owner.close();
                assert!(failed.error.unwrap().contains("division by zero"));
                assert_eq!(failed.state, state, "{provider:?}");
                assert_eq!(next.active, Some(active), "{provider:?}");
            }
        });
    }

    #[test]
    fn postgres_edit_that_loses_the_connection_needs_no_batch_rollback() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            for (provider, rolls_back) in
                [(DbDriverKind::Postgres, false), (DbDriverKind::MySql, true)]
            {
                let owner = Arc::new(TabSession::default());
                let lost = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    "Idle".into(),
                    vec!["SELECT pg_terminate_backend(pg_backend_pid())".into()],
                    Boundary::Commit,
                )
                .await;
                owner.close();
                let error = lost.error.unwrap();
                assert_eq!(lost.state, "Session closed");
                assert!(error.contains("terminating connection"), "{error}");
                assert!(error.contains("Reload before retrying"), "{error}");
                assert_eq!(
                    error.contains("batch rollback failed"),
                    rolls_back,
                    "{error}"
                );
            }
        });
    }

    #[test]
    fn postgres_batch_on_a_lost_idle_session_reports_the_closed_session() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            for (provider, state) in [
                (DbDriverKind::Postgres, "Session closed"),
                (DbDriverKind::MySql, "Idle"),
            ] {
                let owner = Arc::new(TabSession::default());
                terminate_backend(&driver, &owner).await;
                let lost = apply(
                    driver.clone(),
                    Arc::downgrade(&owner),
                    provider,
                    "Idle".into(),
                    vec!["SELECT 1".into()],
                    Boundary::Commit,
                )
                .await;
                owner.close();
                assert!(lost.error.is_some());
                assert_eq!(lost.state, state, "{provider:?}");
            }
        });
    }

    #[test]
    fn savepoint_failure_keeps_only_a_transaction_that_was_already_open() {
        let owner = std::sync::Weak::new();
        let failed = |state| StatementError {
            message: "refused".into(),
            state,
        };
        for reported in [FAILED_TRANSACTION_STATE, "In transaction", "Session closed"] {
            let outcome = |initial_state| {
                savepoint_failure(
                    &owner,
                    DbDriverKind::Postgres,
                    initial_state,
                    failed(Some(reported)),
                )
            };
            assert_eq!(outcome("In transaction").state, reported);
            // Auto-Commit offers no Rollback, so its own transaction must not stay open.
            assert_eq!(outcome("Idle").state, "Session closed");
            assert_eq!(outcome("Session closed").state, "Session closed");
            for initial_state in ["Idle", "In transaction"] {
                let other = savepoint_failure(
                    &owner,
                    DbDriverKind::MySql,
                    initial_state,
                    failed(Some(reported)),
                );
                assert_eq!(other.state, "In transaction");
                assert_eq!(other.error.as_deref(), Some("refused"));
            }
        }
    }

    #[test]
    fn postgres_savepoint_failure_ends_the_transaction_of_its_own_batch() {
        let Some(driver) = postgres_driver() else {
            return;
        };
        db_wire::get_runtime().block_on(async {
            let owner = Arc::new(TabSession::default());
            let run = |sql: &str| statement(driver.clone(), Arc::downgrade(&owner), sql.into());
            run("CREATE TEMP TABLE batch_rows (id int)").await.unwrap();
            run("BEGIN").await.unwrap();
            let error = run("SAVEPOINT").await.unwrap_err();
            assert_eq!(error.state, Some(FAILED_TRANSACTION_STATE));
            savepoint_failure(
                &Arc::downgrade(&owner),
                DbDriverKind::Postgres,
                "Idle",
                error,
            );
            // Only a fresh session has neither the transaction nor the table.
            let error = run("SELECT * FROM batch_rows").await.unwrap_err();
            owner.close();
            assert!(error.message.contains("does not exist"), "{error}");
            assert_eq!(error.state, Some("Idle"));
        });
    }
}
