//! Optional process-scoped SQL observation. No query results or bound values are retained.
use chrono::{DateTime, Utc};
use std::sync::{Arc, LazyLock, RwLock, Weak};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct SqlRecord {
    pub started_at: DateTime<Utc>,
    pub provider: &'static str,
    pub session: String,
    pub kind: &'static str,
    pub sql: String,
    pub elapsed_ms: u64,
    pub rows: Option<u64>,
    pub result: String,
}

tokio::task_local! {
    static TASK_SESSION: String;
}

thread_local! {
    static THREAD_SESSION: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Scopes an async execution to a non-secret connection or session identifier.
pub async fn with_session<F: std::future::Future>(session: String, future: F) -> F::Output {
    TASK_SESSION.scope(session, future).await
}

/// Scopes a blocking execution to a non-secret connection or session identifier.
pub fn with_thread_session<T>(session: String, run: impl FnOnce() -> T) -> T {
    struct Guard(Option<String>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let previous = self.0.take();
            THREAD_SESSION.with(|slot| *slot.borrow_mut() = previous);
        }
    }
    let previous = THREAD_SESSION.with(|slot| slot.borrow_mut().replace(session));
    let _guard = Guard(previous);
    run()
}

/// Rules applied to SQL statements and error messages before they enter
/// diagnostics/logs, so literal values typed into a parameter prompt never
/// reach the Transaction log, SQL history, or execution log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RedactionRules {
    pub statements: Vec<(String, String)>,
    pub values: Vec<String>,
}

impl RedactionRules {
    pub fn is_empty(&self) -> bool {
        self.statements.is_empty() && self.values.is_empty()
    }
}

pub type Redactions = Arc<RedactionRules>;

tokio::task_local! {
    static TASK_REDACTIONS: Redactions;
}

thread_local! {
    static THREAD_REDACTIONS: std::cell::RefCell<Option<Redactions>> = const { std::cell::RefCell::new(None) };
}

/// Scopes an async execution to a set of redactions.
pub async fn with_redactions<F: std::future::Future>(
    redactions: Redactions,
    future: F,
) -> F::Output {
    TASK_REDACTIONS.scope(redactions, future).await
}

/// Scopes a blocking execution to a set of redactions.
pub fn with_thread_redactions<T>(redactions: Option<Redactions>, run: impl FnOnce() -> T) -> T {
    struct Guard(Option<Redactions>);
    impl Drop for Guard {
        fn drop(&mut self) {
            let previous = self.0.take();
            THREAD_REDACTIONS.with(|slot| *slot.borrow_mut() = previous);
        }
    }
    let previous =
        THREAD_REDACTIONS.with(|slot| std::mem::replace(&mut *slot.borrow_mut(), redactions));
    let _guard = Guard(previous);
    run()
}

/// The redactions in force on this task or thread, to carry across a spawn.
pub fn current_redactions() -> Option<Redactions> {
    TASK_REDACTIONS
        .try_with(Clone::clone)
        .ok()
        .or_else(|| THREAD_REDACTIONS.with(|slot| slot.borrow().clone()))
}

fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn replace_bounded(input: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let needle_bytes = needle.as_bytes();
    let check_start = needle_bytes.first().is_some_and(|&b| is_token_byte(b));
    let check_end = needle_bytes.last().is_some_and(|&b| is_token_byte(b));

    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = input[cursor..].find(needle) {
        let pos = cursor + rel;
        let end = pos + needle.len();
        let start_ok = !check_start || pos == 0 || !is_token_byte(bytes[pos - 1]);
        let end_ok = !check_end || end == bytes.len() || !is_token_byte(bytes[end]);
        if start_ok && end_ok {
            out.push_str(&input[cursor..pos]);
            out.push_str(replacement);
            cursor = end;
        } else {
            let step = input[pos..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&input[cursor..pos + step]);
            cursor = pos + step;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

/// Replaces executed text with its logged replacement: a whole-statement match
/// wins, otherwise token-bounded embedded occurrences are replaced (e.g. inside
/// an `EXPLAIN` wrapper without mangling `SELECT 50` from `SELECT 5`).
pub fn apply_redactions(sql: &str, redactions: &[(String, String)]) -> String {
    if let Some((_, replacement)) = redactions.iter().find(|(executed, _)| executed == sql) {
        return replacement.clone();
    }
    let mut logged = sql.to_owned();
    for (executed, replacement) in redactions {
        if !executed.is_empty() {
            logged = replace_bounded(&logged, executed, replacement);
        }
    }
    logged
}

/// Redacts statement fragments and bound parameter values from a database error
/// or notice (e.g. PostgreSQL `invalid input syntax for type integer: "secret"`).
/// Quoted values (`'...'` and `"..."`) of any length are masked; unquoted values
/// of three or more bytes are masked at ASCII word boundaries (which also masks
/// matching error words, while 1–2 byte unquoted tokens stay intact).
pub fn redact_error(error: &str, rules: &RedactionRules) -> String {
    let mut out = apply_redactions(error, &rules.statements);
    let mut values: Vec<&str> = rules
        .values
        .iter()
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .collect();
    values.sort_unstable_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
    values.dedup();
    for value in values {
        if value.contains('\'') {
            let sql_escaped = format!("'{}'", value.replace('\'', "''"));
            out = out.replace(&sql_escaped, "'<redacted>'");
        }
        let single_quoted = format!("'{value}'");
        out = out.replace(&single_quoted, "'<redacted>'");
        let double_quoted = format!("\"{value}\"");
        out = out.replace(&double_quoted, "\"<redacted>\"");
        if value.len() >= 3 {
            out = replace_bounded(&out, value, "<redacted>");
        }
    }
    out
}

fn redact(sql: &str) -> (String, Option<Redactions>) {
    let redactions = current_redactions();
    let logged = match &redactions {
        Some(rules) => apply_redactions(sql, &rules.statements),
        None => sql.to_owned(),
    };
    (logged, redactions)
}

pub fn current_session(provider: &'static str) -> String {
    TASK_SESSION
        .try_with(Clone::clone)
        .ok()
        .or_else(|| THREAD_SESSION.with(|slot| slot.borrow().clone()))
        .unwrap_or_else(|| provider.to_owned())
}

/// Classifies SQL statements into DBeaver-style transaction log categories.
pub fn classify_sql(sql: &str) -> &'static str {
    let mut rest = sql;
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("--") {
            rest = after.split_once('\n').map_or("", |(_, tail)| tail);
        } else if let Some(after) = rest.strip_prefix("/*") {
            rest = after.split_once("*/").map_or("", |(_, tail)| tail);
        } else {
            break;
        }
    }
    let keyword: String = rest
        .chars()
        .take_while(|ch| ch.is_ascii_alphabetic())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    match keyword.as_str() {
        "commit" | "end" => "Transaction / Commit",
        "rollback" | "abort" => "Transaction / Rollback",
        "begin" | "start" | "savepoint" | "release" => "Transaction / Begin",
        "create" | "alter" | "drop" | "truncate" | "rename" | "comment" => "SQL / Schema",
        _ => "SQL / User",
    }
}

/// Called on database workers. Implementations must use bounded storage and must
/// not send SQL or parameter values to the application's diagnostic logger.
pub trait SqlObserver: Send + Sync {
    fn record(&self, record: SqlRecord);
}

static OBSERVER: LazyLock<RwLock<Option<Weak<dyn SqlObserver>>>> =
    LazyLock::new(|| RwLock::new(None));

/// Keeps observation active; dropping the registration detaches it before cleanup.
pub struct Registration(Arc<dyn SqlObserver>);

pub fn install(observer: Arc<dyn SqlObserver>) -> anyhow::Result<Registration> {
    let mut slot = OBSERVER.write().unwrap_or_else(|error| error.into_inner());
    anyhow::ensure!(
        slot.as_ref().and_then(Weak::upgrade).is_none(),
        "SQL observer already installed"
    );
    *slot = Some(Arc::downgrade(&observer));
    Ok(Registration(observer))
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut slot = OBSERVER.write().unwrap_or_else(|error| error.into_inner());
        if slot
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|current| Arc::ptr_eq(&current, &self.0))
        {
            *slot = None;
        }
    }
}

pub(crate) struct Statement {
    observer: Option<Arc<dyn SqlObserver>>,
    redactions: Option<Redactions>,
    record: Option<SqlRecord>,
    started: Instant,
}

