# PostgreSQL E'' Strings in Run Script Implementation Plan
> **For agentic workers:** REQUIRED SUB-SKILL: subagent-driven-strict or executing-plans-strict. Tasks are `### Task N: <name>`; steps use `- [ ]`.

**Goal:** Wherever FastDB splits PostgreSQL SQL into statements (Run script, Execute in a script tab, a selected block, Explain, the parameter preview), accept escape strings (`E'…'`, `e'…'`), whose backslash escapes are fixed syntax rather than mode-dependent, while keeping every other backslash quoting rejected.
**Architecture:** The scanner already handles `E''` (`scan_tokens`, `escaped_e_strings`, `crates/sql-intel/src/script.rs:68-90`), but only `filter_clauses` turns it on. Turn it on for the two PostgreSQL-only script paths, `split_session_script` and `split_script_with_transactions`.
**Tech Stack:** Rust; crate `sql-intel`.
**Branch:** `feature/pg-e-strings-in-scripts` (from `origin/main`).
**Plan review:** user-decided: round-2 finding (test literal lost its backslash) → fixed as the reviewer suggested, fix accepted by the user; rejected: none

## Confirmed Requirements
- (user-accepted review finding) Round 2: `plan_statement` test literal fixed to `r"SELECT E'a\'b'"` as the reviewer suggested; the user accepted it without a third round (2026-12-18).
- (delegated) Scope: every PostgreSQL path that splits SQL through `split_session_script` gets the same rule, not only the Run script button. The rule is about PostgreSQL syntax, and a statement that runs must also be explainable. These paths are Run script (`query.rs:195`), Execute in a script tab and selected-block runs (`query.rs:126-128`, `vendor_script::split_selection`), Explain (`query_plan.rs:21` `plan_statement`), and the parameter modal (`params_modal.rs:297-306`).
- The user approved this change on 2026-12-18 ("làm cả 2 luôn"), based on investigation P3-01 (`/private/tmp/claude-502/s/551919128168/scratchpad/p3-01-p3-02-investigation.md`). A PostgreSQL script containing `SELECT E'it\'s'` is rejected today, even though the documented policy (`docs/guide/sql-editor.md:32`) rejects only mode-dependent backslash quoting.

## Decision Log
- Accept `E''` in PostgreSQL scripts → not posted: no ticket; the backlog item lives in `docs/plans/2026-11-03-codebase-architecture-improvements.md` (P3-01). The PR description records the decision.

## Scope Map
Invariant: Run script never sends a statement boundary that differs from the server's. Backslash escapes are accepted only where their meaning does not depend on session mode, which is PostgreSQL `E''` strings.

| Path | In / out |
| --- | --- |
| `split_session_script` (`script.rs:422`), reached by `vendor_script::split(_, Postgres)` (`vendor_script.rs:24-25`), which `app/src/workspace/sql_script.rs:3-8` uses for PostgreSQL Run script | in (Task 1) |
| `split_script_with_transactions` (`script.rs:352`) | in (Task 1): its doc names PostgreSQL run-scoped sessions |
| `vendor_script::split_selection(_, Postgres)` → `split_session_script` (`vendor_script.rs:24-25`), used for selected-block runs (`query.rs:126-127`) | in (Task 1 test) |
| `plan_statement` (`app/src/workspace/query_plan.rs:13-21`), Explain for PostgreSQL via `split_for_provider` | in (Task 1 app test) |
| `params_modal.rs:297-306` parameter preview/run via `split_for_provider` | in (same function as Run script; covered by the `vendor_script::split` test) |
| Legacy `split_script` (`script.rs:346`), used by `query.rs:213` for drivers without script sessions (any provider) | out (unchanged: provider unknown, so it keeps rejecting; test pins it) |
| `session_transaction_transition` (`script.rs:480`), used for all providers by `pinned_script.rs:294` and `transaction_mode.rs:24` | out (unchanged: a statement it cannot scan returns None, i.e. "not a transaction control", which is correct for any statement containing an `E''` string) |
| `format_sql` (`script.rs:576`) | out (follow-up: the formatter is provider-agnostic and still rejects `E''` with backslashes; outside the Run script request) |
| MySQL, SQL Server, Oracle, Db2 and SQLite scanners (`vendor_script.rs`) | out (unchanged: `E''` is PostgreSQL syntax; test pins MySQL) |

