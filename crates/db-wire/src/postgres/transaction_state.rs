//! Transaction state of a script session, derived from each statement and the server's answer:
//! tokio-postgres exposes neither the ReadyForQuery status nor the command tag, so a COMMIT that
//! the server answered with ROLLBACK would otherwise look successful.
use super::read_only::without_leading_comments;
use tokio_postgres::error::SqlState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TransactionState {
    Idle,
    Active,
    /// The server rejects everything until the transaction or a savepoint is rolled back.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StatementKind {
    Begin,
    /// Also PREPARE TRANSACTION: both roll a failed transaction back without an error.
    Commit {
        chain: bool,
    },
    Rollback {
        chain: bool,
    },
    RollbackTo,
    Ordinary,
}

impl StatementKind {
    /// Classifies the single statement in `sql` by its leading keywords.
    pub(super) fn of(sql: &str) -> Self {
        let mut rest = without_leading_comments(sql);
        while let Some(tail) = rest.strip_prefix(';') {
            rest = without_leading_comments(tail);
        }
        let first = next_word(&mut rest);
        let is = |word: &str, keyword: &str| word.eq_ignore_ascii_case(keyword);
        if is(first, "BEGIN") {
            return Self::Begin;
        }
        if is(first, "START") {
            return if is(next_word(&mut rest), "TRANSACTION") {
                Self::Begin
            } else {
                Self::Ordinary
            };
        }
        if is(first, "PREPARE") {
            // `PREPARE transaction AS ...` names a prepared statement; the two-phase
            // command takes a string literal instead.
            let two_phase = is(next_word(&mut rest), "TRANSACTION")
                && !without_leading_comments(rest).starts_with('(')
                && !is(next_word(&mut rest), "AS");
            return if two_phase {
                Self::Commit { chain: false }
            } else {
                Self::Ordinary
            };
        }
        let commit = is(first, "COMMIT") || is(first, "END");
        if !commit && !is(first, "ROLLBACK") && !is(first, "ABORT") {
            return Self::Ordinary;
        }
        let mut word = next_word(&mut rest);
        if is(word, "PREPARED") {
            return Self::Ordinary;
        }
        if is(word, "WORK") || is(word, "TRANSACTION") {
            word = next_word(&mut rest);
        }
        if !commit && is(word, "TO") {
            return Self::RollbackTo;
        }
        let chain = is(word, "AND") && is(next_word(&mut rest), "CHAIN");
        if commit {
            Self::Commit { chain }
        } else {
            Self::Rollback { chain }
        }
    }
}

/// Takes the next keyword after whitespace and comments; empty when other text follows.
fn next_word<'a>(rest: &mut &'a str) -> &'a str {
    let text = without_leading_comments(rest);
    let end = text
        .find(|ch: char| ch.is_ascii() && !ch.is_ascii_alphanumeric() && ch != '_' && ch != '$')
        .unwrap_or(text.len());
    let (word, tail) = text.split_at(end);
    *rest = tail;
    word
}

impl TransactionState {
    pub(super) fn after_success(self, kind: StatementKind) -> Self {
        match kind {
            StatementKind::Begin | StatementKind::RollbackTo => Self::Active,
            StatementKind::Commit { chain } | StatementKind::Rollback { chain } => {
                if chain && self != Self::Idle {
                    Self::Active
                } else {
                    Self::Idle
                }
            }
            StatementKind::Ordinary => self,
        }
    }

    /// `code` is None when the client, not the server, raised the error.
    pub(super) fn after_error(self, code: Option<&SqlState>) -> Self {
        match (self, code) {
            (_, Some(code)) if *code == SqlState::IN_FAILED_SQL_TRANSACTION => Self::Failed,
            (Self::Idle, _) => Self::Idle,
            (_, Some(_)) => Self::Failed,
            (_, None) => self,
        }
    }

