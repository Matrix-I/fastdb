//! Conservative SQL script boundaries and whitespace formatting. Literals and comments
//! are opaque tokens: semicolons inside them never terminate a statement.

use crate::vendor_script::ScriptDialect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Word,
    Quoted,
    Comment,
    Symbol,
}
#[derive(Debug)]
struct Token<'a> {
    text: &'a str,
    start: usize,
    end: usize,
    kind: Kind,
}

fn tokens(sql: &str) -> Result<Vec<Token<'_>>, String> {
    tokens_policy(sql, false)
}
/// `postgres` reads `E''` strings, ends `--` comments at `\r` as well as `\n`, reads a
/// backtick as an operator character and `[`/`]` as ordinary characters, as the PostgreSQL
/// server does (scan.l: `non_newline [^\n\r]`, `op_chars`, `self`).
fn tokens_policy(sql: &str, postgres: bool) -> Result<Vec<Token<'_>>, String> {
    scan_tokens(sql, postgres, false, postgres, !postgres, None).map_err(|error| error.message)
}

/// Why `scan_tokens` stopped; `unterminated` marks input that ends inside a comment, literal
/// or quoted identifier.
#[derive(Debug)]
struct ScanError {
    message: String,
    unterminated: bool,
}

impl From<&str> for ScanError {
    fn from(message: &str) -> Self {
        Self {
            message: message.into(),
            unterminated: false,
        }
    }
}

fn unterminated(message: &str) -> ScanError {
    ScanError {
        message: message.into(),
        unterminated: true,
    }
}