impl Statement {
    pub(crate) fn start(provider: &'static str, sql: &str) -> Self {
        let observer = OBSERVER
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .and_then(Weak::upgrade);
        let (sql, redactions) = if observer.is_some() {
            redact(sql)
        } else {
            (String::new(), None)
        };
        let record = observer.as_ref().map(|_| SqlRecord {
            started_at: Utc::now(),
            provider,
            session: current_session(provider),
            kind: classify_sql(&sql),
            sql,
            elapsed_ms: 0,
            rows: None,
            result: "Cancelled or interrupted".into(),
        });
        Self {
            observer,
            redactions,
            record,
            started: Instant::now(),
        }
    }
    pub(crate) fn finish<T, E: std::fmt::Display>(
        &mut self,
        result: &Result<T, E>,
        rows: Option<u64>,
    ) {
        if let Some(record) = &mut self.record {
            record.rows = rows;
            record.result = match result {
                Ok(_) => "Success".into(),
                Err(error) => {
                    let message = error.to_string();
                    let redacted = match &self.redactions {
                        Some(rules) => redact_error(&message, rules),
                        None => message,
                    };
                    format!("Error: {redacted}")
                }
            };
        }
        self.emit();
    }
    fn emit(&mut self) {
        if let (Some(observer), Some(mut record)) = (&self.observer, self.record.take()) {
            record.elapsed_ms = self.started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            observer.record(record);
        }
    }
}
impl Drop for Statement {
    fn drop(&mut self) {
        self.emit();
    }
}