    /// The state after asking the server whether it still accepts statements, which is only
    /// needed after a commit failed or a client-side error hid the end of the server's answer.
    pub(super) fn after_probe(self, accepted: bool) -> Self {
        match (self, accepted) {
            (_, false) => Self::Failed,
            // The failed commit ran, for example into a deferred constraint, and so ended the
            // transaction. One that did not parse leaves it open and failed.
            (Self::Failed, true) => Self::Idle,
            (_, true) => self,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{StatementKind::*, TransactionState::*, *};

    #[test]
    fn classifies_transaction_controls_the_way_the_server_reads_them() {
        for (sql, expected) in [
            ("BEGIN", Begin),
            ("begin isolation level serializable;", Begin),
            ("START/**/TRANSACTION READ ONLY", Begin),
            ("COMMIT", Commit { chain: false }),
            ("commit;", Commit { chain: false }),
            ("COMMIT WORK", Commit { chain: false }),
            ("End Transaction", Commit { chain: false }),
            (" ;; /* c */ ; COMMIT", Commit { chain: false }),
            ("-- note\rCOMMIT", Commit { chain: false }),
            ("-- note\r\nCOMMIT", Commit { chain: false }),
            ("/* a /* b */ ROLLBACK */ COMMIT", Commit { chain: false }),
            ("COMMIT -- AND CHAIN", Commit { chain: false }),
            ("COMMIT AND NO CHAIN", Commit { chain: false }),
            ("COMMIT/**/AND/**/CHAIN", Commit { chain: true }),
            ("COMMIT WORK AND -- c\nCHAIN;", Commit { chain: true }),
            ("PREPARE TRANSACTION 'id'", Commit { chain: false }),
            ("PREPARE /* c */ TRANSACTION'id'", Commit { chain: false }),
            ("PREPARE TRANSACTION U&'id'", Commit { chain: false }),
            ("ROLLBACK", Rollback { chain: false }),
            ("ABORT WORK", Rollback { chain: false }),
            (
                "ROLLBACK TRANSACTION AND NO CHAIN",
                Rollback { chain: false },
            ),
            ("abort and chain", Rollback { chain: true }),
            ("ROLLBACK TO kept", RollbackTo),
            ("ROLLBACK/**/TO SAVEPOINT kept", RollbackTo),
            ("ROLLBACK WORK TO kept", RollbackTo),
            ("ROLLBACK TRANSACTION TO SAVEPOINT kept", RollbackTo),
        ] {
            assert_eq!(StatementKind::of(sql), expected, "{sql}");
        }
        for sql in [
            "",
            ";",
            "-- COMMIT",
            "/* COMMIT",
            "SELECT 'COMMIT'",
            "\"COMMIT\"",
            "COMMITTED",
            "COMMIT_LOG",
            "COMMITé",
            "START",
            "COMMIT PREPARED 'id'",
            "ROLLBACK /* c */ PREPARED 'id'",
            "PREPARE plan AS SELECT 1",
            "PREPARE transaction AS SELECT 1",
            "PREPARE transaction (int) AS SELECT $1",
            "SAVEPOINT kept",
            "RELEASE kept",
            "SET TRANSACTION READ ONLY",
        ] {
            assert_eq!(StatementKind::of(sql), Ordinary, "{sql}");
        }
    }

    #[test]
    fn success_moves_the_state_by_statement_kind() {
        for (state, kind, expected) in [
            (Idle, Begin, Active),
            (Active, Begin, Active),
            (Idle, Ordinary, Idle),
            (Active, Ordinary, Active),
            (Failed, Ordinary, Failed),
            (Failed, RollbackTo, Active),
            (Idle, Commit { chain: false }, Idle),
            (Active, Commit { chain: false }, Idle),
            (Failed, Commit { chain: false }, Idle),
            (Active, Commit { chain: true }, Active),
            (Failed, Commit { chain: true }, Active),
            (Failed, Rollback { chain: false }, Idle),
            (Active, Rollback { chain: true }, Active),
            (Failed, Rollback { chain: true }, Active),
            (Idle, Rollback { chain: true }, Idle),
        ] {
            assert_eq!(state.after_success(kind), expected, "{state:?} {kind:?}");
        }
    }

    #[test]
    fn errors_change_only_an_open_transaction() {
        let server = Some(&SqlState::UNDEFINED_COLUMN);
        let aborted = Some(&SqlState::IN_FAILED_SQL_TRANSACTION);
        for (state, code, expected) in [
            (Idle, server, Idle),
            (Active, server, Failed),
            (Failed, server, Failed),
            (Idle, aborted, Failed),
            (Idle, None, Idle),
            (Active, None, Active),
            (Failed, None, Failed),
        ] {
            assert_eq!(state.after_error(code), expected, "{state:?} {code:?}");
        }
    }

    #[test]
    fn probe_settles_an_open_transaction_and_a_failed_commit() {
        for (state, accepted, expected) in [
            (Active, true, Active),
            (Active, false, Failed),
            (Failed, true, Idle),
            (Failed, false, Failed),
        ] {
            assert_eq!(state.after_probe(accepted), expected, "{state:?}");
        }
    }
}
