//! Where the statements of a run stand in its SQL tab, so a failed one can be marked there.
use super::transaction_mode::IMPLICIT_BEGIN_SQL;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(super) struct RunSource {
    /// Buffer revision the ranges belong to
    pub revision: u64,
    /// What the run was started from: a selection, a statement or the whole script
    range: Range<usize>,
    /// Text of that revision, copied once when the first statement starts
    text: Option<String>,
    /// Where the search for the next statement starts
    next: usize,
    /// A statement was not located, so code that already ran may follow `next`
    lost: bool,
    current: Current,
    /// Bytes searched while statements started
    #[cfg(test)]
    examined: usize,
}

/// The running statement
#[derive(Clone, Debug)]
enum Current {
    None,
    At(Range<usize>),
    /// Its SQL. Looking through the whole script waits until the run fails, because doing it for
    /// every statement would freeze the UI on a long script.
    Unsure(String),
}

impl RunSource {
    pub fn new(revision: u64, range: Range<usize>) -> Self {
        Self {
            revision,
            next: range.start,
            range,
            text: None,
            lost: false,
            current: Current::None,
            #[cfg(test)]
            examined: 0,
        }
    }

    /// Locates the statement that starts now. `sql` is its text as written in the tab; a plan
    /// request runs one statement wrapped in EXPLAIN, so it stands for the whole range.
    /// `text` reads the tab and is called at most once per run.
    pub fn start_statement(&mut self, text: impl FnOnce() -> String, sql: &str, is_plan: bool) {
        self.current = if is_plan {
            Current::At(self.range.clone())
        } else {
            self.text.get_or_insert_with(text);
            self.locate(sql.trim())
        };
        if let Current::At(current) = &self.current {
            self.next = current.end;
        }
    }

    /// Takes time linear in the statement and the text before it. Only the first miss reads to
    /// the end of the run, since nothing is searched after it.
    fn locate(&mut self, sql: &str) -> Current {
        let implicit_begin = sql == IMPLICIT_BEGIN_SQL;
        if sql.is_empty() || (self.lost && implicit_begin) {
            return Current::None;
        }
        if self.lost {
            return Current::Unsure(sql.to_string());
        }
        let rest = self.rest();
        // A BEGIN added for manual mode must match neither one inside a later statement nor the
        // first word of a procedural block
        if implicit_begin
            && !rest
                .trim_start_matches(|c: char| c == ';' || c.is_whitespace())
                .strip_prefix(sql)
                .map(str::trim_start)
                .is_some_and(|after| after.is_empty() || after.starts_with(';'))
        {
            return Current::None;
        }
        let found = rest.find(sql);
        #[cfg(test)]
        let examined = found.map_or(rest.len(), |offset| offset + sql.len());
        let located = found
            .filter(|&offset| ends_outside_comments(&rest[..offset]))
            .map(|offset| self.next + offset..self.next + offset + sql.len());
        #[cfg(test)]
        {
            self.examined += examined;
        }
        match located {
            Some(range) => Current::At(range),
            None => {
                self.lost = true;
                Current::Unsure(sql.to_string())
            }
        }
    }

    /// The part of the run that is not known to have been executed
    fn rest(&self) -> &str {
        self.text
            .as_deref()
            .and_then(|text| text.get(self.next..self.range.end))
            .unwrap_or_default()
    }

    /// The running statement succeeded, so a later error is not about it
    pub fn complete_statement(&mut self) {
        self.current = Current::None;
    }

    /// The running statement's place, or `None` when it is not certain. This may read the whole
    /// script, so ask only when a run fails.
    pub fn current(&self) -> Option<Range<usize>> {
        match &self.current {
            Current::None => None,
            Current::At(range) => Some(range.clone()),
            // Which of several copies ran is unknown
            Current::Unsure(sql) => {
                let rest = self.rest();
                let offset = rest.find(sql)?;
                (rest.rfind(sql) == Some(offset))
                    .then(|| self.next + offset..self.next + offset + sql.len())
            }
        }
    }
}

