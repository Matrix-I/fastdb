//! Parameter values substituted into a statement must not reach the SQL observer.
//! Own test binary: the observer registration is process-global.
use db_wire::execution::execute_with_timeout;
use db_wire::script::{ScriptControl, ScriptEvent, run_script};
use db_wire::sql_observer::{self, RedactionRules, SqlObserver, SqlRecord, with_redactions};
use db_wire::{ConnectionConfig, DbDriverKind, StreamEvent, create_driver};
use std::sync::{Arc, Mutex};

static OBSERVER_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default)]
struct Collector(Mutex<Vec<SqlRecord>>);
impl SqlObserver for Collector {
    fn record(&self, record: SqlRecord) {
        self.0.lock().unwrap().push(record);
    }
}

#[test]
fn script_log_keeps_the_template_and_never_the_bound_value() {
    let _guard = OBSERVER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let collector = Arc::new(Collector::default());
    let _registration = sql_observer::install(collector.clone()).unwrap();
    db_wire::get_runtime().block_on(async {
        let driver = create_driver(ConnectionConfig {
            driver: DbDriverKind::Sqlite,
            database: ":memory:".into(),
            ..Default::default()
        })
        .unwrap();
        let control = Arc::new(ScriptControl::default().with_redactions(
            vec![(
                "SELECT 'qa_hidden_binding' AS value".into(),
                "SELECT :secret AS value".into(),
            )],
            vec!["qa_hidden_binding".into()],
        ));
        let (tx, rx) = flume::unbounded();
        run_script(
            driver,
            vec!["SELECT 'qa_hidden_binding' AS value".into()],
            control,
            tx,
        )
        .await;
        // StatementStarted keeps the executable SQL for exports/reload while the
        // observer log receives the template.
        let mut started_sql = None;
        let mut pager = None;
        let mut total_rows = None;
        while let Ok(event) = rx.try_recv() {
            match event {
                ScriptEvent::StatementStarted { sql } => started_sql = Some(sql),
                ScriptEvent::Stream(StreamEvent::SchemaReady(ready)) => pager = Some(ready),
                ScriptEvent::Stream(StreamEvent::Completed {
                    total_rows: rows, ..
                }) => total_rows = Some(rows),
                _ => {}
            }
        }
        assert_eq!(
            started_sql.as_deref(),
            Some("SELECT 'qa_hidden_binding' AS value")
        );
        assert_eq!(total_rows, Some(1));
        let cell = pager
            .expect("schema event")
            .get_cell(0, 0)
            .expect("one cell");
        assert!(String::from_utf8_lossy(&cell).contains("qa_hidden_binding"));
    });
    let records = collector.0.lock().unwrap();
    assert!(
        records.iter().any(|r| r.sql == "SELECT :secret AS value"),
        "template is logged: {:?}",
        records.iter().map(|r| &r.sql).collect::<Vec<_>>()
    );
    assert!(records.iter().all(|r| !r.sql.contains("qa_hidden_binding")));
}

#[test]
fn execute_with_timeout_redacts_bound_value() {
    let _guard = OBSERVER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let collector = Arc::new(Collector::default());
    let _registration = sql_observer::install(collector.clone()).unwrap();
    let rules = Arc::new(RedactionRules {
        statements: vec![(
            "SELECT 'qa_hidden_binding' AS value".into(),
            "SELECT :secret AS value".into(),
        )],
        values: vec!["qa_hidden_binding".into()],
    });
    db_wire::get_runtime().block_on(async {
        let driver = create_driver(ConnectionConfig {
            driver: DbDriverKind::Sqlite,
            database: ":memory:".into(),
            ..Default::default()
        })
        .unwrap();
        let (tx, rx) = flume::unbounded();
        with_redactions(
            rules,
            execute_with_timeout(
                driver,
                "SELECT 'qa_hidden_binding' AS value".into(),
                tx,
                None,
            ),
        )
        .await;
        let mut pager = None;
        let mut total_rows = None;
        while let Ok(event) = rx.try_recv() {
            match event {
                StreamEvent::SchemaReady(ready) => pager = Some(ready),
                StreamEvent::Completed {
                    total_rows: rows, ..
                } => total_rows = Some(rows),
                _ => {}
            }
        }
        assert_eq!(total_rows, Some(1));
        let cell = pager
            .expect("schema event")
            .get_cell(0, 0)
            .expect("one cell");
        assert!(String::from_utf8_lossy(&cell).contains("qa_hidden_binding"));
    });
    let records = collector.0.lock().unwrap();
    assert!(
        records.iter().any(|r| r.sql == "SELECT :secret AS value"),
        "template is logged: {:?}",
        records.iter().map(|r| &r.sql).collect::<Vec<_>>()
    );
    assert!(records.iter().all(|r| !r.sql.contains("qa_hidden_binding")));
}

#[test]
fn script_error_redacts_bound_value_from_result_column() {
    let _guard = OBSERVER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let collector = Arc::new(Collector::default());
    let _registration = sql_observer::install(collector.clone()).unwrap();
    db_wire::get_runtime().block_on(async {
        let driver = create_driver(ConnectionConfig {
            driver: DbDriverKind::Sqlite,
            database: ":memory:".into(),
            ..Default::default()
        })
        .unwrap();
        let control = Arc::new(ScriptControl::default().with_redactions(
            vec![(
                "SELECT * FROM \"qa_hidden_binding\"".into(),
                "SELECT * FROM :tbl".into(),
            )],
            vec!["qa_hidden_binding".into()],
        ));
        let (tx, _rx) = flume::unbounded();
        run_script(
            driver,
            vec!["SELECT * FROM \"qa_hidden_binding\"".into()],
            control,
            tx,
        )
        .await;
    });
    let records = collector.0.lock().unwrap();
    let failed = records
        .iter()
        .find(|r| r.sql == "SELECT * FROM :tbl")
        .expect("error statement recorded");
    assert!(failed.result.starts_with("Error:"), "{}", failed.result);
    assert!(
        records.iter().all(
            |r| !r.sql.contains("qa_hidden_binding") && !r.result.contains("qa_hidden_binding")
        ),
        "bound value must not appear in sql or result: {records:?}"
    );
}