## Impact Map
| Changed symbol | Caller | Before / after | Status |
| --- | --- | --- | --- |
| `split_script_policy` (private) | `split_script` | rejects `\` in literals / same | unchanged (Task 1 test) |
| `split_script_policy` | `split_session_script`, `split_script_with_transactions` | rejects `E'a\'b'` / accepts it | intended (Task 1 test) |
| `split_session_script` | `vendor_script::split`/`split_selection(Postgres)` → Run script (`query.rs:195`), Execute and selected-block runs (`query.rs:126-128`), Explain (`query_plan.rs:21`), parameter modal (`params_modal.rs:297-306`); `transaction_mode.rs:97` and `params_modal.rs:798` (tests only) | rejects `E'a\'b'` / accepts it | intended (Task 1 tests: `vendor_script::split`, `split_selection`, `plan_statement`) |
| `params.rs` `scan_parameters` (review round 1) | `extract_parameters*`, `substitute_parameters*` → Execute params modal, Explain, redactions; every provider | a parameter-like text inside `E'…\'…'` was found and `:p` after such a literal was missed / both read correctly; plain `'…'` unchanged | intended (`params.rs` tests) |

## Existing Data & States
none: no persisted data; scripts are parsed on each run.

## Global Constraints
- Rules: `/Users/dev/Desktop/fastdb/CLAUDE.md`, `/Users/dev/.claude/CLAUDE.md`.
- `'…'` strings without the `E` prefix must still reject backslashes on every path.
- Final checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
- Commits: only when asked; each task ends with `Ready to commit`.

## Technical Defaults
- E-string scanning is keyed to the existing `transactions` flag of `split_script_policy`. That flag is true only on the two PostgreSQL paths, so a new parameter is not needed. The parameter is renamed `postgres` to make this explicit.

## Risks & Rollback
- A non-PostgreSQL provider reaching `split_session_script` would now accept `E''`. In production only `vendor_script::split(Postgres)` calls it (grep `split_session_script` in `crates/`: `vendor_script.rs:25`, plus tests). Revert the commit to roll back.

Execution starts by committing this plan file on its own (`docs: add postgresql e strings in scripts plan`), per the project rule.

### Task 1: Accept E'' strings in PostgreSQL script splitting
**Type:** feature · **Test level:** unit
**Files:** `crates/sql-intel/src/script.rs:352-358`, `:422-426`, `:538-539` and its `mod tests` (line 637); `crates/app/src/workspace/query_plan.rs` `mod tests` (line 350); `docs/guide/sql-editor.md:32`; `docs/plans/2026-11-03-codebase-architecture-improvements.md:223`
**Interfaces:** No signature changes. `split_script_policy(sql: &str, postgres: bool)` (parameter renamed).

- [x] Add to `mod tests` in `script.rs` (line 637; not `transaction_tests`):

```rust
    #[test]
    fn postgres_scripts_accept_backslash_escapes_in_e_strings() {
        let sql = r"SELECT E'it\'s; fine'; SELECT e'a\\'; SELECT 2;";
        let expected = vec![
            r"SELECT E'it\'s; fine';".to_string(),
            r"SELECT e'a\\';".to_string(),
            "SELECT 2;".to_string(),
        ];
        assert_eq!(split_session_script(sql).unwrap(), expected);
        assert_eq!(split_script_with_transactions(sql).unwrap(), expected);
        assert_eq!(
            crate::vendor_script::split(sql, crate::vendor_script::ScriptDialect::Postgres)
                .unwrap(),
            expected
        );
        assert_eq!(
            crate::vendor_script::split_selection(
                sql,
                crate::vendor_script::ScriptDialect::Postgres
            )
            .unwrap(),
            expected
        );
        // Transaction boundaries around an E string are still validated together
        assert_eq!(
            split_session_script(r"BEGIN; INSERT INTO t VALUES (E'\n'); COMMIT;")
                .unwrap()
                .len(),
            3
        );
    }

    #[test]
    fn backslashes_outside_postgres_e_strings_stay_rejected() {
        // Plain strings: the meaning depends on standard_conforming_strings
        assert!(split_session_script(r"SELECT 'a\'; SELECT 2;").is_err());
        // An identifier ending in E is not an escape-string prefix
        assert!(split_session_script(r"SELECT xE'a\'b';").is_err());
        assert!(split_session_script(r"SELECT E'unterminated\").is_err());
        // Provider-agnostic and MySQL paths keep the conservative policy
        assert!(split_script(r"SELECT E'it\'s';").is_err());
        assert!(
            crate::vendor_script::split(
                r"SELECT E'it\'s';",
                crate::vendor_script::ScriptDialect::MySql
            )
            .is_err()
        );
    }
```

- [x] Add to `mod tests` in `crates/app/src/workspace/query_plan.rs` (line 350), and add `plan_statement` to its `use super::{…}` list:

```rust
    #[test]
    fn postgres_explain_accepts_an_e_string_statement() {
        assert_eq!(
            plan_statement(DbDriverKind::Postgres, r"SELECT E'a\'b'", false).unwrap(),
            r"SELECT E'a\'b'"
        );
    }
```

  If the returned statement differs only by a trailing `;` or by whitespace from what `split_for_provider` yields for `SELECT 1` in the existing tests, match that form. Do not loosen the comparison to `is_ok()`.
- [x] Run `cargo test -p sql-intel e_strings`. Expected: `postgres_scripts_accept_backslash_escapes_in_e_strings` FAILS with `Script splitting/formatting does not support backslashes in string literals…`; `backslashes_outside_postgres_e_strings_stay_rejected` passes.
- [x] In `split_script_policy` (line 538), rename the parameter and scan E strings on the PostgreSQL paths:

```rust
/// `postgres` marks the PostgreSQL session paths: they allow transaction control and
/// read `E''` strings, whose backslash escapes do not depend on session settings
fn split_script_policy(sql: &str, postgres: bool) -> Result<Vec<String>, String> {
    let tokens = tokens_policy(sql, postgres)?;
```

  and replace the one later use of `transactions` in that function (`(!transactions && matches!(…))`) with `postgres`.
- [x] In `split_script_with_transactions` (line 356) and `split_session_script` (line 425), replace `let scanned = tokens(statement)?;` with `let scanned = tokens_policy(statement, true)?;`.
- [x] Run `cargo test -p fastdb-app postgres_explain_accepts`; expect PASS after the change (it fails before: run it once before the change and record the failure as RED).
- [x] Run `cargo test -p sql-intel`; expect PASS, with every existing test unchanged (including `all_boundaries_are_rejected_before_any_script_execution`, which still rejects `'a\b'`).
- [x] In `docs/guide/sql-editor.md:32`, replace the last sentence of the **Vendor batch syntax** bullet with: "GO repetition counts, MySQL executable comments and mode-dependent backslash quoting are rejected; PostgreSQL `E'…'` strings may use backslash escapes."
- [x] In the architecture plan, tick P3-01 and append: "Investigated 2026-12-18: 25 edge cases across six dialects split correctly; no failing case within the documented policy, so the lexer stays. PostgreSQL `E''` strings are now accepted ([plan](2026-12-18-pg-e-strings-in-scripts.md))."
- [x] Run `cargo fmt --all`.
- [x] Ready to commit (code): `crates/sql-intel/src/script.rs`, `crates/app/src/workspace/query_plan.rs` — "feat(sql-intel): accept postgresql e strings with backslash escapes in scripts"; then (docs) `docs/guide/sql-editor.md`, the architecture plan and this plan — "docs: document postgresql e strings in scripts"

### Task 2: Verification
**Type:** docs · **Test level:** full suite
**Files:** none beyond Task 1

`RED: n/a — no executable behavior, checked by the full suite.`

- [x] `cargo fmt --all --check`; expect no diff.
- [x] `cargo clippy --workspace --all-targets -- -D warnings`; expect no warnings.
- [x] `cargo test --workspace`; expect PASS (live-provider tests skip without `FASTDB_TEST_*`; report them as skipped).
- [x] End to end: PostgreSQL Run script with `E''` against a live server was not run, because no `FASTDB_TEST_*` database or GUI is available. The splitter is exercised through `vendor_script::split(Postgres)`, the function the app calls (`sql_script.rs:7`). Report the live run as not verified.
