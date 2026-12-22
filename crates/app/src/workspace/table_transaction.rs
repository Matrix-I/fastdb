//! Table tab session actions preserve the table grid instead of creating SQL result tabs.
use super::connections::DISCONNECTED_STATUS;
use super::session_controls::SessionSetting;
use super::table_session::{self, Boundary};
use super::*;
use db_wire::script::{ScriptControl, ScriptEvent, ScriptOutcome};

const APPLYING: &str = "Applying table transaction…";
const FAILED_TRANSACTION_REFUSAL: &str =
    "The transaction failed, so its changes were not saved; Rollback is required";
const FAILED_TRANSACTION_REFUSAL_WITH_EDITS: &str = "The transaction failed, so its changes were \
     not saved; Rollback is required and also discards the staged edits";
const LOST_TRANSACTION_REFUSAL: &str = "The session closed with an open transaction, so edits \
     saved earlier in it may be lost; reload the table to check";
const LOST_TRANSACTION_REFUSAL_WITH_EDITS: &str = "The session closed with an open transaction, \
     so edits saved earlier in it may be lost. The staged edits are kept; repeat Save or Commit \
     to write only those, unless an unconfirmed Commit already saved them";
const EARLIER_EDITS_LOST: &str = "Edits saved earlier in this transaction may be lost";