// The SQL expression is evaluated once. Bound parameters remain in the native
// call; only its template is copied into the observer.
macro_rules! observe {
    ($provider:expr, $sql:expr, |$query:ident| $body:expr) => {{
        let $query = $sql;
        let mut observation =
            $crate::sql_observer::Statement::start($provider, AsRef::<str>::as_ref(&$query));
        let outcome = $body;
        observation.finish(&outcome, None);
        outcome
    }};
    ($provider:expr, $sql:expr, |$query:ident| $body:expr, |$value:ident| $count:expr) => {{
        let $query = $sql;
        let mut observation =
            $crate::sql_observer::Statement::start($provider, AsRef::<str>::as_ref(&$query));
        let outcome = $body;
        let rows = outcome.as_ref().ok().and_then(|$value| $count);
        observation.finish(&outcome, rows);
        outcome
    }};
}
pub(crate) use observe;

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Collector(std::sync::Mutex<Vec<SqlRecord>>);
    impl SqlObserver for Collector {
        fn record(&self, record: SqlRecord) {
            self.0.lock().unwrap().push(record);
        }
    }
    #[test]
    fn completion_and_drop_emit_once_without_bound_values() {
        let collector = Arc::new(Collector::default());
        let make = || Statement {
            observer: Some(collector.clone()),
            redactions: None,
            record: Some(SqlRecord {
                started_at: DateTime::from_timestamp(0, 0).unwrap(),
                provider: "test",
                session: "test#1".into(),
                kind: classify_sql("SELECT ?"),
                sql: "SELECT ?".into(),
                elapsed_ms: 0,
                rows: None,
                result: "Cancelled or interrupted".into(),
            }),
            started: Instant::now(),
        };
        {
            let mut statement = make();
            statement.finish(&Ok::<_, String>(()), Some(2));
        }
        {
            let mut statement = make();
            statement.finish(&Err::<(), _>("syntax"), None);
        }
        drop(make());
        let records = collector.0.lock().unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[0].rows, Some(2));
        assert_eq!(records[0].result, "Success");
        assert_eq!(records[0].kind, "SQL / User");
        assert_eq!(records[0].session, "test#1");
        assert_eq!(records[1].result, "Error: syntax");
        assert_eq!(records[2].result, "Cancelled or interrupted");
        assert!(records.iter().all(|record| record.sql == "SELECT ?"));
    }

    #[test]
    fn classifies_statements_and_scopes_session_identity() {
        assert_eq!(
            classify_sql(r#"SELECT cs.* FROM public."componentScore" AS cs"#),
            "SQL / User"
        );
        assert_eq!(
            classify_sql("/* leading comment */\n-- line\nCREATE TABLE items (id INT)"),
            "SQL / Schema"
        );
        assert_eq!(classify_sql("BEGIN DEFERRED"), "Transaction / Begin");
        assert_eq!(classify_sql("COMMIT"), "Transaction / Commit");
        assert_eq!(classify_sql("ROLLBACK TO sp1"), "Transaction / Rollback");
        let scoped = with_thread_session("sqlite-session-7".into(), || current_session("SQLite"));
        assert_eq!(scoped, "sqlite-session-7");
        assert_eq!(current_session("SQLite"), "SQLite");
    }

    #[test]
    fn redactions_replace_whole_and_embedded_text_at_token_boundaries() {
        let pairs = vec![
            (
                "SELECT 'secret' AS v".to_owned(),
                "SELECT :p AS v".to_owned(),
            ),
            ("SELECT 5".to_owned(), "SELECT :n".to_owned()),
        ];
        assert_eq!(
            apply_redactions("SELECT 'secret' AS v", &pairs),
            "SELECT :p AS v"
        );
        assert_eq!(
            apply_redactions("EXPLAIN SELECT 'secret' AS v", &pairs),
            "EXPLAIN SELECT :p AS v"
        );
        assert_eq!(
            apply_redactions("EXPLAIN SELECT 5", &pairs),
            "EXPLAIN SELECT :n"
        );
        // Token boundary prevents short statements from mangling longer numbers/identifiers.
        assert_eq!(apply_redactions("SELECT 50", &pairs), "SELECT 50");
        assert_eq!(apply_redactions("SELECT 5_000", &pairs), "SELECT 5_000");
        for untouched in ["BEGIN", "SHOW WARNINGS LIMIT 20", "SELECT 1"] {
            assert_eq!(apply_redactions(untouched, &pairs), untouched);
        }
        assert_eq!(apply_redactions("x", &[(String::new(), "y".into())]), "x");
    }

    #[test]
    fn error_redaction_scrubs_quoted_and_token_bounded_bound_values() {
        let rules = RedactionRules {
            statements: vec![(
                "SELECT * FROM t WHERE id = 'abc_secret'".into(),
                "SELECT * FROM t WHERE id = :id".into(),
            )],
            values: vec!["abc_secret".into(), "x".into()],
        };
        let pg_err = r#"invalid input syntax for type integer: "abc_secret""#;
        let redacted_pg = redact_error(pg_err, &rules);
        assert!(!redacted_pg.contains("abc_secret"));
        assert!(redacted_pg.contains("\"<redacted>\""));

        // Short (< 3 byte) values are redacted when quoted, while unquoted 1-2 byte
        // tokens stay intact so ordinary words like "syntax" are not corrupted.
        let short_err = "syntax error near 'x' at position 10";
        let redacted_short = redact_error(short_err, &rules);
        assert_eq!(
            redacted_short,
            "syntax error near '<redacted>' at position 10"
        );
        let two_byte_rules = RedactionRules {
            statements: Vec::new(),
            values: vec!["ab".into(), "integer".into()],
        };
        assert_eq!(
            redact_error("no such table: 'ab'", &two_byte_rules),
            "no such table: '<redacted>'"
        );
        assert_eq!(
            redact_error("no such table: ab", &two_byte_rules),
            "no such table: ab"
        );
        assert_eq!(
            redact_error("invalid input syntax for type integer", &two_byte_rules),
            "invalid input syntax for type <redacted>"
        );

        let unquoted_err = "bad literal abc_secret in query";
        assert_eq!(
            redact_error(unquoted_err, &rules),
            "bad literal <redacted> in query"
        );
    }

    #[test]
    fn redaction_scopes_apply_and_restore() {
        assert_eq!(redact("SELECT 'secret'").0, "SELECT 'secret'");
        let rules: Redactions = Arc::new(RedactionRules {
            statements: vec![("'secret'".into(), ":p".into())],
            values: vec!["secret".into()],
        });
        let inside = with_thread_redactions(Some(rules.clone()), || {
            assert!(current_redactions().is_some());
            redact("SELECT 'secret'").0
        });
        assert_eq!(inside, "SELECT :p");
        assert!(current_redactions().is_none(), "scope restored on exit");
        let in_task = crate::get_runtime().block_on(with_redactions(rules, async {
            redact("SELECT 'secret'").0
        }));
        assert_eq!(in_task, "SELECT :p");
    }
}
