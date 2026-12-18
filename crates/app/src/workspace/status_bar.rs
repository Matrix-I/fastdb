//! Bottom status bar: active connection, transaction mode and the active tab's last
//! result, in the place DBeaver shows its status line
use super::*;
use gpui::prelude::FluentBuilder;

pub(super) const STATUS_BAR_HEIGHT: f32 = 22.0;
const MILLIS_PER_SECOND: u64 = 1_000;

/// Rows a finished run produced
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowCount {
    /// Rows a query returned; `more` when another chunk can be fetched
    Returned { rows: u64, more: bool },
    /// Rows a statement without a result set changed
    Affected(u64),
    /// The provider could not report the affected count
    Unknown,
}

/// The active tab's latest result as the status bar reports it
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ResultSummary {
    Idle,
    Running { rows: u64 },
    Done { rows: RowCount, elapsed_ms: u64 },
    Failed(String),
}

/// Whether the active operation (its tab id and kind) is a result fetch of `tab_id`
pub(super) fn owns_result_run(active: Option<(u64, OperationKind)>, tab_id: u64) -> bool {
    active.is_some_and(|(owner, kind)| {
        owner == tab_id && matches!(kind, OperationKind::Query | OperationKind::Script)
    })
}

/// What the status bar reports about `tab`'s current result; `running` is true while
/// `tab` owns the active query or script operation
pub(super) fn tab_result_summary(tab: &TabState, running: bool) -> ResultSummary {
    if running {
        return ResultSummary::Running {
            rows: tab.loaded_rows(),
        };
    }
    let result = &tab.current_result;
    if let Some(error) = &result.last_error {
        return ResultSummary::Failed(error.clone());
    }
    let Some(elapsed_ms) = result.execution_time_ms else {
        return ResultSummary::Idle;
    };
    let rows = match result.affected_rows {
        Some(Some(affected)) => RowCount::Affected(affected),
        Some(None) => RowCount::Unknown,
        None => RowCount::Returned {
            rows: tab.loaded_rows(),
            more: result.fetch.has_more,
        },
    };
    ResultSummary::Done { rows, elapsed_ms }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StatusBarText {
    pub connection: String,
    pub transaction: Option<String>,
    pub result: String,
    pub result_is_error: bool,
}

/// Status bar texts; `manual_transactions` is `None` when no tab is open
pub(super) fn status_bar_text(
    connection: &str,
    manual_transactions: Option<bool>,
    result: &ResultSummary,
) -> StatusBarText {
    StatusBarText {
        connection: if connection.is_empty() {
            "No connection".into()
        } else {
            connection.into()
        },
        transaction: manual_transactions.map(|manual| {
            format!(
                "Transaction: {}",
                super::transaction_menu::transaction_mode_label(manual)
            )
        }),
        result: match result {
            ResultSummary::Idle => String::new(),
            ResultSummary::Running { rows } => format!("Running… {}", row_count(*rows, false)),
            ResultSummary::Done { rows, elapsed_ms } => {
                format!("{} in {}", done_rows(*rows), elapsed_text(*elapsed_ms))
            }
            ResultSummary::Failed(error) => {
                format!("Error: {}", error.lines().next().unwrap_or_default())
            }
        },
        result_is_error: matches!(result, ResultSummary::Failed(_)),
    }
}

fn done_rows(rows: RowCount) -> String {
    match rows {
        RowCount::Returned { rows, more } => row_count(rows, more),
        RowCount::Affected(rows) => format!("{} affected", row_count(rows, false)),
        RowCount::Unknown => "Done".into(),
    }
}

fn row_count(rows: u64, more: bool) -> String {
    let noun = if rows == 1 && !more { "row" } else { "rows" };
    let more = if more { "+" } else { "" };
    format!("{}{more} {noun}", group_thousands(rows))
}

fn elapsed_text(elapsed_ms: u64) -> String {
    if elapsed_ms < MILLIS_PER_SECOND {
        format!("{elapsed_ms} ms")
    } else {
        format!("{:.3} s", elapsed_ms as f64 / MILLIS_PER_SECOND as f64)
    }
}

impl Workspace {
    fn status_bar_state(&self) -> StatusBarText {
        let tab = self.tabs.get(self.active_tab);
        let active = self.operations.active().map(|op| (op.tab_id, op.kind));
        let result = tab.map_or(ResultSummary::Idle, |tab| {
            tab_result_summary(tab, owns_result_run(active, tab.id))
        });
        status_bar_text(
            &self.header_connection_name(),
            tab.map(|tab| tab.manual_transactions),
            &result,
        )
    }

    /// One-line bar under the workspace body
    pub(super) fn render_status_bar(&self) -> gpui::Stateful<gpui::Div> {
        let theme = &self.theme;
        let text = self.status_bar_state();
        let error_color = theme.text_error;
        div()
            .id("workspace-status-bar")
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .w_full()
            .h(px(STATUS_BAR_HEIGHT))
            .overflow_hidden()
            .px_2()
            .bg(theme.bg_surface)
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(11.0))
            .text_color(theme.text_muted)
            .child(div().min_w_0().truncate().child(text.connection))
            .children(text.transaction.map(|label| div().flex_none().child(label)))
            .child(
                div()
                    .ml_auto()
                    .min_w_0()
                    .truncate()
                    .when(text.result_is_error, |result| {
                        result.text_color(error_color)
                    })
                    .child(text.result),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{ResultSummary, RowCount, owns_result_run, status_bar_text, tab_result_summary};
    use crate::workspace::TabState;
    use crate::workspace::operations::OperationKind;
    use db_wire::{ColumnMeta, DataType, QueryResultPager, StreamEvent};
    use std::sync::Arc;
    use ui_core::theme::Theme;

    fn table_tab() -> TabState {
        let cache = Arc::new(sql_intel::SchemaCache::new().unwrap());
        TabState::table(7, "public", "users", Theme::dark(), cache)
    }

    fn pager() -> Arc<QueryResultPager> {
        Arc::new(QueryResultPager::new(vec![ColumnMeta::new("id", DataType::Int4)]).unwrap())
    }

    /// Streams `rows` single-column rows into a new (non-append) run without completing it
    fn stream_rows(tab: &mut TabState, rows: u64) {
        let pager = pager();
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&pager)));
        for _ in 0..rows {
            pager.append_row(vec![Some(&b"1"[..])]).unwrap();
        }
        tab.apply_stream_event(StreamEvent::PageAppended { total_rows: rows });
    }

    fn complete(tab: &mut TabState, rows: u64, elapsed_ms: u64) {
        stream_rows(tab, rows);
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: rows,
            elapsed_ms,
        });
    }

    fn returned(rows: u64) -> RowCount {
        RowCount::Returned { rows, more: false }
    }

    #[test]
    fn fresh_tab_has_no_result_summary() {
        let tab = table_tab();
        assert_eq!(tab_result_summary(&tab, false), ResultSummary::Idle);
        assert_eq!(
            status_bar_text("local", Some(false), &ResultSummary::Idle).result,
            ""
        );
    }

    #[test]
    fn completed_run_reports_rows_and_driver_time() {
        let mut tab = table_tab();
        complete(&mut tab, 2, 15);
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Done {
                rows: returned(2),
                elapsed_ms: 15
            }
        );
        let text = status_bar_text("local", Some(false), &summary);
        assert_eq!(text.result, "2 rows in 15 ms");
        assert!(!text.result_is_error);
    }

    #[test]
    fn running_flag_shows_live_row_count() {
        let mut tab = table_tab();
        stream_rows(&mut tab, 2);
        assert_eq!(
            tab_result_summary(&tab, true),
            ResultSummary::Running { rows: 2 }
        );
        assert_eq!(
            status_bar_text("local", None, &ResultSummary::Running { rows: 2 }).result,
            "Running… 2 rows"
        );
        // Another tab owns the running operation: this tab has no completed result yet
        assert_eq!(tab_result_summary(&tab, false), ResultSummary::Idle);
    }

    #[test]
    fn only_this_tabs_query_or_script_counts_as_running() {
        assert!(owns_result_run(Some((7, OperationKind::Query)), 7));
        assert!(owns_result_run(Some((7, OperationKind::Script)), 7));
        assert!(!owns_result_run(Some((8, OperationKind::Query)), 7));
        assert!(!owns_result_run(Some((7, OperationKind::Save)), 7));
        assert!(!owns_result_run(
            Some((7, OperationKind::Administration)),
            7
        ));
        assert!(!owns_result_run(None, 7));
    }

    #[test]
    fn error_replaces_previous_timing() {
        let mut tab = table_tab();
        complete(&mut tab, 2, 15);
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::Error(
            "relation \"x\" does not exist\nLINE 1: SELECT * FROM x".into(),
        ));
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Failed("relation \"x\" does not exist\nLINE 1: SELECT * FROM x".into())
        );
        let text = status_bar_text("local", Some(false), &summary);
        assert_eq!(text.result, "Error: relation \"x\" does not exist");
        assert!(text.result_is_error);
    }

    #[test]
    fn new_run_clears_previous_error() {
        let mut tab = table_tab();
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::Error("boom".into()));
        complete(&mut tab, 3, 4);
        assert_eq!(
            tab_result_summary(&tab, false),
            ResultSummary::Done {
                rows: returned(3),
                elapsed_ms: 4
            }
        );
    }

    #[test]
    fn dml_reports_affected_rows() {
        let mut tab = table_tab();
        tab.begin_fetch(false, false);
        tab.apply_stream_event(StreamEvent::CommandComplete {
            affected_rows: Some(500),
        });
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 0,
            elapsed_ms: 12,
        });
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Done {
                rows: RowCount::Affected(500),
                elapsed_ms: 12
            }
        );
        assert_eq!(
            status_bar_text("local", None, &summary).result,
            "500 rows affected in 12 ms"
        );
        let one = ResultSummary::Done {
            rows: RowCount::Affected(1),
            elapsed_ms: 3,
        };
        assert_eq!(
            status_bar_text("local", None, &one).result,
            "1 row affected in 3 ms"
        );
        let unknown = ResultSummary::Done {
            rows: RowCount::Unknown,
            elapsed_ms: 3,
        };
        assert_eq!(
            status_bar_text("local", None, &unknown).result,
            "Done in 3 ms"
        );
    }

    #[test]
    fn paged_result_marks_more_rows() {
        let mut tab = table_tab();
        tab.current_result.fetch.size = 2;
        let pager = pager();
        tab.begin_fetch(true, false);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&pager)));
        pager.append_row(vec![Some(&b"1"[..])]).unwrap();
        pager.append_row(vec![Some(&b"2"[..])]).unwrap();
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 2,
            elapsed_ms: 5,
        });
        let summary = tab_result_summary(&tab, false);
        assert_eq!(
            summary,
            ResultSummary::Done {
                rows: RowCount::Returned {
                    rows: 2,
                    more: true
                },
                elapsed_ms: 5
            }
        );
        assert_eq!(
            status_bar_text("local", None, &summary).result,
            "2+ rows in 5 ms"
        );
    }

    #[test]
    fn fetch_next_reports_total_rows_and_last_chunk_time() {
        let mut tab = table_tab();
        tab.current_result.fetch.size = 2;
        let first = pager();
        tab.begin_fetch(true, false);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&first)));
        first.append_row(vec![Some(&b"1"[..])]).unwrap();
        first.append_row(vec![Some(&b"2"[..])]).unwrap();
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 2,
            elapsed_ms: 30,
        });
        let next = pager();
        tab.begin_fetch(true, true);
        tab.apply_stream_event(StreamEvent::SchemaReady(Arc::clone(&next)));
        next.append_row(vec![Some(&b"3"[..])]).unwrap();
        tab.apply_stream_event(StreamEvent::Completed {
            total_rows: 1,
            elapsed_ms: 7,
        });
        assert_eq!(
            tab_result_summary(&tab, false),
            ResultSummary::Done {
                rows: returned(3),
                elapsed_ms: 7
            }
        );
    }

    #[test]
    fn row_counts_and_times_are_readable() {
        let done = |rows, elapsed_ms| {
            status_bar_text(
                "local",
                None,
                &ResultSummary::Done {
                    rows: returned(rows),
                    elapsed_ms,
                },
            )
            .result
        };
        assert_eq!(done(1, 999), "1 row in 999 ms");
        assert_eq!(done(1_234, 1_500), "1,234 rows in 1.500 s");
        assert_eq!(done(0, 0), "0 rows in 0 ms");
    }

    #[test]
    fn no_connection_and_no_tab_show_placeholders() {
        let text = status_bar_text("", None, &ResultSummary::Idle);
        assert_eq!(text.connection, "No connection");
        assert_eq!(text.transaction, None);
        assert_eq!(text.result, "");
        assert!(!text.result_is_error);
    }

    #[test]
    fn transaction_label_follows_tab_mode() {
        let label =
            |manual| status_bar_text("local", Some(manual), &ResultSummary::Idle).transaction;
        assert_eq!(label(false).as_deref(), Some("Transaction: Auto"));
        assert_eq!(label(true).as_deref(), Some("Transaction: Manual"));
        assert_eq!(
            status_bar_text("local", None, &ResultSummary::Idle).connection,
            "local"
        );
    }
}