fn scan_tokens(
    sql: &str,
    escaped_e_strings: bool,
    boundaries_only: bool,
    cr_ends_line_comment: bool,
    vendor_identifier_quotes: bool,
    backslash_reading: Option<ScriptDialect>,
) -> Result<Vec<Token<'_>>, ScanError> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let kind;
        if !boundaries_only && (b[i] == b'#' || b[i..].starts_with(b"/*!")) {
            return Err("MySQL hash comments and executable comments are not supported by script splitting/formatting".into());
        }
        if b[i..].starts_with(b"--") {
            kind = Kind::Comment;
            while i < b.len() && b[i] != b'\n' && !(cr_ends_line_comment && b[i] == b'\r') {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            kind = Kind::Comment;
            let mut depth = 1;
            i += 2;
            while i < b.len() && depth > 0 {
                if b[i..].starts_with(b"/*") {
                    depth += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 && !boundaries_only {
                return Err(unterminated("Unterminated SQL comment"));
            }
        } else if matches!(b[i], b'\'' | b'"')
            || (vendor_identifier_quotes && matches!(b[i], b'`' | b'['))
        {
            kind = Kind::Quoted;
            let quote = if b[i] == b'[' { b']' } else { b[i] };
            let explicit_e = escaped_e_strings
                && quote == b'\''
                && out.last().is_some_and(|t: &Token<'_>| {
                    t.kind == Kind::Word && t.text.eq_ignore_ascii_case("E") && t.end == start
                });
            i += 1;
            loop {
                if i >= b.len() {
                    if boundaries_only {
                        break;
                    }
                    return Err(unterminated("Unterminated SQL literal or identifier"));
                }
                if b[i] == b'\\' && matches!(quote, b'\'' | b'`' | b'"') {
                    if explicit_e {
                        if i + 1 >= b.len() {
                            if boundaries_only {
                                i = b.len();
                                break;
                            }
                            return Err(unterminated("Unterminated E string escape"));
                        }
                        i += 2;
                        continue;
                    }
                    // Backslash quoting depends on the provider/session SQL mode. Reject rather
                    // than accidentally execute a different statement boundary.
                    if boundaries_only {
                        i += 1;
                        continue;
                    }
                    if let Some(dialect) = backslash_reading {
                        i += backslash_run(b, i, quote, dialect).map_err(ScanError::from)?;
                        continue;
                    }
                    return Err("Script splitting/formatting does not support backslashes in string literals; execute the selected statement instead".into());
                }
                if b[i] == quote {
                    i += 1;
                    if i < b.len() && b[i] == quote {
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if b[i] == b'$' && dollar_tag(&sql[i..]).is_some() {
            kind = Kind::Quoted;
            let tag = dollar_tag(&sql[i..]).unwrap();
            i += tag.len();
            if let Some(end) = sql[i..].find(tag) {
                i += end + tag.len();
            } else if boundaries_only {
                i = b.len();
            } else {
                return Err(unterminated("Unterminated dollar-quoted SQL literal"));
            }
        } else if b[i].is_ascii_alphabetic() || b[i] == b'_' || b[i] >= 128 {
            kind = Kind::Word;
            i += 1;
            while i < b.len()
                && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'$') || b[i] >= 128)
            {
                i += 1;
            }
        } else {
            kind = Kind::Symbol;
            i += 1;
            // Preserve contiguous operators, numeric literals and punctuation spacing through
            // the formatter's original-gap policy.
        }
        out.push(Token {
            text: &sql[start..i],
            start,
            end: i,
            kind,
        });
    }
    Ok(out)
}

/// Bytes to read as ordinary characters for the backslash at `b[i]` inside a literal or quoted
/// identifier closed by `quote` (not a PostgreSQL `E''` string), as `dialect`'s server reads it.
/// SQLite, Oracle and Db2 read a backslash as an ordinary character. So does SQL Server, except
/// that a backslash before LF or CRLF continues a string over the line break; the token
/// boundaries stay the same but such a filter is refused rather than read. PostgreSQL plain
/// strings (`standard_conforming_strings`) and MySQL/MariaDB strings (`NO_BACKSLASH_ESCAPES`)
/// escape the next byte or not depending on a session setting: both readings end the literal
/// at the same quote unless an odd run of backslashes stands right before a quote, which is
/// refused. PostgreSQL identifiers and MySQL backtick identifiers never escape.
fn backslash_run(
    b: &[u8],
    i: usize,
    quote: u8,
    dialect: ScriptDialect,
) -> Result<usize, &'static str> {
    use ScriptDialect::*;
    let run = b[i..].iter().take_while(|&&byte| byte == b'\\').count();
    let session_dependent = match dialect {
        Postgres => quote == b'\'',
        MySql => quote != b'`',
        SqlServer => {
            let rest = &b[i + 1..];
            if rest.starts_with(b"\n") || rest.starts_with(b"\r\n") {
                return Err("A backslash before a line break continues a SQL Server string");
            }
            false
        }
        Sqlite | Oracle | Db2 => false,
    };
    if session_dependent && run % 2 == 1 && b.get(i + run) == Some(&quote) {
        return Err("A backslash before a quote depends on the session's escape setting");
    }
    Ok(if dialect == SqlServer { 1 } else { run })
}

/// Execute needs boundaries, not syntax validation or parser error recovery.
/// Quoted contents and nested queries cannot start an independent statement.
pub(crate) fn execute_statement_ranges(sql: &str) -> Vec<(usize, usize)> {
    // Boundary mode retains incomplete tokens instead of returning syntax errors.
    let scanned = scan_tokens(sql, true, true, false, true, None)
        .expect("boundary-only scanning accepts incomplete SQL");
    let significant: Vec<_> = scanned
        .into_iter()
        .filter(|token| token.kind != Kind::Comment)
        .collect();
    let mut ranges = Vec::new();
    let mut start = None;
    let mut end = 0;
    let mut state = ExecuteBoundaryState::default();
    for (index, token) in significant.iter().enumerate() {
        let word = if token.kind == Kind::Word {
            token.text.to_ascii_uppercase()
        } else {
            String::new()
        };
        let next = significant.get(index + 1).map(|t| t.text).unwrap_or("");
        let after_next = significant.get(index + 2).map(|t| t.text).unwrap_or("");
        if token.text == ";" && state.depth == 0 && state.block_depth == 0 {
            if let Some(begin) = start.take() {
                ranges.push((begin, token.end));
            }
            state = ExecuteBoundaryState::default();
            continue;
        }
        if start.is_some()
            && state.starts_independent(&word, next, after_next, &sql[end..token.start])
        {
            ranges.push((start.take().unwrap(), end));
            state = ExecuteBoundaryState::default();
        }
        if start.is_none() {
            start = Some(token.start);
            state.first = word.clone();
        }
        state.advance(&word, token.text, next);
        end = token.end;
    }
    if let Some(begin) = start {
        ranges.push((begin, end));
    }
    ranges
}

#[derive(Default)]
struct ExecuteBoundaryState {
    first: String,
    previous: String,
    main_query_seen: bool,
    procedural: bool,
    depth: usize,
    block_depth: usize,
}

impl ExecuteBoundaryState {
    fn privilege_list(&self) -> bool {
        matches!(self.first.as_str(), "GRANT" | "REVOKE") && !self.main_query_seen
    }

    fn starts_independent(&self, word: &str, next: &str, after_next: &str, gap: &str) -> bool {
        let query_start = is_execute_query(word);
        let cte_main = self.first == "WITH" && !self.main_query_seen && query_start;
        let explain_source = self.first == "EXPLAIN" && !self.main_query_seen && query_start;
        let select_source = word == "SELECT"
            && !self.main_query_seen
            && (self.first == "INSERT" || (self.first == "CREATE" && self.previous == "AS"));
        let prefixed_with = word == "WITH" && (self.first == "EXPLAIN" || self.previous == "AS");
        let foreign_key_action = matches!(self.first.as_str(), "CREATE" | "ALTER")
            && self.previous == "ON"
            && matches!(word, "DELETE" | "UPDATE");
        let time_zone = word == "WITH"
            && next.eq_ignore_ascii_case("TIME")
            && after_next.eq_ignore_ascii_case("ZONE");
        self.depth == 0
            && self.block_depth == 0
            && !self.procedural
            && !self.privilege_list()
            && (query_start
                || (is_execute_command(word) && gap.contains('\n'))
                || (word == "WITH" && !time_zone && !prefixed_with))
            && !cte_main
            && !explain_source
            && !select_source
            && !foreign_key_action
            && !continues_execute_statement(&self.previous, word)
    }

    fn advance(&mut self, word: &str, text: &str, next: &str) {
        if self.first == "CREATE"
            && matches!(word, "TRIGGER" | "PROCEDURE" | "FUNCTION" | "PACKAGE")
        {
            self.procedural = true;
        }
        if self.first == "BEGIN"
            && word == "BEGIN"
            && next != ";"
            && !next.eq_ignore_ascii_case("WORK")
            && !next.eq_ignore_ascii_case("TRANSACTION")
        {
            self.procedural = true;
        }
        if self.depth == 0 {
            let main_query = !self.main_query_seen
                && is_execute_query(word)
                && matches!(self.first.as_str(), "WITH" | "EXPLAIN");
            if (!self.privilege_list() && matches!(word, "SELECT" | "VALUES"))
                || (self.privilege_list() && word == "ON")
            {
                self.main_query_seen = true;
            }
            if word == "WITH" && (self.first == "EXPLAIN" || self.previous == "AS") {
                self.first = "WITH".into();
                self.main_query_seen = false;
            }
            if main_query {
                self.first = word.into();
                self.main_query_seen = word == "SELECT";
            }
            if self.procedural {
                if matches!(word, "BEGIN" | "CASE") && self.previous != "END" {
                    self.block_depth += 1;
                } else if word == "END"
                    && !matches!(
                        next.to_ascii_uppercase().as_str(),
                        "IF" | "LOOP" | "WHILE" | "REPEAT"
                    )
                {
                    self.block_depth = self.block_depth.saturating_sub(1);
                }
            }
        }
        match text {
            "(" => self.depth += 1,
            ")" => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
        self.previous = if word.is_empty() {
            text.into()
        } else {
            word.into()
        };
    }
}

fn is_execute_query(word: &str) -> bool {
    matches!(word, "SELECT" | "INSERT" | "UPDATE" | "DELETE" | "MERGE")
}

fn is_execute_command(word: &str) -> bool {
    matches!(
        word,
        "CREATE"
            | "ALTER"
            | "DROP"
            | "TRUNCATE"
            | "BEGIN"
            | "COMMIT"
            | "ROLLBACK"
            | "SHOW"
            | "EXPLAIN"
            | "GRANT"
            | "REVOKE"
    )
}

fn continues_execute_statement(previous: &str, word: &str) -> bool {
    matches!(
        previous,
        "UNION"
            | "INTERSECT"
            | "EXCEPT"
            | "ALL"
            | "DISTINCT"
            | "AS"
            | "FOR"
            | "DO"
            | "THEN"
            | "ELSE"
            | "."
    ) || (word == "UPDATE" && previous == "KEY")
}

/// PostgreSQL's dollar-quote opener at the start of `sql`:
/// `\$([A-Za-z\x80-\xFF_][A-Za-z\x80-\xFF_0-9]*)?\$`. Shared with the bind-parameter scanner so
/// both read the same literals. The caller checks that `$` does not continue an identifier.
pub(crate) fn dollar_tag(sql: &str) -> Option<&str> {
    let end = sql.get(1..)?.find('$')? + 1;
    let tag = &sql[1..end];
    let tag_char = |c: char| c.is_ascii_alphabetic() || c == '_' || !c.is_ascii();
    (tag.is_empty()
        || (tag.starts_with(tag_char) && tag.chars().all(|c| tag_char(c) || c.is_ascii_digit())))
    .then_some(&sql[..=end])
}

/// Semicolon-delimited statements; client directives and procedural blocks without
/// dollar quoting are rejected. This deliberately does not guess at vendor batch syntax.
pub fn split_script(sql: &str) -> Result<Vec<String>, String> {
    split_script_policy(sql, false)
}

/// PostgreSQL run-scoped sessions: validate all explicit transaction boundaries
/// before executing any statement. Other providers keep the conservative policy.
pub fn split_script_with_transactions(sql: &str) -> Result<Vec<String>, String> {
    let statements = split_script_policy(sql, true)?;
    let mut in_transaction = false;
    for statement in &statements {
        let scanned = tokens_policy(statement, true)?;
        let significant: Vec<_> = scanned
            .iter()
            .filter(|t| t.kind != Kind::Comment && t.text != ";")
            .collect();
        let words: Vec<_> = significant
            .iter()
            .map(|t| t.text.to_ascii_uppercase())
            .collect();
        let first = words.first().map(String::as_str).unwrap_or("");
        let starts = matches!(first, "BEGIN" | "START");
        let ends = matches!(first, "COMMIT" | "END" | "ROLLBACK" | "ABORT");
        if starts || ends {
            let ordinary = significant.iter().all(|t| t.kind == Kind::Word);
            let valid_form = if first == "START" {
                words == ["START", "TRANSACTION"]
            } else {
                words.len() == 1
                    || (words.len() == 2 && matches!(words[1].as_str(), "WORK" | "TRANSACTION"))
            };
            if !ordinary || !valid_form {
                return Err("Unsupported transaction form: use BEGIN / START TRANSACTION, COMMIT or ROLLBACK (optional WORK / TRANSACTION); options, chaining, savepoints and prepared transactions are not supported".into());
            }
            if starts {
                if in_transaction {
                    return Err("Nested BEGIN is not supported in Run script".into());
                }
                in_transaction = true;
            } else {
                if !in_transaction {
                    return Err(
                        "COMMIT / ROLLBACK requires a preceding BEGIN in this script".into(),
                    );
                }
                in_transaction = false;
            }
        } else if matches!(first, "SAVEPOINT" | "RELEASE")
            || words
                .get(0..2)
                .is_some_and(|w| w == ["PREPARE", "TRANSACTION"])
        {
            return Err(
                "Savepoints and prepared transactions are not supported by Run script".into(),
            );
        } else if significant.iter().any(|t| {
            t.kind == Kind::Word
                && matches!(
                    t.text.to_ascii_uppercase().as_str(),
                    "BEGIN" | "COMMIT" | "ROLLBACK"
                )
        }) {
            return Err("Unquoted procedural blocks are not supported by Run script".into());
        }
    }
    if in_transaction {
        return Err(
            "Transaction left open: end each BEGIN with COMMIT or ROLLBACK within the script"
                .into(),
        );
    }
    Ok(statements)
}

/// Persistent PostgreSQL sessions allow transaction boundaries across executions.
/// Keep the conservative lexer and reject transaction options whose state cannot
/// be represented by the toolbar. PostgreSQL validates savepoint existence.
pub fn split_session_script(sql: &str) -> Result<Vec<String>, String> {
    let statements = split_script_policy(sql, true)?;
    for statement in &statements {
        let scanned = tokens_policy(statement, true)?;
        let significant: Vec<_> = scanned
            .iter()
            .filter(|t| t.kind != Kind::Comment && t.text != ";")
            .collect();
        let words: Vec<_> = significant
            .iter()
            .map(|t| t.text.to_ascii_uppercase())
            .collect();
        let first = words.first().map(String::as_str).unwrap_or("");
        let identifier = |i: usize| {
            significant.get(i).is_some_and(|t| {
                t.kind == Kind::Word || (t.kind == Kind::Quoted && t.text.starts_with('"'))
            })
        };
        let ordinary = significant.iter().all(|t| t.kind == Kind::Word);
        let valid = match first {
            "BEGIN" | "COMMIT" | "END" | "ABORT" => {
                ordinary
                    && (words.len() == 1
                        || (words.len() == 2
                            && matches!(words[1].as_str(), "WORK" | "TRANSACTION")))
            }
            "START" => words == ["START", "TRANSACTION"],
            "ROLLBACK" => {
                (ordinary
                    && (words.len() == 1
                        || (words.len() == 2
                            && matches!(words[1].as_str(), "WORK" | "TRANSACTION"))))
                    || (words.get(1).is_some_and(|w| w == "TO")
                        && ((words.len() == 3 && identifier(2))
                            || (words.len() == 4 && words[2] == "SAVEPOINT" && identifier(3))))
            }
            "SAVEPOINT" => words.len() == 2 && identifier(1),
            "RELEASE" => {
                (words.len() == 2 && identifier(1))
                    || (words.len() == 3 && words[1] == "SAVEPOINT" && identifier(2))
            }
            "PREPARE" if words.get(1).is_some_and(|w| w == "TRANSACTION") => false,
            _ => !significant.iter().any(|t| {
                t.kind == Kind::Word
                    && matches!(
                        t.text.to_ascii_uppercase().as_str(),
                        "BEGIN" | "COMMIT" | "ROLLBACK"
                    )
            }),
        };
        if !valid {
            return Err("Unsupported transaction or procedural form in tab session".into());
        }
    }
    Ok(statements)
}

/// State changes apply only after the server acknowledges successful execution. `postgres`
/// lexes as the PostgreSQL server does (`-- c\rBEGIN` begins a transaction); other providers
/// use the provider-neutral rules.
pub fn session_transaction_transition(sql: &str, postgres: bool) -> Option<&'static str> {
    let scanned = tokens_policy(sql, postgres).ok()?;
    let words: Vec<_> = scanned
        .iter()
        .filter(|t| t.kind != Kind::Comment)
        .map(|t| t.text.to_ascii_uppercase())
        .collect();
    match words.first()?.as_str() {
        "BEGIN" | "START" => Some("In transaction"),
        "ROLLBACK" if words.get(1).is_some_and(|w| w == "TO") => Some("In transaction"),
        "COMMIT" | "END" | "ROLLBACK" | "ABORT" => Some("Idle"),
        _ => None,
    }
}

/// Cases where `scan_tokens` reads text differently from `dialect`'s server or the server's
/// reading is not known.
fn filter_lexing_unknown(sql: &str, scanned: &[Token<'_>], dialect: ScriptDialect) -> bool {
    use ScriptDialect::*;
    if dialect == Postgres {
        return false;
    }
    let nests = dialect == SqlServer;
    scanned.iter().enumerate().any(|(index, token)| {
        let text = token.text;
        match token.kind {
            Kind::Comment if text.starts_with("--") => {
                let after = text.as_bytes().get(2).copied();
                (dialect == MySql
                    && after.is_some_and(|b| !b.is_ascii_whitespace() && !b.is_ascii_control()))
                    || crate::vendor_script::line_comment_end(sql, token.start, dialect).is_err()
            }
            Kind::Comment => !nests && text[2..].contains("/*"),
            Kind::Quoted => match text.as_bytes()[0] {
                b'`' => !matches!(dialect, MySql | Sqlite),
                b'[' => {
                    !matches!(dialect, SqlServer | Sqlite)
                        || (dialect == Sqlite && text.contains("]]"))
                }
                b'$' => true,
                b'\'' => {
                    dialect == Oracle
                        && index > 0
                        && scanned[index - 1].end == token.start
                        && matches!(
                            scanned[index - 1].text.to_ascii_lowercase().as_str(),
                            "q" | "nq"
                        )
                }
                _ => false,
            },
            _ => false,
        }
    })
}

/// Clause keywords outside literals, quoted identifiers, comments and subqueries.
#[derive(Default, Debug, PartialEq, Eq)]
pub struct FilterClauses {
    pub order_by: bool,
    pub limit: bool,
    pub offset: bool,
    pub fetch: bool,
}
/// How a table filter reads on `dialect`'s server.
#[derive(Debug, PartialEq, Eq)]
pub enum FilterReading {
    Read(FilterClauses),
    /// The text ends inside a comment, literal or quoted identifier.
    Unterminated,
    /// The server's reading is not known.
    Unknown,
}

/// Lexes as `dialect`'s server does and returns `None` where that reading is unknown, so a
/// caller never trusts a clause it may have misplaced.
pub fn filter_clauses(sql: &str, dialect: ScriptDialect) -> Option<FilterClauses> {
    match read_filter(sql, dialect) {
        FilterReading::Read(clauses) => Some(clauses),
        FilterReading::Unterminated | FilterReading::Unknown => None,
    }
}

/// `filter_clauses`, telling an unterminated filter apart from an unknown reading.
pub fn read_filter(sql: &str, dialect: ScriptDialect) -> FilterReading {
    use ScriptDialect::*;
    if sql.contains('\0') {
        return FilterReading::Unknown;
    }
    let scan = |boundaries_only| match dialect {
        Postgres => scan_tokens(sql, true, boundaries_only, true, false, Some(dialect)),
        SqlServer => scan_tokens(sql, false, boundaries_only, true, true, Some(dialect)),
        _ => scan_tokens(sql, false, boundaries_only, false, true, Some(dialect)),
    };
    let scanned = match scan(false) {
        Ok(scanned) => scanned,
        // The scan reaches the end only when nothing before it was refused; the end is
        // trusted only if every token up to it reads as the server reads it.
        Err(error) if error.unterminated => {
            let Ok(mut scanned) = scan(true) else {
                return FilterReading::Unknown;
            };
            // A block comment with no `*/` at all runs to the end however the server nests,
            // so only the tokens before it need a known reading.
            if scanned.last().is_some_and(|last| {
                last.kind == Kind::Comment
                    && last.text.starts_with("/*")
                    && !last.text[2..].contains("*/")
            }) {
                scanned.pop();
            }
            return if filter_lexing_unknown(sql, &scanned, dialect) {
                FilterReading::Unknown
            } else {
                FilterReading::Unterminated
            };
        }
        Err(_) => return FilterReading::Unknown,
    };
    if filter_lexing_unknown(sql, &scanned, dialect) {
        return FilterReading::Unknown;
    }
    let mut clauses = FilterClauses::default();
    let mut depth = 0;
    let mut previous = String::new();
    for token in scanned {
        if token.kind == Kind::Comment {
            continue;
        }
        if token.kind == Kind::Symbol && token.text == "(" {
            depth += 1;
        }
        if token.kind == Kind::Symbol && token.text == ")" {
            depth -= 1;
        }
        if depth != 0 {
            continue;
        }
        if token.kind == Kind::Word {
            let word = token.text.to_ascii_uppercase();
            match word.as_str() {
                "BY" if previous == "ORDER" => clauses.order_by = true,
                "LIMIT" => clauses.limit = true,
                "OFFSET" => clauses.offset = true,
                "FETCH" => clauses.fetch = true,
                _ => {}
            }
            previous = word;
        } else {
            previous.clear();
        }
    }
    FilterReading::Read(clauses)
}

/// `postgres` marks the PostgreSQL session paths: they allow transaction control,
/// read `E''` strings, whose backslash escapes do not depend on session settings, and end
/// `--` comments at `\r`
fn split_script_policy(sql: &str, postgres: bool) -> Result<Vec<String>, String> {
    // PostgreSQL's wire protocol carries query text as a NUL-terminated string.
    if postgres && sql.contains('\0') {
        return Err("Scripts containing NUL bytes are unsupported".into());
    }
    let tokens = tokens_policy(sql, postgres)?;
    let mut start = 0;
    let mut has_code = false;
    let mut out = Vec::new();
    for token in &tokens {
        if token.kind == Kind::Word {
            let upper = token.text.to_ascii_uppercase();
            if matches!(
                upper.as_str(),
                "DELIMITER" | "GO" | "PROCEDURE" | "TRIGGER" | "DECLARE"
            ) || (!postgres
                && matches!(
                    upper.as_str(),
                    "BEGIN" | "COMMIT" | "ROLLBACK" | "SAVEPOINT" | "TRANSACTION"
                ))
            {
                return Err("Run script supports ordinary statements and dollar-quoted function bodies. Execute transaction control, procedural blocks and vendor batch directives as individual statements.".into());
            }
        }
        if token.text == ";" && token.kind == Kind::Symbol {
            if has_code {
                out.push(sql[start..token.end].trim().to_owned());
            }
            start = token.end;
            has_code = false;
        } else if token.kind != Kind::Comment {
            has_code = true;
        }
    }
    if has_code {
        out.push(sql[start..].trim().to_owned());
    }
    Ok(out)
}

/// Layout-only formatting: never changes token bytes or joins adjacent tokens. Only
/// existing whitespace is replaced, which also preserves operators and literal prefixes.
pub fn format_sql(sql: &str) -> Result<String, String> {
    let tokens = tokens(sql)?;
    let mut out = String::new();
    let mut end = 0;
    let mut depth: usize = 0;
    let mut previous = "";
    for (index, token) in tokens.into_iter().enumerate() {
        let gap = &sql[end..token.start];
        let clause = token.kind == Kind::Word
            && depth == 0
            && matches!(
                token.text.to_ascii_uppercase().as_str(),
                "SELECT"
                    | "FROM"
                    | "WHERE"
                    | "JOIN"
                    | "LEFT"
                    | "RIGHT"
                    | "INNER"
                    | "GROUP"
                    | "ORDER"
                    | "HAVING"
                    | "LIMIT"
                    | "RETURNING"
                    | "UNION"
                    | "VALUES"
                    | "SET"
            );
        if index == 0 {
            out.push_str(gap);
        } else if !gap.is_empty() {
            if previous.starts_with("--")
                || previous == ";"
                || (clause
                    && !matches!(
                        previous.to_ascii_uppercase().as_str(),
                        "UNION" | "ALL" | "LEFT" | "RIGHT" | "INNER"
                    ))
            {
                out.push('\n');
            } else {
                out.push(' ');
            }
        }
        out.push_str(token.text);
        if token.kind == Kind::Symbol {
            if token.text == "(" {
                depth += 1;
            }
            if token.text == ")" {
                depth = depth.saturating_sub(1);
            }
        }
        previous = token.text;
        end = token.end;
    }
    out.push_str(&sql[end..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn boundaries_preserve_literals_comments_and_function_bodies() {
        let sql = "-- start\nselect 'a;''b', \"semi;colon\"; /* ; /* nested */ */ select $$a;b$$; select $body$hello; world$body$; -- last";
        let statements = split_script(sql).unwrap();
        assert_eq!(statements.len(), 3);
        assert!(statements[0].contains("'a;''b'"));
        assert!(statements[1].contains("$$a;b$$"));
        assert_eq!(split_script("-- only\n/* comment */;").unwrap().len(), 0);
        assert!(split_script("select 'unfinished").is_err());
        assert!(split_script("BEGIN; select 1; COMMIT;").is_err());
        assert!(split_script("select 'a\\'; select 2").is_err());
        assert!(split_script("create trigger t begin select 1; end;").is_err());
    }
    #[test]
    fn dollar_tags_follow_postgres_identifier_rules() {
        assert_eq!(
            split_script("SELECT $é$a;b$é$; SELECT 1;").unwrap(),
            vec!["SELECT $é$a;b$é$;", "SELECT 1;"]
        );
        // A tag cannot start with a digit, so `$1$` quotes nothing.
        assert_eq!(split_script("SELECT $1$; SELECT 2;").unwrap().len(), 2);
    }

    #[test]
    fn formatting_keeps_all_tokens_and_is_idempotent() {
        let sql = "select  a::int, 'hello  world' from t -- keep this\nwhere a>=1 and name=E'hello' order by a; select 2;";
        let formatted = format_sql(sql).unwrap();
        assert!(formatted.contains("\nfrom t -- keep this\nwhere"));
        assert!(formatted.contains("'hello  world'"));
        assert_eq!(
            tokens(sql)
                .unwrap()
                .iter()
                .map(|t| t.text)
                .collect::<Vec<_>>(),
            tokens(&formatted)
                .unwrap()
                .iter()
                .map(|t| t.text)
                .collect::<Vec<_>>()
        );
        assert_eq!(format_sql(&formatted).unwrap(), formatted);
    }
}

#[cfg(test)]
mod transaction_tests {
    use super::{split_script, split_script_with_transactions as split};

    #[test]
    fn closed_blocks_aliases_and_session_sql_are_validated_together() {
        let sql = "SET application_name = 'BEGIN; COMMIT'; -- boundary\n BEGIN WORK; CREATE TEMP TABLE t (v text); INSERT INTO t VALUES ($q$ROLLBACK; BEGIN$q$); COMMIT TRANSACTION; START TRANSACTION; SET LOCAL statement_timeout = '1s'; ROLLBACK WORK; BEGIN TRANSACTION; SELECT 1; END; BEGIN; ABORT;";
        assert_eq!(split(sql).unwrap().len(), 13);
        assert!(split_script(sql).is_err());
        assert!(split("SELECT 'BEGIN;'; SELECT 1 AS \"ROLLBACK\";").is_ok());
    }

    #[test]
    fn all_boundaries_are_rejected_before_any_script_execution() {
        for sql in [
            "INSERT INTO t VALUES (1); BEGIN;",
            "BEGIN; BEGIN; COMMIT; COMMIT;",
            "COMMIT;",
            "ROLLBACK;",
            "START;",
            "BEGIN ISOLATION LEVEL SERIALIZABLE; COMMIT;",
            "BEGIN; COMMIT AND CHAIN;",
            "BEGIN; ROLLBACK TO point;",
            "BEGIN; SAVEPOINT p; COMMIT;",
            "RELEASE p;",
            "PREPARE TRANSACTION 'id';",
            "COMMIT PREPARED 'id';",
            "BEGIN; GO; COMMIT;",
            "BEGIN; SELECT 'unterminated",
            "BEGIN; SELECT 'a\\b'; COMMIT;",
        ] {
            assert!(split(sql).is_err(), "accepted unsupported script: {sql}");
        }
    }
}

#[cfg(test)]
mod persistent_tests {
    use super::*;
    #[test]
    fn boundaries_and_savepoints_can_span_runs() {
        for sql in [
            "BEGIN",
            "COMMIT",
            "SAVEPOINT s",
            "ROLLBACK TO s",
            "ROLLBACK TO SAVEPOINT \"quoted name\"",
            "RELEASE SAVEPOINT s",
            "BEGIN; SELECT 1",
        ] {
            assert!(split_session_script(sql).is_ok(), "{sql}");
        }
        for sql in [
            "COMMIT AND CHAIN",
            "PREPARE TRANSACTION 'x'",
            "BEGIN SELECT 1 END",
            "SAVEPOINT s extra",
            "ROLLBACK TO",
        ] {
            assert!(split_session_script(sql).is_err(), "{sql}");
        }
        assert_eq!(
            session_transaction_transition("/* comment */ ROLLBACK TO s", true),
            Some("In transaction")
        );
        assert_eq!(session_transaction_transition("SELECT 'BEGIN'", true), None);
        // PostgreSQL ends a `--` comment at a lone CR, so BEGIN is code there.
        assert_eq!(
            session_transaction_transition("-- c\rBEGIN", true),
            Some("In transaction")
        );
        assert_eq!(session_transaction_transition("-- c\rBEGIN", false), None);
        assert!(split_session_script("SELECT ';'; SELECT $$BEGIN; END$$").is_ok());
    }

    #[test]
    fn postgres_scripts_end_line_comments_at_a_carriage_return() {
        assert_eq!(
            split_session_script("SELECT 1 -- c\r; SELECT 2").unwrap(),
            vec!["SELECT 1 -- c\r;".to_string(), "SELECT 2".to_string()]
        );
        assert_eq!(
            split_script_with_transactions("SELECT 1 -- c\r; SELECT 2")
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            split_session_script("SELECT 1 -- c\r'\n; SELECT 2 '").unwrap(),
            vec!["SELECT 1 -- c\r'\n; SELECT 2 '".to_string()]
        );
        // Provider-neutral paths keep ending `--` comments at `\n` only.
        assert_eq!(split_script("SELECT 1 -- c\r; SELECT 2").unwrap().len(), 1);
    }

    #[test]
    fn postgres_scripts_read_backticks_as_operator_characters() {
        // PostgreSQL reads `` ` `` as an operator character (scan.l `op_chars`), so the `;`
        // is inside the literal `' ` ; SELECT 2 ` '`.
        let sql = "SELECT 1 ` ' ` ; SELECT 2 ` '";
        assert_eq!(split_session_script(sql).unwrap(), vec![sql.to_string()]);
        assert_eq!(split_script_with_transactions(sql).unwrap().len(), 1);
        assert_eq!(
            split_session_script("SELECT 1 `-- c\n; SELECT 2").unwrap(),
            vec!["SELECT 1 `-- c\n;".to_string(), "SELECT 2".to_string()]
        );
        // Provider-neutral paths keep reading backticks as quotes.
        assert!(split_script(sql).is_err());
    }

    #[test]
    fn postgres_scripts_read_brackets_as_ordinary_characters() {
        // PostgreSQL reads `[` and `]` as `self` characters (scan.l), so the `;` is inside the
        // literal `' ] ; SELECT 2 '`.
        let sql = "SELECT a[1], b[ ' ] ; SELECT 2 ' ]";
        assert_eq!(split_session_script(sql).unwrap(), vec![sql.to_string()]);
        assert_eq!(split_script_with_transactions(sql).unwrap().len(), 1);
        assert_eq!(
            split_session_script("SELECT a[1]; SELECT b[2]").unwrap(),
            vec!["SELECT a[1];".to_string(), "SELECT b[2]".to_string()]
        );
        // Provider-neutral paths keep reading `[...]` as a quote.
        assert!(split_script(sql).is_err());
    }
}

#[cfg(test)]
mod filter_clause_tests {
    use super::filter_clauses;
    use crate::vendor_script::ScriptDialect::{self, *};
    fn clauses(sql: &str, dialect: ScriptDialect) -> Option<super::FilterClauses> {
        filter_clauses(sql, dialect)
    }
    #[test]
    fn quoted_and_nested_keywords_do_not_change_outer_paging() {
        let c = clauses(
            "WHERE x = 'a LIMIT b ORDER BY c' AND y IN (SELECT x FROM t LIMIT 1)",
            Postgres,
        )
        .unwrap();
        assert!(!c.limit && !c.order_by);
        let c = clauses(
            "WHERE x='ORDER BY' ORDER /*comment*/ BY id LIMIT 5",
            Postgres,
        )
        .unwrap();
        assert!(c.order_by && c.limit);
        assert!(!clauses("WHERE \"LIMIT\" = 1", Postgres).unwrap().limit);
        let c = clauses(r#"WHERE x=E'alpha\' LIMIT' ORDER BY id"#, Postgres).unwrap();
        assert!(!c.limit && c.order_by);
    }

    #[test]
    fn line_comments_end_where_the_server_ends_them() {
        // PostgreSQL and SQL Server end `--` at a lone CR, so the LIMIT is code.
        for dialect in [Postgres, SqlServer] {
            assert!(clauses("WHERE x = 1 -- c\rLIMIT 5", dialect).unwrap().limit);
        }
        // MySQL and SQLite end it only at LF: the LIMIT is inside the comment.
        for dialect in [MySql, Sqlite] {
            assert!(!clauses("WHERE x = 1 -- c\rLIMIT 5", dialect).unwrap().limit);
        }
        // Unverified: Oracle/Db2 lone CR, SQL Server other line breaks.
        for dialect in [Oracle, Db2] {
            assert!(clauses("WHERE x = 1 -- c\rLIMIT 5", dialect).is_none());
        }
        assert!(clauses("WHERE x = 1 -- c\u{b}LIMIT 5", SqlServer).is_none());
        assert!(clauses("WHERE x = 1 --c\nLIMIT 5", MySql).is_none());
    }

    #[test]
    fn quotes_follow_the_provider() {
        assert!(!clauses("WHERE `a LIMIT` = 1", MySql).unwrap().limit);
        assert!(!clauses("WHERE [a LIMIT] = 1", SqlServer).unwrap().limit);
        assert!(clauses("WHERE `a` = 1", SqlServer).is_none());
        assert!(clauses("WHERE [a] = 1", Db2).is_none());
        assert!(clauses("WHERE x = q'[it's]' LIMIT 1", Oracle).is_none());
        assert!(clauses("WHERE $t$ x $t$ = 1", MySql).is_none());
        assert!(clauses("WHERE x = 1 \0LIMIT 1", Postgres).is_none());
        assert!(clauses("WHERE x = 1 /* a /* b */ LIMIT 1 */", Oracle).is_none());
        // SQL Server nests block comments, so the whole text is one comment.
        let nested = clauses("WHERE x = 1 /* a /* b */ LIMIT 1 */", SqlServer).unwrap();
        assert!(!nested.limit);
    }

    #[test]
    fn a_filter_ending_inside_a_comment_or_literal_is_unterminated() {
        use super::{FilterReading::*, read_filter};
        for dialect in [Postgres, MySql, Sqlite, SqlServer, Oracle, Db2] {
            assert_eq!(
                read_filter("x = 1 /* note", dialect),
                Unterminated,
                "{dialect:?}"
            );
            assert_eq!(
                read_filter("x = 'abc", dialect),
                Unterminated,
                "{dialect:?}"
            );
            assert!(matches!(read_filter("x = 1 /* note */", dialect), Read(_)));
        }
        assert_eq!(read_filter("x = $t$ abc", Postgres), Unterminated);
        assert_eq!(read_filter(r"x = E'abc\", Postgres), Unterminated);
        // Nesting servers keep the comment open; elsewhere the first `*/` may close it.
        assert_eq!(read_filter("x = 1 /* a /* b */", SqlServer), Unterminated);
        assert_eq!(read_filter("x = 1 /* a /* b */", Sqlite), Unknown);
        // A comment with no `*/` at all is open on every server, nesting or not.
        for dialect in [MySql, Sqlite, Oracle, Db2, SqlServer, Postgres] {
            let open = "id > 0 /* see /* old note";
            assert_eq!(read_filter(open, dialect), Unterminated, "{dialect:?}");
        }
        assert_eq!(read_filter("x = q'[it's]' /* a /* b", Oracle), Unknown);
        // The lexing before the open token is unknown, so its end is too.
        assert_eq!(read_filter("x = q'[it's]'", Oracle), Unknown);
        assert_eq!(read_filter("x = `a` + 'b", SqlServer), Unknown);
        assert_eq!(read_filter("x = 'a\\\nb", SqlServer), Unknown);
    }

    #[test]
    fn backslashes_in_literals_are_read_the_way_each_server_reads_them() {
        // An ordinary character in plain literals on these servers.
        for dialect in [SqlServer, Sqlite, Oracle, Db2, Postgres] {
            let c = clauses(r"path = 'C:\temp' ORDER BY id", dialect).unwrap();
            assert!(c.order_by && !c.limit, "{dialect:?}");
            let c = clauses(r"x = 'a\' ORDER BY id", dialect);
            if dialect == Postgres {
                assert!(c.is_none(), "standard_conforming_strings decides");
            } else {
                assert!(c.unwrap().order_by, "{dialect:?}");
            }
        }
        assert!(clauses(r#""a\b" = 1 LIMIT 1"#, Postgres).unwrap().limit);
        // T-SQL continues a string literal after a backslash before LF or CRLF.
        assert!(clauses("x = 'a\\\nb' ORDER BY id", SqlServer).is_none());
        assert!(clauses("x = 'a\\\r\nb' ORDER BY id", SqlServer).is_none());
        assert!(clauses("x = \"a\\\nb\" ORDER BY id", SqlServer).is_none());
        assert!(
            clauses("x = 'a\\\rb' ORDER BY id", SqlServer)
                .unwrap()
                .order_by
        );
        // E strings escape; a plain string's escapes follow standard_conforming_strings, so
        // only a reading that ends the literal at the same quote either way is trusted.
        let c = clauses(r"x = E'a\'b' ORDER BY id", Postgres).unwrap();
        assert!(c.order_by);
        assert!(clauses(r"x = 'a\' AND y = ' LIMIT 1 --'", Postgres).is_none());
        assert!(clauses(r"x = 'a\\' LIMIT 1", Postgres).unwrap().limit);
        // MySQL: NO_BACKSLASH_ESCAPES decides, so likewise; backticks never escape.
        let c = clauses(r"path = 'C:\temp' ORDER BY id", MySql).unwrap();
        assert!(c.order_by);
        assert!(clauses(r"x = 'a\\' LIMIT 1", MySql).unwrap().limit);
        assert!(clauses(r#"x = "a\\\"" LIMIT 1"#, MySql).is_none());
        assert!(clauses(r"x = 'a\' AND y = ' LIMIT 1 -- '", MySql).is_none());
        assert!(clauses(r"`a\` = 1 LIMIT 1", MySql).unwrap().limit);
    }
}
