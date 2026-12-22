#![allow(dead_code)]
use super::*;
use db_wire::script::{ScriptControl, ScriptEvent, ScriptOutcome};

enum ExecutionKind {
    Script,
    Plan { analyze: bool },
    Settings(super::session_controls::SessionSetting),
    Schema(String),
}

impl Workspace {
    pub(super) fn start_pinned_script(
        &mut self,
        index: usize,
        driver: Arc<dyn DatabaseDriver>,
        statements: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(statements) = self.plan_user_transactions(index, statements, cx) else {
            return;
        };
        let timeout = self.tabs[index].statement_timeout();
        self.start_pinned_execution(
            index,
            driver,
            statements,
            ExecutionKind::Script,
            timeout,
            cx,
        );
    }

    pub(super) fn start_pinned_session_settings(
        &mut self,
        index: usize,
        driver: Arc<dyn DatabaseDriver>,
        statements: Vec<String>,
        setting: super::session_controls::SessionSetting,
        cx: &mut Context<Self>,
    ) {
        const SETTINGS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
        self.tabs[index].run_source = None;
        self.start_pinned_execution(
            index,
            driver,
            statements,
            ExecutionKind::Settings(setting),
            Some(SETTINGS_TIMEOUT),
            cx,
        );
    }

    pub(super) fn start_pinned_schema_change(
        &mut self,
        index: usize,
        driver: Arc<dyn DatabaseDriver>,
        statements: Vec<String>,
        schema: String,
        cx: &mut Context<Self>,
    ) {
        self.tabs[index].run_source = None;
        self.start_pinned_execution(
            index,
            driver,
            statements,
            ExecutionKind::Schema(schema),
            Some(std::time::Duration::from_secs(15)),
            cx,
        );
    }

    pub(super) fn start_pinned_plan(
        &mut self,
        index: usize,
        driver: Arc<dyn DatabaseDriver>,
        sql: String,
        analyze: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(statements) = self.plan_user_transactions(index, vec![sql], cx) else {
            return;
        };
        let timeout = self.tabs[index].statement_timeout();
        self.start_pinned_execution(
            index,
            driver,
            statements,
            ExecutionKind::Plan { analyze },
            timeout,
            cx,
        );
    }

