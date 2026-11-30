//! Parameter values substituted into a statement must not reach the SQL observer.
//! Own test binary: the observer registration is process-global.
use db_wire::script::{ScriptControl, ScriptEvent, run_script};
use db_wire::sql_observer::{self, SqlObserver, SqlRecord};
use db_wire::{ConnectionConfig, DbDriverKind, StreamEvent, create_driver};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Collector(Mutex<Vec<SqlRecord>>);
impl SqlObserver for Collector {
    fn record(&self, record: SqlRecord) {
        self.0.lock().unwrap().push(record);
    }
}

#[test]
fn script_log_keeps_the_template_and_never_the_bound_value() {
    let collector = Arc::new(Collector::default());
    let _registration = sql_observer::install(collector.clone()).unwrap();
    db_wire::get_runtime().block_on(async {
        let driver = create_driver(ConnectionConfig {
            driver: DbDriverKind::Sqlite,
            database: ":memory:".into(),
            ..Default::default()
        })
        .unwrap();
        let control = Arc::new(ScriptControl::default().with_redactions(vec![(
            "SELECT 'qa_hidden_binding' AS value".into(),
            "SELECT :secret AS value".into(),
        )]));
        let (tx, rx) = flume::unbounded();
        run_script(
            driver,
            vec!["SELECT 'qa_hidden_binding' AS value".into()],
            control,
            tx,
        )
        .await;
        // The query itself still ran with the real value.
        let mut pager = None;
        let mut total_rows = None;
        while let Ok(event) = rx.try_recv() {
            match event {
                ScriptEvent::Stream(StreamEvent::SchemaReady(ready)) => pager = Some(ready),
                ScriptEvent::Stream(StreamEvent::Completed {
                    total_rows: rows, ..
                }) => total_rows = Some(rows),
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