/// Whether the text after `gap` is surely code. `gap` follows a located statement, so it holds
/// only separators, client directives and comments the script splitter dropped, such as one
/// before GO. A copy of the next statement may stand in such a comment.
fn ends_outside_comments(gap: &str) -> bool {
    if !["--", "/*", "#"].iter().any(|mark| gap.contains(mark)) {
        return true;
    }
    // A line comment ends with its line; a block comment may still be open
    !gap.contains("/*")
        && gap
            .rsplit('\n')
            .next()
            .is_some_and(|line| line.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::RunSource;
    use std::cell::Cell;

    fn found(source: &mut RunSource, text: &str, sql: &str) -> Option<String> {
        source.start_statement(|| text.to_string(), sql, false);
        source.current().map(|range| text[range].to_string())
    }

    #[test]
    fn repeated_statements_are_found_in_order() {
        let text = "SELECT 1;\nSELECT 1;\nSELECT x";
        let mut source = RunSource::new(0, 0..text.len());
        source.start_statement(|| text.to_string(), "SELECT 1", false);
        assert_eq!(source.current(), Some(0..8));
        source.start_statement(|| text.to_string(), "SELECT 1", false);
        assert_eq!(source.current(), Some(10..18));
        assert_eq!(
            found(&mut source, text, "SELECT x").as_deref(),
            Some("SELECT x")
        );
    }

    #[test]
    fn a_run_only_looks_inside_the_text_it_was_started_from() {
        let text = "SELECT x;\nSELECT x;";
        let mut source = RunSource::new(0, 10..19);
        source.start_statement(|| text.to_string(), "SELECT x", false);
        assert_eq!(source.current(), Some(10..18));
    }

    #[test]
    fn a_statement_that_is_not_in_the_text_marks_nothing_and_loses_no_place() {
        let text =
            "INSERT INTO t VALUES (1);\nCREATE TRIGGER a AFTER INSERT ON t BEGIN SELECT 1; END";
        let mut source = RunSource::new(0, 0..text.len());
        // Manual mode opens the transaction with a BEGIN that the user did not write
        assert_eq!(found(&mut source, text, "BEGIN"), None);
        assert_eq!(
            found(&mut source, text, "INSERT INTO t VALUES (1)").as_deref(),
            Some("INSERT INTO t VALUES (1)")
        );
        assert_eq!(found(&mut source, text, "SELECT missing"), None);
        assert_eq!(found(&mut source, text, ""), None);
    }

    #[test]
    fn a_begin_the_user_wrote_is_found() {
        let text = " BEGIN;\nSELECT x";
        let mut source = RunSource::new(0, 0..text.len());
        assert_eq!(found(&mut source, text, "BEGIN").as_deref(), Some("BEGIN"));
        assert_eq!(
            found(&mut source, text, "SELECT x").as_deref(),
            Some("SELECT x")
        );
    }

    #[test]
    fn a_plan_marks_the_statement_it_explains() {
        let text = "SELECT 1;\nSELECT x;";
        let mut source = RunSource::new(0, 10..19);
        source.start_statement(|| text.to_string(), "EXPLAIN QUERY PLAN SELECT x;", true);
        assert_eq!(source.current(), Some(10..19));
    }

    #[test]
    fn an_implicit_begin_does_not_match_a_block_that_starts_with_the_same_word() {
        let text = "BEGIN broken; END;";
        let mut source = RunSource::new(0, 0..text.len());
        assert_eq!(found(&mut source, text, "BEGIN"), None);
        assert_eq!(found(&mut source, text, text).as_deref(), Some(text));
    }

    #[test]
    fn a_copy_of_the_statement_in_a_skipped_comment_is_never_marked() {
        let text = "SELECT 1\nGO\n-- SELECT x\nGO\nSELECT x";
        let mut source = RunSource::new(0, 0..text.len());
        assert_eq!(
            found(&mut source, text, "SELECT 1").as_deref(),
            Some("SELECT 1")
        );
        assert_eq!(found(&mut source, text, "SELECT x"), None);
    }

    #[test]
    fn a_long_script_is_read_once_and_searched_in_linear_time() {
        // Every statement follows a comment and none of them repeats
        let statements: Vec<_> = (0..500)
            .map(|n| format!("INSERT INTO t VALUES ({n})"))
            .collect();
        let text = format!("-- note\nGO\n{}", statements.join("\nGO\n-- note\nGO\n"));
        let copies = Cell::new(0);
        // A statement that is not in the text must not make the later ones slower either
        for missing in [None, Some("SELECT 'redacted'")] {
            copies.set(0);
            let mut source = RunSource::new(0, 0..text.len());
            for sql in missing
                .into_iter()
                .chain(statements.iter().map(String::as_str))
            {
                let read = || {
                    copies.set(copies.get() + 1);
                    text.clone()
                };
                source.start_statement(read, sql, false);
            }
            assert_eq!(copies.get(), 1);
            assert!(
                source.examined <= 2 * text.len(),
                "examined {} bytes of a {} byte script",
                source.examined,
                text.len()
            );
            let last = source.current().map(|range| &text[range]);
            assert_eq!(last, statements.last().map(String::as_str));
        }
    }

    #[test]
    fn a_statement_far_from_the_previous_one_is_still_found() {
        let text = format!("SELECT 1;{}SELECT x;\nSELECT x", "\n".repeat(100_000));
        let mut source = RunSource::new(0, 0..text.len());
        source.start_statement(|| text.clone(), "SELECT 1", false);
        source.start_statement(|| text.clone(), "SELECT x", false);
        assert_eq!(source.current(), Some(100_009..100_017));
    }

    #[test]
    fn after_a_statement_that_was_not_found_only_unique_text_is_marked() {
        // The first statement is logged in a form the text does not have
        let text = "INSERT INTO log SELECT 1;\nSELECT 1;\nSELECT x;\nSELECT y";
        let mut source = RunSource::new(0, 0..text.len());
        assert_eq!(found(&mut source, text, "INSERT (redacted)"), None);
        // The first copy stands inside the statement that was not found
        assert_eq!(found(&mut source, text, "SELECT 1"), None);
        source.start_statement(|| text.to_string(), "SELECT x", false);
        assert_eq!(source.current(), Some(36..44));
        source.complete_statement();
        assert_eq!(source.current(), None);
        assert_eq!(
            found(&mut source, text, "SELECT y").as_deref(),
            Some("SELECT y")
        );
    }

    #[test]
    fn a_commented_copy_before_a_repeated_statement_never_marks_the_wrong_one() {
        let text = "-- SELECT x\nSELECT x;\nSELECT x";
        // The splitter kept the comment with its statement
        let mut source = RunSource::new(0, 0..text.len());
        source.start_statement(|| text.to_string(), "-- SELECT x\nSELECT x;", false);
        assert_eq!(source.current(), Some(0..21));
        source.start_statement(|| text.to_string(), "SELECT x", false);
        assert_eq!(source.current(), Some(22..30));
        // The splitter dropped the comment
        let mut source = RunSource::new(0, 0..text.len());
        assert_eq!(found(&mut source, text, "SELECT x"), None);
        assert_eq!(found(&mut source, text, "SELECT x"), None);
    }

    #[test]
    fn a_repeated_statement_after_a_dropped_comment_is_found_on_its_own_line() {
        let text = "-- note\nGO\nSELECT x\nGO\nSELECT x";
        let mut source = RunSource::new(0, 0..text.len());
        source.start_statement(|| text.to_string(), "SELECT x", false);
        assert_eq!(source.current(), Some(11..19));
        source.start_statement(|| text.to_string(), "SELECT x", false);
        assert_eq!(source.current(), Some(23..31));
        // A line inside a block comment looks the same, so it is not trusted
        let text = "/*\nSELECT x\n*/\nGO\nSELECT x";
        let mut source = RunSource::new(0, 0..text.len());
        assert_eq!(found(&mut source, text, "SELECT x"), None);
    }
}