    fn plan_user_transactions(
        &mut self,
        index: usize,
        statements: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Option<Vec<String>> {
        let tab_id = self.tabs[index].id;
        match plan_tab_transactions(
            self.tab_provider(index),
            self.tabs[index].manual_transactions,
            &self.tabs[index].transaction_state,
            self.tabs[index].lost_transaction,
            tab_id,
            statements,
            &mut self.pending_redactions,
        ) {
            Ok(statements) => Some(statements),
            Err(error) => {
                self.tabs[index].current_result.last_error = Some(error);
                cx.notify();
                None
            }
        }
    }

    fn start_pinned_execution(
        &mut self,
        index: usize,
        driver: Arc<dyn DatabaseDriver>,
        statements: Vec<String>,
        kind: ExecutionKind,
        timeout: Option<std::time::Duration>,
        cx: &mut Context<Self>,
    ) {
        let tab_id = self.tabs[index].id;
        let redactions = self
            .pending_redactions
            .take()
            .filter(|(id, _)| *id == tab_id)
            .map(|(_, pairs)| pairs)
            .unwrap_or_default();
        self.tab_redactions.remove(&tab_id);
        if self.tabs[index].current_result.grid.changeset.is_dirty()
            || self.tabs[index].current_result.grid.editing_cell.is_some()
        {
            self.tabs[index].current_result.last_error =
                Some("Save or Cancel result edits before running SQL".into());
            cx.notify();
            return;
        }
        let mut control = super::transaction_mode::script_control(
            self.tab_provider(index),
            !matches!(kind, ExecutionKind::Settings(_) | ExecutionKind::Schema(_))
                && self.tabs[index].manual_transactions,
            timeout,
        );
        if let ExecutionKind::Plan { analyze } = kind {
            control = control.with_plan(self.tab_provider(index), analyze);
        }
        if !redactions.is_empty() {
            control = control.with_redactions(redactions.statements, redactions.values);
        }
        let control = Arc::new(control);
        let tab = &mut self.tabs[index];
        let tab_id = tab.id;
        let Some(connection_id) = tab.connection_id.clone() else {
            return;
        };
        let Some(run) =
            self.operations
                .begin_script(tab_id, connection_id, driver.clone(), control.clone())
        else {
            return;
        };
        if tab.transaction_state == "Session closed" {
            tab.set_transaction_state("Idle");
        }
        tab.pending_statements.clear();
        tab.current_result.last_error = None;
        tab.export.message = None;
        tab.script_status = Some("Opening tab session…".into());
        let (tx, rx) = flume::unbounded();
        db_wire::get_runtime().spawn(db_wire::script::run_tab_script(
            driver,
            statements,
            control.clone(),
            tx,
            Arc::downgrade(&tab.tab_session),
        ));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut finished = false;
            while let Ok(event) = rx.recv_async().await {
                finished = matches!(event, ScriptEvent::Finished(_));
                let applied = this.update(cx, |this, cx| {
                    this.apply_pinned_script_event(run, tab_id, event, &control, &kind);
                    this.notify_result(cx);
                });
                if applied.is_err() {
                    control.request_cancel();
                    return;
                }
                if finished {
                    return;
                }
            }
            if !finished {
                let _ = this.update(cx, |this, cx| {
                    this.apply_pinned_script_event(
                        run,
                        tab_id,
                        ScriptEvent::Finished(ScriptOutcome {
                            error: Some("Script worker stopped before completion".into()),
                            ..Default::default()
                        }),
                        &control,
                        &kind,
                    );
                    this.notify_result(cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn transaction_command(&mut self, sql: &str, cx: &mut Context<Self>) {
        if self.execution_busy(cx) {
            return;
        }
        let index = self.active_tab;
        if self
            .tabs
            .get(index)
            .is_some_and(|tab| tab.table_name.is_some())
        {
            let boundary = match sql {
                "COMMIT" => super::table_session::Boundary::Commit,
                "ROLLBACK" => super::table_session::Boundary::Rollback,
                _ => return,
            };
            self.apply_table_transaction(boundary, cx);
            return;
        }
        if let Some(driver) = self.tab_session(index).driver.clone()
            && driver.supports_script_session()
        {
            // This SQL is not in the editor
            self.tabs[index].run_source = None;
            self.start_pinned_script(index, driver, vec![sql.into()], cx);
        }
    }

    fn apply_pinned_script_event(
        &mut self,
        run: u64,
        tab_id: u64,
        event: ScriptEvent,
        control: &ScriptControl,
        kind: &ExecutionKind,
    ) {
        if !self.operations.matches(run, tab_id) {
            control.request_cancel();
            return;
        }
        let finished = matches!(event, ScriptEvent::Finished(_));
        let index = self.tabs.iter().position(|tab| {
            tab.id == tab_id
                && self.operations.active().is_some_and(|op| {
                    tab.connection_id.as_deref() == Some(op.connection_id.as_str())
                })
        });
        let Some(index) = index else {
            control.request_cancel();
            if finished {
                self.operations.finish(run);
            }
            return;
        };
        let provider = self.tab_provider(index);
        let tab = &mut self.tabs[index];
        match event {
            ScriptEvent::TransactionState { active } => {
                tab.record_script_state(kind, if active { "In transaction" } else { "Idle" });
            }
            ScriptEvent::TransactionFailed => {
                tab.record_script_state(kind, failed_transaction_state(provider));
            }
            ScriptEvent::StatementStarted { sql } => {
                let logged_sql = control.redact_sql(&sql);
                if let Some(connection) = &tab.connection_id {
                    self.query_history
                        .record(connection.clone(), logged_sql.clone());
                }
                let is_plan = super::transaction_mode::statement_is_plan(
                    matches!(kind, ExecutionKind::Plan { .. }),
                    &sql,
                );
                tab.begin_session_statement(sql, &logged_sql, is_plan);
                tab.requested_plan_provider = is_plan.then_some(provider);
                tab.script_status = Some("Running script on a dedicated session…".into());
            }
            ScriptEvent::Stream(event) => {
                if matches!(event, StreamEvent::Completed { .. })
                    && let Some(sql) = &tab.current_result.script_sql
                    && let Some(state) =
                        super::transaction_mode::transaction_transition(provider, sql)
                {
                    tab.set_transaction_state(state);
                }
                let event = redact_stream_event(event, |text| control.redact_error(text));
                tab.apply_stream_event(event);
            }
            ScriptEvent::CleaningUp => {
                tab.set_transaction_state("Session closed");
                tab.script_status =
                    Some("Closing script session and rolling back any open transaction…".into());
            }
            ScriptEvent::Finished(outcome) => {
                let mut outcome = redact_script_outcome(outcome, control);
                if let ExecutionKind::Settings(setting) = kind
                    && outcome.error.is_none()
                    && outcome.cleanup_error.is_none()
                    && !outcome.cancelled
                {
                    match setting {
                        super::session_controls::SessionSetting::AutoCommit(enabled) => {
                            tab.manual_transactions = !enabled
                        }
                        super::session_controls::SessionSetting::Isolation(level) => {
                            tab.session_isolation = Some(*level)
                        }
                    }
                }
                if let ExecutionKind::Schema(expected) = kind
                    && outcome.error.is_none()
                    && !outcome.cancelled
                    && !schema_readback_matches(
                        tab.current_result.grid.pager.as_deref(),
                        expected,
                        provider,
                    )
                {
                    outcome.error = Some(format!(
                        "Server did not confirm {expected} as the current schema"
                    ));
                }
                if outcome.cancelled || outcome.cleanup_error.is_some() {
                    tab.set_transaction_state("Session closed");
                }
                let message = if !outcome.cancelled
                    && outcome.error.is_none()
                    && outcome.cleanup_error.is_none()
                {
                    format!("Tab session open · {}", tab.transaction_state)
                } else {
                    format!("{} · {}", outcome_message(&outcome), tab.transaction_state)
                };
                if outcome.cancelled || outcome.error.is_some() || outcome.cleanup_error.is_some() {
                    if !tab.execution_log.is_active() {
                        tab.execution_log
                            .start("Execution stopped / session feedback");
                    }
                    tab.finish_failed_run(message, blames_statement(&outcome));
                } else {
                    tab.run_source = None;
                    tab.script_status = Some(message);
                }
                self.operations.finish(run);
            }
        }
    }
}

impl TabState {
    /// Records the state the driver reported. After a lost transaction that is a new session, but
    /// only the user's own SQL settles the loss; a setting or schema change must not hide it.
    fn record_script_state(&mut self, kind: &ExecutionKind, state: &str) {
        self.set_transaction_state(state);
        if matches!(kind, ExecutionKind::Script | ExecutionKind::Plan { .. }) {
            self.lost_transaction = false;
        }
    }
}

fn schema_readback_matches(
    pager: Option<&db_wire::QueryResultPager>,
    expected: &str,
    provider: DbDriverKind,
) -> bool {
    pager
        .and_then(|pager| pager.get_cell(0, 0))
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .is_some_and(|schema| {
            if provider == DbDriverKind::Db2 {
                schema.trim_end() == expected
            } else {
                schema == expected
            }
        })
}

/// Shown when the driver reports that the transaction needs a rollback.
fn failed_transaction_state(provider: DbDriverKind) -> &'static str {
    transaction_error_state(provider).unwrap_or("Transaction failed; Rollback required")
}

/// Providers whose failed transaction can also recover through ROLLBACK TO.
fn transaction_error_state(provider: DbDriverKind) -> Option<&'static str> {
    match provider {
        DbDriverKind::Postgres => Some(super::transaction_mode::FAILED_TRANSACTION_STATE),
        _ => None,
    }
}

fn outcome_message(outcome: &ScriptOutcome) -> String {
    let mut message = match (&outcome.error, outcome.cancelled) {
        (Some(error), _) => format!("SQL stopped: {error}. Earlier committed/autocommit statements may remain applied"),
        (None, true) => "Script cancelled; session closed. Earlier committed/autocommit statements may remain applied".into(),
        (None, false) if outcome.cleanup_error.is_some() => "Script statements finished; session cleanup failed".into(),
        (None, false) => "Script complete; dedicated session closed".into(),
    };
    if let Some(error) = &outcome.cleanup_error {
        message.push_str(&format!(". {error}"));
    }
    message
}

/// Whether the statement that was running is at fault. A timeout sets both `error` and
/// `cancelled`; a cancel by the user sets no error.
fn blames_statement(outcome: &ScriptOutcome) -> bool {
    outcome.error.is_some()
}

fn plan_tab_transactions(
    provider: DbDriverKind,
    manual: bool,
    initial_state: &str,
    lost_transaction: bool,
    tab_id: u64,
    statements: Vec<String>,
    pending_redactions: &mut Option<(u64, db_wire::sql_observer::RedactionRules)>,
) -> Result<Vec<String>, String> {
    let result =
        super::transaction_mode::check_lost_transaction(provider, lost_transaction, &statements)
            .and_then(|()| {
                super::transaction_mode::manual_statements(
                    provider,
                    manual,
                    initial_state,
                    statements,
                )
            });
    if result.is_err()
        && pending_redactions
            .as_ref()
            .is_some_and(|(id, _)| *id == tab_id)
    {
        *pending_redactions = None;
    }
    result
}

pub(super) fn redact_stream_event(
    event: StreamEvent,
    redact: impl Fn(&str) -> String,
) -> StreamEvent {
    match event {
        StreamEvent::Error(error) => StreamEvent::Error(redact(&error)),
        StreamEvent::Notice(notice) => StreamEvent::Notice(redact(&notice)),
        other => other,
    }
}

fn redact_script_outcome(outcome: ScriptOutcome, control: &ScriptControl) -> ScriptOutcome {
    ScriptOutcome {
        cancelled: outcome.cancelled,
        error: outcome.error.map(|err| control.redact_error(&err)),
        cleanup_error: outcome.cleanup_error.map(|err| control.redact_error(&err)),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ExecutionKind, outcome_message, plan_tab_transactions, redact_script_outcome,
        redact_stream_event,
    };
    use crate::workspace::TabState;
    use db_wire::StreamEvent;
    use db_wire::script::{ScriptControl, ScriptOutcome};
    use db_wire::sql_observer::{RedactionRules, redact_error};

    #[test]
    fn errors_and_timeouts_blame_the_statement_but_a_cancel_does_not() {
        let outcome = |error: Option<&str>, cancelled, cleanup: Option<&str>| ScriptOutcome {
            error: error.map(Into::into),
            cancelled,
            cleanup_error: cleanup.map(Into::into),
        };
        assert!(super::blames_statement(&outcome(
            Some("no such column"),
            false,
            None
        )));
        assert!(super::blames_statement(&outcome(
            Some("timed out"),
            true,
            None
        )));
        assert!(!super::blames_statement(&outcome(None, true, None)));
        assert!(!super::blames_statement(&outcome(
            None,
            false,
            Some("rollback failed")
        )));
    }

    #[test]
    fn failed_state_offers_savepoint_recovery_only_where_the_provider_has_it() {
        use crate::workspace::transaction_mode::{FAILED_TRANSACTION_STATE, manual_statements};
        use db_wire::DbDriverKind;
        let state = super::failed_transaction_state(DbDriverKind::Postgres);
        assert_eq!(state, FAILED_TRANSACTION_STATE);
        assert_eq!(
            manual_statements(
                DbDriverKind::Postgres,
                true,
                state,
                vec!["ROLLBACK TO kept".into(), "SELECT 1".into()],
            )
            .unwrap(),
            ["ROLLBACK TO kept", "SELECT 1"]
        );
        for provider in [DbDriverKind::SqlServer, DbDriverKind::MySql] {
            assert_eq!(
                super::failed_transaction_state(provider),
                "Transaction failed; Rollback required"
            );
        }
    }

    #[test]
    fn script_commit_is_refused_only_after_a_lost_transaction() {
        use crate::workspace::session_controls::SessionSetting;
        use crate::workspace::transaction_mode::FAILED_TRANSACTION_STATE;
        use db_wire::DbDriverKind::{Postgres, Sqlite};
        for manual in [false, true] {
            let commit = |tab: &TabState, provider| {
                plan_tab_transactions(
                    provider,
                    manual,
                    &tab.transaction_state,
                    tab.lost_transaction,
                    tab.id,
                    vec!["COMMIT".into()],
                    &mut None,
                )
            };
            let mut tab = TabState::blank(1);
            tab.set_transaction_state("Session closed");
            assert_eq!(commit(&tab, Postgres).unwrap(), ["COMMIT"]);
            for open in ["In transaction", FAILED_TRANSACTION_STATE] {
                tab.record_script_state(&ExecutionKind::Script, open);
                tab.set_transaction_state("Session closed");
                assert!(commit(&tab, Postgres).is_err());
                assert_eq!(commit(&tab, Sqlite).unwrap(), ["COMMIT"]);
                // The next run starts from Idle; if its session cannot open, nothing is reported.
                tab.set_transaction_state("Idle");
                assert!(commit(&tab, Postgres).is_err());
                tab.set_transaction_state("Session closed");
                assert!(commit(&tab, Postgres).is_err());
                for kind in [
                    ExecutionKind::Settings(SessionSetting::AutoCommit(true)),
                    ExecutionKind::Schema("public".into()),
                ] {
                    tab.record_script_state(&kind, "Idle");
                    assert!(commit(&tab, Postgres).is_err());
                }
                for kind in [
                    ExecutionKind::Script,
                    ExecutionKind::Plan { analyze: false },
                ] {
                    tab.lost_transaction = true;
                    tab.record_script_state(&kind, "Idle");
                    assert_eq!(commit(&tab, Postgres).unwrap(), ["COMMIT"]);
                }
            }
        }
    }

    #[test]
    fn transaction_errors_do_not_assume_postgres_failure_semantics() {
        assert!(
            super::transaction_error_state(db_wire::DbDriverKind::Postgres)
                .unwrap()
                .contains("Transaction failed")
        );
        assert_eq!(
            super::transaction_error_state(db_wire::DbDriverKind::Sqlite),
            None
        );
        assert_eq!(
            super::transaction_error_state(db_wire::DbDriverKind::MySql),
            None
        );
    }

    #[test]
    fn errors_and_cleanup_failure_do_not_claim_all_writes_were_rolled_back() {
        let message = outcome_message(&ScriptOutcome {
            error: Some("COMMIT acknowledgement lost".into()),
            cancelled: false,
            cleanup_error: Some("connection closed".into()),
        });
        assert!(message.contains("COMMIT acknowledgement lost"));
        assert!(message.contains("Earlier committed/autocommit statements may remain applied"));
        assert!(message.contains("connection closed"));
        assert!(!message.contains("Script complete"));
        assert!(
            !outcome_message(&ScriptOutcome {
                cleanup_error: Some("rollback failed".into()),
                ..Default::default()
            })
            .contains("Script complete")
        );
        assert!(
            outcome_message(&ScriptOutcome {
                cancelled: true,
                ..Default::default()
            })
            .contains("Script cancelled")
        );
    }

    #[test]
    fn redacts_bound_values_from_stream_errors_notices_and_script_outcomes() {
        let secret = "qa_hidden_binding_w04";
        let rules = RedactionRules {
            statements: vec![(
                format!("SELECT * FROM t WHERE id = '{secret}'"),
                "SELECT * FROM t WHERE id = :id".into(),
            )],
            values: vec![secret.into()],
        };
        let control = ScriptControl::default()
            .with_redactions(rules.statements.clone(), rules.values.clone());

        let err_event = redact_stream_event(
            StreamEvent::Error(format!(
                r#"invalid input syntax for type integer: "{secret}""#
            )),
            |text| redact_error(text, &rules),
        );
        let notice_event = redact_stream_event(
            StreamEvent::Notice(format!("NOTICE: parameter '{secret}' coerced")),
            |text| control.redact_error(text),
        );
        let passthrough = redact_stream_event(
            StreamEvent::Completed {
                total_rows: 3,
                elapsed_ms: 5,
            },
            |text| control.redact_error(text),
        );
        assert!(matches!(
            passthrough,
            StreamEvent::Completed {
                total_rows: 3,
                elapsed_ms: 5
            }
        ));

        let mut tab = TabState::blank(1);
        tab.begin_session_statement(
            format!("SELECT * FROM t WHERE id = '{secret}'"),
            "SELECT * FROM t WHERE id = :id",
            false,
        );
        tab.apply_stream_event(notice_event);
        tab.apply_stream_event(err_event);
        assert!(
            !tab.current_result
                .last_error
                .as_deref()
                .unwrap()
                .contains(secret)
        );
        assert!(
            tab.execution_log
                .messages()
                .all(|msg| !msg.contains(secret))
        );

        let outcome = redact_script_outcome(
            ScriptOutcome {
                cancelled: false,
                error: Some(format!("syntax error near '{secret}'")),
                cleanup_error: Some(format!("cleanup failed on {secret}")),
            },
            &control,
        );
        assert!(!outcome.error.as_deref().unwrap().contains(secret));
        assert!(!outcome.cleanup_error.as_deref().unwrap().contains(secret));
    }

    #[test]
    fn plan_error_clears_matching_pending_redactions_only() {
        let sample_rules = RedactionRules {
            statements: vec![("SELECT 'secret'".into(), "SELECT :p".into())],
            values: vec!["secret".into()],
        };
        let mut pending = Some((7, sample_rules.clone()));
        let err = plan_tab_transactions(
            db_wire::DbDriverKind::Postgres,
            true,
            "Unknown state",
            false,
            7,
            vec!["SELECT 'secret'".into()],
            &mut pending,
        );
        assert!(err.is_err());
        assert!(
            pending.is_none(),
            "matching tab's pending redactions cleared"
        );

        let mut other_tab_pending = Some((99, sample_rules));
        let err = plan_tab_transactions(
            db_wire::DbDriverKind::Postgres,
            true,
            "Unknown state",
            false,
            7,
            vec!["SELECT 'secret'".into()],
            &mut other_tab_pending,
        );
        assert!(err.is_err());
        assert!(
            other_tab_pending.is_some(),
            "unrelated tab's pending redactions preserved"
        );
    }
}