fn table_session_status(state: &str) -> String {
    format!("Table session · {state}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TableAction {
    Run,
    NothingToDo,
    Refuse(&'static str),
}

/// What Save, Commit or Rollback does on a table tab. PostgreSQL would answer COMMIT of a failed
/// transaction by rolling it back, so that is refused and staged edits stay in the grid. After a
/// lost transaction a new one would hide that its edits are gone.
fn table_action(
    provider: db_wire::DbDriverKind,
    state: &str,
    lost_transaction: bool,
    boundary: Boundary,
    has_edits: bool,
) -> TableAction {
    let lost = lost_transaction && provider == db_wire::DbDriverKind::Postgres;
    let failed = provider == db_wire::DbDriverKind::Postgres
        && state == super::transaction_mode::FAILED_TRANSACTION_STATE;
    match (boundary, has_edits) {
        (Boundary::Save | Boundary::Commit, true) if lost => {
            TableAction::Refuse(LOST_TRANSACTION_REFUSAL_WITH_EDITS)
        }
        (Boundary::Commit, false) if lost => TableAction::Refuse(LOST_TRANSACTION_REFUSAL),
        (Boundary::Save | Boundary::Commit, true) if failed => {
            TableAction::Refuse(FAILED_TRANSACTION_REFUSAL_WITH_EDITS)
        }
        (Boundary::Commit, false) if failed => TableAction::Refuse(FAILED_TRANSACTION_REFUSAL),
        (Boundary::Save, false) => TableAction::NothingToDo,
        (Boundary::Commit, false) if state != "In transaction" => TableAction::NothingToDo,
        (Boundary::Rollback, false) if matches!(state, "Idle" | "Session closed") => {
            TableAction::NothingToDo
        }
        _ => TableAction::Run,
    }
}

impl TabState {
    /// Records a table tab's transaction state. The PostgreSQL footer follows it, but an
    /// unchanged state only replaces the progress text, because the footer hides the fetch
    /// summary. For the same reason a new idle session clears the status of the closed one.
    fn set_table_transaction_state(&mut self, provider: db_wire::DbDriverKind, state: &str) {
        let outdated =
            self.transaction_state != state || self.script_status.as_deref() == Some(APPLYING);
        let reopened = self.transaction_state == "Session closed" && state == "Idle";
        self.set_transaction_state(state);
        if provider != db_wire::DbDriverKind::Postgres || !outdated {
            return;
        }
        if !reopened {
            self.script_status = Some(table_session_status(state));
        } else if self.script_status.as_deref().is_some_and(|status| {
            matches!(status, APPLYING | DISCONNECTED_STATUS)
                || status == table_session_status("Session closed")
        }) {
            self.script_status = None;
        }
    }

    /// Decides what `boundary` does. A refusal tells the user about a lost transaction, so
    /// repeating the action then runs; Rollback discards its edits anyway.
    pub(super) fn plan_table_transaction(
        &mut self,
        provider: db_wire::DbDriverKind,
        boundary: Boundary,
    ) -> TableAction {
        let action = table_action(
            provider,
            &self.transaction_state,
            self.lost_transaction,
            boundary,
            self.current_result.grid.changeset.is_dirty(),
        );
        if boundary == Boundary::Rollback || matches!(action, TableAction::Refuse(_)) {
            self.lost_transaction = false;
        }
        action
    }

    /// Records the state after `boundary` ran and returns the error to show.
    pub(super) fn record_table_outcome(
        &mut self,
        provider: db_wire::DbDriverKind,
        boundary: Boundary,
        outcome: table_session::Outcome,
    ) -> Option<String> {
        self.set_table_transaction_state(provider, &outcome.state);
        // The user wanted to discard the edits, so losing them needs no warning.
        if boundary == Boundary::Rollback {
            self.lost_transaction = false;
        }
        let error = outcome.error?;
        if self.lost_transaction && provider == db_wire::DbDriverKind::Postgres {
            let error = error.trim_end_matches('.');
            return Some(format!("{error}. {EARLIER_EDITS_LOST}"));
        }
        Some(error)
    }

    /// Applies an event of a running table read; returns the error when its rows cannot be used.
    pub(super) fn apply_table_read_event(
        &mut self,
        provider: db_wire::DbDriverKind,
        event: ScriptEvent,
    ) -> Option<String> {
        match event {
            ScriptEvent::Stream(event) => {
                if let super::tab_state::QueryStatus::Failed(error) = self.apply_stream_event(event)
                {
                    return Some(error);
                }
            }
            ScriptEvent::TransactionState { active } => {
                let state = if active { "In transaction" } else { "Idle" };
                self.set_table_transaction_state(provider, state)
            }
            ScriptEvent::TransactionFailed => self.set_table_transaction_state(
                provider,
                super::transaction_mode::FAILED_TRANSACTION_STATE,
            ),
            ScriptEvent::CleaningUp => self.set_table_transaction_state(provider, "Session closed"),
            _ => {}
        }
        None
    }

    /// Applies the end of a table read: `completed` is its completion event, if one arrived.
    pub(super) fn finish_table_read(
        &mut self,
        provider: db_wire::DbDriverKind,
        outcome: ScriptOutcome,
        completed: Option<StreamEvent>,
        stream_error: Option<String>,
    ) {
        let error = outcome.error.or(outcome.cleanup_error).or(stream_error);
        let event = if outcome.cancelled {
            StreamEvent::Error(
                "Table query cancelled; transaction rolled back and session closed".into(),
            )
        } else if let Some(error) = error {
            StreamEvent::Error(error)
        } else {
            completed.unwrap_or_else(|| {
                StreamEvent::Error("Table query ended without completion".into())
            })
        };
        if outcome.cancelled {
            self.set_table_transaction_state(provider, "Session closed");
        }
        self.apply_stream_event(event);
    }
}

impl Workspace {
    pub(super) fn apply_table_transaction(&mut self, boundary: Boundary, cx: &mut Context<Self>) {
        if self.execution_busy(cx) {
            return;
        }
        if !self.commit_cell_edit() {
            cx.notify();
            return;
        }
        let index = self.active_tab;
        if self
            .tabs
            .get(index)
            .is_none_or(|tab| tab.table_name.is_none())
        {
            return;
        }
        let Some(driver) = self
            .tab_session(index)
            .driver
            .clone()
            .filter(|driver| driver.supports_script_session() && !driver.is_read_only())
        else {
            return;
        };
        let provider = self.tab_provider(index);
        let tab = &mut self.tabs[index];
        let action = tab.plan_table_transaction(provider, boundary);
        if let TableAction::Refuse(refusal) = action {
            tab.current_result.last_error = Some(refusal.into());
            cx.notify();
            return;
        }
        if tab.schema_stale && boundary != Boundary::Rollback {
            self.tabs[index].current_result.last_error =
                Some("Schema changed; cancel staged edits and reload before saving".into());
            cx.notify();
            return;
        }
        let statements = if boundary == Boundary::Rollback {
            Vec::new()
        } else {
            match self.table_edit_statements(index) {
                Ok(statements) => statements,
                Err(error) => {
                    self.tabs[index].current_result.last_error = Some(error);
                    cx.notify();
                    return;
                }
            }
        };
        if action == TableAction::NothingToDo {
            return;
        }
        let tab = &self.tabs[index];
        let Some(connection_id) = tab.connection_id.clone() else {
            return;
        };
        let id = tab.id;
        let state = tab.transaction_state.clone();
        let owner = Arc::downgrade(&tab.tab_session);
        let saved = tab.current_result.grid.changeset.clone();
        let Some(run) =
            self.operations
                .begin(id, connection_id, driver.clone(), OperationKind::Save)
        else {
            return;
        };
        self.tabs[index].current_result.last_error = None;
        self.tabs[index].script_status = Some(APPLYING.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = db_wire::run_on_shared_runtime(async move {
                Ok::<_, anyhow::Error>(
                    table_session::apply(driver, owner, provider, state, statements, boundary)
                        .await,
                )
            })
            .await
            .unwrap_or_else(|error| {
                table_session::Outcome::failed("Session closed", format!("{error:#}"))
            });
            let _ = this.update(cx, |this, cx| {
                if !this.operations.finish(run) {
                    return;
                }
                let Some(index) = this.tabs.iter().position(|tab| tab.id == id) else {
                    return;
                };
                let tab = &mut this.tabs[index];
                if let Some(error) = tab.record_table_outcome(provider, boundary, outcome) {
                    tab.current_result.last_error = Some(error);
                    cx.notify();
                    return;
                }
                let cleared = if boundary == Boundary::Rollback {
                    tab.current_result.grid.clear_saved_edits();
                    tab.close_record_view();
                    true
                } else {
                    tab.finish_row_save(&saved, Ok(0))
                };
                tab.script_status = Some(table_session_status(&tab.transaction_state));
                if cleared {
                    this.run_saved_query(id, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn apply_table_setting(
        &mut self,
        index: usize,
        driver: Arc<dyn DatabaseDriver>,
        setting: SessionSetting,
        statements: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let tab = &self.tabs[index];
        let Some(connection_id) = tab.connection_id.clone() else {
            return;
        };
        let id = tab.id;
        let provider = self.tab_provider(index);
        let owner = Arc::downgrade(&tab.tab_session);
        let Some(run) =
            self.operations
                .begin(id, connection_id, driver.clone(), OperationKind::Save)
        else {
            return;
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = db_wire::run_on_shared_runtime(async move {
                let mut state = None;
                for sql in statements {
                    let result = table_session::statement(driver.clone(), owner.clone(), sql)
                        .await
                        .map_err(anyhow::Error::msg)?;
                    if result.active.is_some() {
                        state = result.active;
                    }
                }
                Ok::<_, anyhow::Error>(state)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if !this.operations.finish(run) {
                    return;
                }
                let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else {
                    return;
                };
                match result {
                    Ok(active) => {
                        match setting {
                            SessionSetting::AutoCommit(enabled) => {
                                tab.manual_transactions = !enabled
                            }
                            SessionSetting::Isolation(level) => tab.session_isolation = Some(level),
                        }
                        if let Some(active) = active {
                            tab.set_table_transaction_state(
                                provider,
                                if active { "In transaction" } else { "Idle" },
                            );
                        }
                        tab.current_result.last_error = None;
                    }
                    Err(error) => tab.current_result.last_error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Workspace {
    pub(super) fn start_table_query(
        &mut self,
        index: usize,
        driver: Arc<dyn DatabaseDriver>,
        sql: String,
        paged: bool,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        let provider = self.tab_provider(index);
        let tab = &mut self.tabs[index];
        if !append {
            tab.filter_timeline
                .record(super::filter_timeline::FilterSnapshot {
                    sql: tab.filter_sql.clone(),
                    order: tab.current_result.grid.ordering.clone(),
                    fetch_size: tab.current_result.fetch.size,
                    criteria: tab.filter_spec.clone(),
                });
        }
        tab.execution_log.start(&sql);
        tab.begin_fetch(paged, append);
        let id = tab.id;
        let Some(connection) = tab.connection_id.clone() else {
            return;
        };
        let owner = Arc::downgrade(&tab.tab_session);
        let timeout = tab.statement_timeout();
        let query_timeout = timeout
            .map(|t| t + std::time::Duration::from_secs(30))
            .unwrap_or(std::time::Duration::from_secs(60));
        let control = Arc::new(ScriptControl::with_timeout(timeout));
        let Some(run) =
            self.operations
                .begin_script(id, connection, driver.clone(), control.clone())
        else {
            return;
        };
        let (tx, rx) = flume::bounded(64);
        let run_control = control.clone();
        let feedback = tx.clone();
        db_wire::get_runtime().spawn(async move {
            let result = tokio::time::timeout(
                query_timeout,
                db_wire::script::run_tab_script(driver, vec![sql], run_control, tx, owner.clone()),
            )
            .await;
            if result.is_err() {
                if let Some(owner) = owner.upgrade() {
                    owner.close();
                }
                let _ = feedback.send_async(ScriptEvent::CleaningUp).await;
                let _ = feedback
                    .send_async(ScriptEvent::Finished(ScriptOutcome {
                        error: Some("Table query timed out; session closed".into()),
                        ..Default::default()
                    }))
                    .await;
            }
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut terminal = None;
            let mut stream_error = None;
            let mut finished = false;
            while let Ok(event) = rx.recv_async().await {
                let final_outcome = match event {
                    ScriptEvent::Stream(StreamEvent::Completed {
                        total_rows,
                        elapsed_ms,
                    }) => {
                        terminal = Some(StreamEvent::Completed {
                            total_rows,
                            elapsed_ms,
                        });
                        continue;
                    }
                    ScriptEvent::Stream(StreamEvent::Error(error)) => {
                        stream_error = Some(error);
                        continue;
                    }
                    ScriptEvent::Finished(outcome) => Some(outcome),
                    event => {
                        let result = this.update(cx, |this, cx| {
                            if !this.operations.matches(run, id) {
                                return;
                            }
                            let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) else {
                                control.request_cancel();
                                return;
                            };
                            if let Some(error) = tab.apply_table_read_event(provider, event) {
                                stream_error = Some(error);
                                control.request_cancel();
                            }
                            this.notify_result(cx);
                        });
                        if result.is_err() {
                            control.request_cancel();
                            return;
                        }
                        None
                    }
                };
                if let Some(outcome) = final_outcome {
                    let _ = this.update(cx, |this, cx| {
                        if !this.operations.finish(run) {
                            return;
                        }
                        if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) {
                            tab.finish_table_read(
                                provider,
                                outcome,
                                terminal.take(),
                                stream_error.take(),
                            );
                        }
                        this.notify_result(cx);
                    });
                    finished = true;
                    break;
                }
            }
            if !finished {
                let _ = this.update(cx, |this, cx| {
                    if this.operations.finish(run) {
                        if let Some(tab) = this.tabs.iter_mut().find(|tab| tab.id == id) {
                            tab.tab_session.close();
                            tab.set_table_transaction_state(provider, "Session closed");
                            tab.current_result.last_error =
                                Some("Table worker stopped; session closed".into());
                        }
                        this.notify_result(cx);
                    }
                });
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{APPLYING, Boundary, DISCONNECTED_STATUS, TableAction, table_action};
    use crate::workspace::TabState;
    use crate::workspace::table_session::Outcome;
    use crate::workspace::transaction_mode::FAILED_TRANSACTION_STATE;
    use db_wire::DbDriverKind::{Db2, MariaDb, MySql, Oracle, Postgres, SqlServer, Sqlite};
    use db_wire::StreamEvent;
    use db_wire::script::ScriptOutcome;

    #[test]
    fn table_action_runs_refuses_or_ignores_each_boundary() {
        use super::{
            FAILED_TRANSACTION_REFUSAL as REFUSAL,
            FAILED_TRANSACTION_REFUSAL_WITH_EDITS as REFUSAL_WITH_EDITS,
            LOST_TRANSACTION_REFUSAL as LOST,
            LOST_TRANSACTION_REFUSAL_WITH_EDITS as LOST_WITH_EDITS,
        };
        use Boundary::{Commit, Rollback, Save};
        use TableAction::{NothingToDo, Refuse, Run};
        const OTHER_FAILED: &str = "Transaction failed; Rollback required";
        // Expected actions without and with staged edits, for Save, Commit and Rollback.
        let idle = [[NothingToDo, Run], [NothingToDo, Run], [NothingToDo, Run]];
        let open = [[NothingToDo, Run], [Run, Run], [Run, Run]];
        let failed = [[NothingToDo, Run], [NothingToDo, Run], [Run, Run]];
        let refused = [
            [NothingToDo, Refuse(REFUSAL_WITH_EDITS)],
            [Refuse(REFUSAL), Refuse(REFUSAL_WITH_EDITS)],
            [Run, Run],
        ];
        // After a lost transaction; Rollback keeps the action of its state.
        let lost = [
            [NothingToDo, Refuse(LOST_WITH_EDITS)],
            [Refuse(LOST), Refuse(LOST_WITH_EDITS)],
        ];
        for provider in [Postgres, MySql, MariaDb, Sqlite, SqlServer, Oracle, Db2] {
            let after_failure = if provider == Postgres {
                refused
            } else {
                failed
            };
            for (state, expected) in [
                ("Idle", idle),
                ("Session closed", idle),
                ("In transaction", open),
                (OTHER_FAILED, failed),
                (FAILED_TRANSACTION_STATE, after_failure),
            ] {
                let after_loss = if provider == Postgres {
                    [lost[0], lost[1], expected[2]]
                } else {
                    expected
                };
                for (lost, expected) in [(false, expected), (true, after_loss)] {
                    let actual = [Save, Commit, Rollback].map(|boundary| {
                        [false, true]
                            .map(|edits| table_action(provider, state, lost, boundary, edits))
                    });
                    assert_eq!(actual, expected, "{provider:?}, {state}, lost: {lost}");
                }
            }
        }
        for message in [REFUSAL, REFUSAL_WITH_EDITS] {
            assert!(message.contains("not saved"));
            assert!(message.contains("Rollback is required"));
        }
        assert!(REFUSAL_WITH_EDITS.contains("discards the staged edits"));
        for message in [LOST, LOST_WITH_EDITS] {
            assert!(message.contains("saved earlier in it may be lost"));
        }
        assert!(LOST.contains("reload"));
        assert!(LOST_WITH_EDITS.contains("staged edits are kept"));
        assert!(LOST_WITH_EDITS.contains("unless an unconfirmed Commit already saved them"));
        assert!(LOST_WITH_EDITS.contains("repeat Save or Commit"));
    }

    #[test]
    fn a_closed_session_loses_only_an_open_transaction() {
        for (state, lost) in [
            ("Idle", false),
            ("Session closed", false),
            ("In transaction", true),
            (FAILED_TRANSACTION_STATE, true),
            ("Transaction failed; Rollback required", true),
        ] {
            let mut tab = TabState::blank(1);
            tab.transaction_state = state.into();
            tab.set_table_transaction_state(Postgres, "Session closed");
            assert_eq!(tab.lost_transaction, lost, "{state}");
            // Neither a repeated close nor a new session of a page or setting tells the user.
            for next in ["Session closed", "Idle"] {
                tab.set_table_transaction_state(Postgres, next);
                assert_eq!(tab.lost_transaction, lost, "{state}, then {next}");
            }
        }
    }

    #[test]
    fn only_a_rollback_outcome_settles_a_lost_transaction() {
        let lost_edits = "refused. Edits saved earlier in this transaction may be lost";
        for (boundary, state, error, shown) in [
            (Boundary::Rollback, "Idle", None, None),
            (
                Boundary::Rollback,
                "Session closed",
                Some("refused"),
                Some("refused"),
            ),
            (Boundary::Save, "In transaction", None, None),
            (
                Boundary::Commit,
                "Session closed",
                Some("refused"),
                Some(lost_edits),
            ),
        ] {
            let mut tab = TabState::blank(1);
            tab.transaction_state = "In transaction".into();
            tab.lost_transaction = true;
            let outcome = Outcome {
                state: state.into(),
                error: error.map(Into::into),
            };
            let actual = tab.record_table_outcome(Postgres, boundary, outcome);
            assert_eq!(actual.as_deref(), shown, "{boundary:?}, {state}");
            let settled = boundary == Boundary::Rollback;
            assert_eq!(tab.lost_transaction, !settled, "{boundary:?}, {state}");
        }
    }

    #[test]
    fn a_finished_table_read_shows_the_first_error_or_its_completion() {
        let cancelled = "Table query cancelled; transaction rolled back and session closed";
        let failed = |error: Option<&str>, cleanup_error: Option<&str>| ScriptOutcome {
            error: error.map(Into::into),
            cleanup_error: cleanup_error.map(Into::into),
            cancelled: false,
        };
        let stopped = ScriptOutcome {
            cancelled: true,
            ..failed(Some("run"), Some("cleanup"))
        };
        for (outcome, stream_error, completes, shown, state) in [
            (
                stopped,
                Some("stream"),
                true,
                Some(cancelled),
                "Session closed",
            ),
            (
                failed(Some("run"), Some("cleanup")),
                Some("stream"),
                true,
                Some("run"),
                "Idle",
            ),
            (
                failed(None, Some("cleanup")),
                Some("stream"),
                true,
                Some("cleanup"),
                "Idle",
            ),
            (
                failed(None, None),
                Some("stream"),
                true,
                Some("stream"),
                "Idle",
            ),
            (
                failed(None, None),
                None,
                false,
                Some("Table query ended without completion"),
                "Idle",
            ),
            (failed(None, None), None, true, None, "Idle"),
        ] {
            let mut tab = TabState::blank(1);
            let completed = completes.then_some(StreamEvent::Completed {
                total_rows: 1,
                elapsed_ms: 1,
            });
            tab.finish_table_read(Postgres, outcome, completed, stream_error.map(Into::into));
            assert_eq!(tab.current_result.last_error.as_deref(), shown);
            assert_eq!(tab.transaction_state, state, "{shown:?}");
            assert_eq!(tab.current_result.fetch.last.is_some(), shown.is_none());
        }
    }

    #[test]
    fn rollback_without_edits_settles_a_lost_transaction() {
        let mut tab = TabState::blank(1);
        tab.set_transaction_state("In transaction");
        tab.set_transaction_state("Session closed");
        let rollback = tab.plan_table_transaction(Postgres, Boundary::Rollback);
        assert_eq!(rollback, TableAction::NothingToDo);
        let grid = &mut tab.current_result.grid;
        grid.stage(|changes| changes.set_cell(0, 0, None, Some("B".into())));
        let save = tab.plan_table_transaction(Postgres, Boundary::Save);
        assert_eq!(save, TableAction::Run);
    }

    #[test]
    fn only_postgres_errors_mention_edits_of_the_lost_transaction() {
        for (provider, state, expected) in [
            (
                Postgres,
                "In transaction",
                "refused. Edits saved earlier in this transaction may be lost",
            ),
            (Postgres, "Idle", "refused."),
            (SqlServer, "In transaction", "refused."),
        ] {
            let mut tab = TabState::blank(1);
            tab.transaction_state = state.into();
            let outcome = Outcome::failed("Session closed", "refused.".into());
            let error = tab.record_table_outcome(provider, Boundary::Commit, outcome);
            assert_eq!(error.as_deref(), Some(expected), "{provider:?}, {state}");
        }
    }

    #[test]
    fn postgres_table_footer_follows_the_transaction_state() {
        let mut tab = TabState::blank(1);
        // Auto-Commit reads change no state and keep the fetch summary visible.
        tab.set_table_transaction_state(Postgres, "Idle");
        assert_eq!(tab.script_status, None);
        for state in [
            "In transaction",
            FAILED_TRANSACTION_STATE,
            "Idle",
            "Session closed",
        ] {
            tab.set_table_transaction_state(Postgres, state);
            assert_eq!(tab.transaction_state, state);
            assert_eq!(tab.script_status, Some(format!("Table session · {state}")));
        }
        // A refused Save or Commit replaces the progress text even in an unchanged state.
        tab.script_status = Some(APPLYING.into());
        tab.set_table_transaction_state(Postgres, "Session closed");
        assert_eq!(
            tab.script_status.as_deref(),
            Some("Table session · Session closed")
        );
        tab.script_status = Some("other".into());
        tab.set_table_transaction_state(Postgres, "Session closed");
        assert_eq!(tab.script_status.as_deref(), Some("other"));
        // A read after a cancelled or lost session shows its fetch summary again.
        for status in [
            "Table session · Session closed",
            APPLYING,
            DISCONNECTED_STATUS,
        ] {
            tab.transaction_state = "Session closed".into();
            tab.script_status = Some(status.into());
            tab.set_table_transaction_state(Postgres, "Idle");
            assert_eq!(tab.transaction_state, "Idle");
            assert_eq!(tab.script_status, None);
        }
        tab.transaction_state = "Session closed".into();
        tab.script_status = Some("other".into());
        tab.set_table_transaction_state(Postgres, "Idle");
        assert_eq!(tab.script_status.as_deref(), Some("other"));
    }

    #[test]
    fn other_providers_keep_their_table_footer_when_the_state_changes() {
        let mut tab = TabState::blank(1);
        for status in [None, Some(APPLYING.to_string())] {
            tab.script_status = status.clone();
            for state in ["In transaction", "Session closed", "Idle"] {
                tab.set_table_transaction_state(SqlServer, state);
                assert_eq!(tab.transaction_state, state);
                assert_eq!(tab.script_status, status);
            }
        }
    }
}
