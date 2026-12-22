//! Parameter detection, validation, and safe SQL substitution.
//!
//! Handles:
//! - Named parameters: `:param_name`, `@param_name` (excluding PostgreSQL type casts `::type`)
//! - Positional parameters: `$1`, `$2`, `?1`, `?2`, and `?`, which takes the number after the
//!   largest `?` number before it
//! - Safe parameter typing (String, Integer, Float, Boolean, Date, Null, Raw)
//! - SQL injection-proof substitution with type validation

use std::collections::HashSet;

/// MySQL/MariaDB reserve @names for server session variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AtSignMode {
    #[default]
    BindParameter,
    ServerVariable,
}

/// How a backslash inside a plain `'...'` or `"..."` literal is read, and therefore how
/// string values are written as literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StringEscapes {
    /// Backslash is an ordinary character (SQLite, ODBC providers).
    /// Values are written as `'...'` with `'` doubled and backslashes kept as-is.
    #[default]
    Standard,
    /// MySQL/MariaDB default: backslash escapes the next byte in `'...'` and `"..."`.
    /// Values are written as `'...'` with `'` doubled; a value containing `\` or NUL is written
    /// as `(_utf8mb4 X'..')`, which reads the same with or without `NO_BACKSLASH_ESCAPES`.
    /// The scanner does not detect `NO_BACKSLASH_ESCAPES` or `ANSI_QUOTES`.
    Backslash,
    /// PostgreSQL: plain literals are read like `Standard` and `E'...'` honours backslashes.
    /// A value containing a backslash is written as `E'...'` with `\` doubled, which the server
    /// reads the same whatever `standard_conforming_strings` is set to.
    PostgresEscapeStrings,
}

/// Which comment and quoting forms the provider's server recognises, so the scanner never
/// reads text as a literal or comment that the server reads as code (or the reverse).
///
/// Every style reads `--` line comments, `'...'` and `"..."`; `` `...` `` is an identifier only
/// on MySQL and SQLite. Where the server's reading is not known (whether `/* */` comments nest,
/// what a backtick is, whether a lone `\r` ends a `--` comment, what follows a NUL byte on
/// MySQL and SQLite), the scanner hides the rest of
/// the input: a hidden parameter reaches the server unbound and fails, while guessing wrong
/// would expose text the server reads as part of a literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScannerStyle {
    /// Db2 and unknown servers: `$` is an ordinary identifier character, `[` is not a quote,
    /// and comment nesting, backticks and a lone `\r` in a `--` comment hide the rest.
    #[default]
    Standard,
    /// PostgreSQL: `/* */` comments nest, `$tag$...$tag$` is a string literal, `E'...'` honours
    /// backslash escapes, `--` comments end at `\r` as well as `\n`, and a backtick is an
    /// operator character (scan.l `op_chars`).
    Postgres,
    /// MySQL/MariaDB: `#` starts a line comment, `--` does only when followed by whitespace or
    /// a control character, and `/*! ... */` content is code. A versioned `/*!NNNNN` comment is
    /// code or a comment depending on the server version, so it hides the rest of the input.
    /// Comment nesting is unknown (version-dependent).
    MySql,
    /// SQL Server: `/* */` comments nest, `[...]` is an identifier where `]]` is a `]`, and
    /// `--` comments end at `\r` as well as `\n`. A backtick hides the rest.
    SqlServer,
    /// SQLite: `/* */` comments do not nest and `[...]` is an identifier ending at the first `]`.
    Sqlite,
    /// Oracle: `q'X...X'` alternative quoting (also `nq'`); comment nesting, backticks and a
    /// lone `\r` in a `--` comment hide the rest.
    Oracle,
}

/// Per-provider lexical rules shared by parameter detection and substitution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParamDialect {
    pub at_sign: AtSignMode,
    pub string_escapes: StringEscapes,
    pub scanner: ScannerStyle,
}

pub fn extract_parameters_with_dialect(sql: &str, dialect: ParamDialect) -> Vec<SqlParameter> {
    scan_parameters(sql, dialect)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamKind {
    Named,
    PositionalDollar,
    PositionalQuestion,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlParameter {
    pub name: String,
    pub kind: ParamKind,
    pub start_byte: usize,
    pub end_byte: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    String,
    Integer,
    Float,
    Boolean,
    Date,
    Null,
    Raw,
}

impl ParamType {
    pub fn all() -> &'static [ParamType] {
        &[
            ParamType::String,
            ParamType::Integer,
            ParamType::Float,
            ParamType::Boolean,
            ParamType::Date,
            ParamType::Null,
            ParamType::Raw,
        ]
    }

    pub fn label(&self) -> &'static str {
        match self {
            ParamType::String => "String",
            ParamType::Integer => "Integer",
            ParamType::Float => "Float",
            ParamType::Boolean => "Boolean",
            ParamType::Date => "Date/Time",
            ParamType::Null => "NULL",
            ParamType::Raw => "Raw SQL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamBinding {
    pub name: String,
    pub param_type: ParamType,
    pub value: String,
}

/// Scans SQL text and returns all parameter occurrences in order of appearance.
/// Uses the standard dialect: string literals (`'...'`) and comments (`--...`, `/*...*/`) are
/// ignored; provider-specific forms such as PostgreSQL `$$...$$` need
/// [`extract_parameters_with_dialect`].
/// PostgreSQL type casts (`::type`) are not treated as parameters.
pub fn extract_parameters(sql: &str) -> Vec<SqlParameter> {
    scan_parameters(sql, ParamDialect::default())
}

/// True when the quote at `quote_at` directly follows a standalone `E`/`e` word, which makes
/// it a PostgreSQL escape string (other servers read an identifier and a plain literal).
/// Mirrors `explicit_e` in `script.rs`: the `E` must not be the tail of a longer word (letters,
/// digits, `_`, `$`, non-ASCII) and no space may separate it.
fn follows_standalone_e(b: &[u8], quote_at: usize) -> bool {
    quote_at >= 1
        && b[quote_at - 1].eq_ignore_ascii_case(&b'e')
        && (quote_at == 1 || !is_word_byte(b[quote_at - 2]))
}

/// Bytes that continue an unquoted identifier (letters, digits, `_`, `$`, non-ASCII).
fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$') || c >= 128
}

/// Byte length of the line comment starting at `b[0]`, if the provider reads one there.
fn line_comment_start(b: &[u8], scanner: ScannerStyle) -> Option<usize> {
    match b {
        [b'#', ..] if scanner == ScannerStyle::MySql => Some(1),
        // MySQL reads `--` as a comment only before whitespace, a control character or the end
        // of input; otherwise `1--1` is `1 - -1`.
        [b'-', b'-', next, ..] if scanner == ScannerStyle::MySql => {
            (next.is_ascii_whitespace() || next.is_ascii_control()).then_some(2)
        }
        [b'-', b'-', ..] => Some(2),
        _ => None,
    }
}

/// True when `b` starts with a line break other than `\n` and `\r` (VT, FF, NEL, U+2028,
/// U+2029): no documentation establishes whether SQL Server, Oracle or Db2 end a `--` comment
/// there.
pub(crate) fn is_unverified_line_break(b: &[u8]) -> bool {
    matches!(
        b,
        [0x0B | 0x0C, ..] | [0xC2, 0x85, ..] | [0xE2, 0x80, 0xA8 | 0xA9, ..]
    )
}

fn scan_parameters(sql: &str, dialect: ParamDialect) -> Vec<SqlParameter> {
    let mode = dialect.at_sign;
    let backslash_escapes = dialect.string_escapes == StringEscapes::Backslash;
    let scanner = dialect.scanner;
    // MySQL/MariaDB end a line comment at a NUL byte (sql_lex.cc), SQLite stops reading the
    // input there (tokenize.c `CC_NUL`), and how any server reads on from it is not
    // established, so nothing from the first NUL on is scanned.
    let sql = sql.split('\0').next().unwrap_or(sql);
    let mut params = Vec::new();
    let b = sql.as_bytes();
    let len = b.len();
    let mut i = 0;

    let mut largest_question_number: u64 = 0;
    let mut in_executable_comment = false;

    while i < len {
        // Skip whitespace
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment: `--`, and `#` on MySQL. PostgreSQL (scan.l: `non_newline [^\n\r]`) and
        // SQL Server (documented: CR or LF) also end it at `\r`; SQLite (tokenize.c) and MySQL
        // (sql_lex.cc) only at `\n`. Oracle and Db2 are undocumented: a lone `\r` hides the rest.
        // Other line breaks (VT, FF, NEL, U+2028, U+2029) are undocumented on SQL Server, Oracle
        // and Db2 and hide the rest there.
        if let Some(opener) = line_comment_start(&b[i..], scanner) {
            i += opener;
            while i < len && b[i] != b'\n' {
                if matches!(
                    scanner,
                    ScannerStyle::SqlServer | ScannerStyle::Oracle | ScannerStyle::Standard
                ) && is_unverified_line_break(&b[i..])
                {
                    return params;
                }
                if b[i] == b'\r' {
                    match scanner {
                        ScannerStyle::Postgres | ScannerStyle::SqlServer => break,
                        ScannerStyle::Oracle | ScannerStyle::Standard
                            if b.get(i + 1) != Some(&b'\n') =>
                        {
                            return params;
                        }
                        _ => {}
                    }
                }
                i += 1;
            }
            continue;
        }

        // MySQL executable comments: the server reads `/*! ... */` content as SQL, so only the
        // opener and the closing `*/` are skipped.
        if scanner == ScannerStyle::MySql {
            if b[i..].starts_with(b"/*")
                && b.get(i + 2).is_some_and(|c| c.eq_ignore_ascii_case(&b'm'))
                && b.get(i + 3) == Some(&b'!')
            {
                // `/*M!` is code on MariaDB and a comment on MySQL: hide the rest.
                break;
            }
            if !in_executable_comment && b[i..].starts_with(b"/*!") {
                if b.get(i + 3).is_some_and(u8::is_ascii_digit) {
                    // `/*!NNNNN` is code only from that server version on (and fewer than five
                    // digits make an ordinary comment): hide the rest.
                    break;
                }
                i += 3;
                in_executable_comment = true;
                continue;
            }
            if in_executable_comment && b[i..].starts_with(b"*/") {
                i += 2;
                in_executable_comment = false;
                continue;
            }
        }

        // Block comment: `/* ... */`
        if b[i..].starts_with(b"/*") {
            i = block_comment_end(b, i, scanner);
            continue;
        }

        // Bracketed identifier: `[...]` on SQL Server and SQLite
        if b[i] == b'[' && matches!(scanner, ScannerStyle::SqlServer | ScannerStyle::Sqlite) {
            i = bracket_identifier_end(b, i, scanner == ScannerStyle::SqlServer);
            continue;
        }

        // Oracle alternative quoting: `q'X...X'`, `nq'X...X'`
        if scanner == ScannerStyle::Oracle
            && let Some(end) = oracle_q_quote_end(sql, i)
        {
            i = end;
            continue;
        }

        // Quoted string literal: `'...'`
        if b[i] == b'\'' {
            let escape_string = backslash_escapes
                || (scanner == ScannerStyle::Postgres && follows_standalone_e(b, i));
            i += 1;
            while i < len {
                if escape_string && b[i] == b'\\' {
                    // PostgreSQL E'...' and MySQL strings: a backslash consumes the next byte
                    // (`\'`, `\\`).
                    i = (i + 2).min(len);
                } else if b[i] == b'\'' {
                    i += 1;
                    if i < len && b[i] == b'\'' {
                        i += 1; // Escaped quote ''
                    } else {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Backtick: an identifier quote on MySQL and SQLite (tokenize.c `CC_QUOTE`) and an
        // operator character on PostgreSQL. Elsewhere its reading is unknown: hide the rest.
        if b[i] == b'`'
            && matches!(
                scanner,
                ScannerStyle::SqlServer | ScannerStyle::Oracle | ScannerStyle::Standard
            )
        {
            break;
        }

        // Quoted identifier: `"..."` or `` `...` ``; under MySQL rules `"..."` is a string.
        if b[i] == b'"' || (b[i] == b'`' && scanner != ScannerStyle::Postgres) {
            let q = b[i];
            let escapes = backslash_escapes && q == b'"';
            i += 1;
            while i < len {
                if escapes && b[i] == b'\\' {
                    i = (i + 2).min(len);
                } else if b[i] == q {
                    i += 1;
                    if i < len && b[i] == q {
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Consume the whole native name: $ and . are legal in MySQL variables,
        // so filtering extracted @names later would leave false $1 parameters.
        if mode == AtSignMode::ServerVariable && b[i] == b'@' {
            i += 1;
            if i < len && b[i] == b'@' {
                i += 1;
            }
            while i < len
                && (b[i].is_ascii_alphanumeric()
                    || matches!(b[i], b'_' | b'.' | b'$')
                    || b[i] >= 0x80)
            {
                i += 1;
            }
            // Quoted variable names are consumed by the quote branches above
            // on the next iteration, preserving their embedded parameter sigils.
            continue;
        }

        // PostgreSQL dollar-quoted string: `$$...$$` or `$tag$...$tag$`. Elsewhere, and after
        // an identifier byte, `$` is part of an identifier.
        if scanner == ScannerStyle::Postgres
            && b[i] == b'$'
            && (i == 0 || !is_word_byte(b[i - 1]))
            && let Some(tag) = crate::script::dollar_tag(&sql[i..])
        {
            i += tag.len();
            if let Some(pos) = sql[i..].find(tag) {
                i += pos + tag.len();
            } else {
                i = len;
            }
            continue;
        }

        // PostgreSQL type cast: `::`
        if i + 1 < len && b[i] == b':' && b[i + 1] == b':' {
            i += 2;
            // Skip the type identifier
            while i < len && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            continue;
        }

        // Named parameter: `:name` or `@name`
        if (b[i] == b':' || b[i] == b'@') && i + 1 < len {
            let prev_byte = if i > 0 { Some(b[i - 1]) } else { None };
            let prev_is_boundary = prev_byte
                .is_none_or(|c| !c.is_ascii_alphanumeric() && c != b'_' && c != b':' && c != b'@');

            if prev_is_boundary {
                let start = i;
                let next = b[i + 1];
                // Must begin with an ASCII letter or underscore, not another @ or :
                if next.is_ascii_alphabetic() || next == b'_' {
                    // Letters of any script, so no part of the name stays behind in the SQL.
                    let rest = &sql[i + 1..];
                    i += 1 + rest
                        .find(|c: char| !c.is_alphanumeric() && c != '_')
                        .unwrap_or(rest.len());
                    let name = sql[start..i].to_string();
                    params.push(SqlParameter {
                        name,
                        kind: ParamKind::Named,
                        start_byte: start,
                        end_byte: i,
                    });
                    continue;
                }
            }
        }

        // Positional parameter: `$1`, `$2`; after an identifier byte (`col$1`) it is part of
        // the identifier.
        // SQL Server has no `$n` parameters: `$1.50` is a money literal.
        if b[i] == b'$'
            && scanner != ScannerStyle::SqlServer
            && (i == 0 || !is_word_byte(b[i - 1]))
            && i + 1 < len
            && b[i + 1].is_ascii_digit()
        {
            let start = i;
            i += 1;
            while i < len && b[i].is_ascii_digit() {
                i += 1;
            }
            let name = sql[start..i].to_string();
            params.push(SqlParameter {
                name,
                kind: ParamKind::PositionalDollar,
                start_byte: start,
                end_byte: i,
            });
            continue;
        }

        // Positional parameter: `?1`, `?2`, or a bare `?`, numbered one above the largest `?`
        // number so far (SQLite, https://www.sqlite.org/lang_expr.html#varparam; unlike there,
        // named parameters do not count).
        if b[i] == b'?' {
            let start = i;
            i += 1;
            while i < len && b[i].is_ascii_digit() {
                i += 1;
            }
            let digits = &sql[start + 1..i];
            let name = if digits.is_empty() {
                largest_question_number += 1;
                format!("?{largest_question_number}")
            } else {
                // `?01` is the same parameter as `?1`.
                let number = match digits.trim_start_matches('0') {
                    "" => "0",
                    significant => significant,
                };
                // A number above u32 is no real parameter number: it keeps its own name but does
                // not count, so the u64 counter cannot overflow.
                if let Ok(number) = number.parse::<u32>() {
                    largest_question_number = largest_question_number.max(number.into());
                }
                format!("?{number}")
            };
            params.push(SqlParameter {
                name,
                kind: ParamKind::PositionalQuestion,
                start_byte: start,
                end_byte: i,
            });
            continue;
        }

        i += 1;
    }

    params
}

/// Index just past the `/* ... */` comment opening at `start` (the end of input if it is not
/// closed).
fn block_comment_end(b: &[u8], start: usize, scanner: ScannerStyle) -> usize {
    let mut i = start + 2;
    let mut depth = 1;
    while i < b.len() {
        if b[i..].starts_with(b"/*") {
            match scanner {
                ScannerStyle::Postgres | ScannerStyle::SqlServer => {
                    depth += 1;
                    i += 2;
                    continue;
                }
                // SQLite ends every comment at the first `*/`.
                ScannerStyle::Sqlite => {}
                // Nesting unknown: either reading could expose literal text, so hide the rest.
                ScannerStyle::Standard | ScannerStyle::MySql | ScannerStyle::Oracle => {
                    return b.len();
                }
            }
        }
        if b[i..].starts_with(b"*/") {
            i += 2;
            depth -= 1;
            if depth == 0 {
                return i;
            }
            continue;
        }
        i += 1;
    }
    b.len()
}

/// Index just past the `[...]` identifier opening at `start`. SQL Server reads `]]` as a `]`
/// inside the name; SQLite ends the name at the first `]`.
fn bracket_identifier_end(b: &[u8], start: usize, doubled_close_escapes: bool) -> usize {
    let mut i = start + 1;
    while i < b.len() {
        if b[i] == b']' {
            i += 1;
            if doubled_close_escapes && b.get(i) == Some(&b']') {
                i += 1;
                continue;
            }
            return i;
        }
        i += 1;
    }
    b.len()
}

/// Index just past an Oracle `q'X...X'` or `nq'X...X'` literal starting at `start`, if one
/// starts there. `[`, `{`, `<` and `(` close with their pair; any other delimiter closes with
/// itself. An unterminated or invalid one hides the rest of the input.
fn oracle_q_quote_end(sql: &str, start: usize) -> Option<usize> {
    let b = sql.as_bytes();
    if start > 0 && is_word_byte(b[start - 1]) {
        return None;
    }
    let mut i = start;
    if b[i].eq_ignore_ascii_case(&b'n') {
        i += 1;
    }
    if !b.get(i)?.eq_ignore_ascii_case(&b'q') || b.get(i + 1) != Some(&b'\'') {
        return None;
    }
    i += 2;
    let Some(open) = sql[i..].chars().next().filter(|c| !c.is_whitespace()) else {
        return Some(b.len());
    };
    let close = match open {
        '[' => ']',
        '{' => '}',
        '<' => '>',
        '(' => ')',
        other => other,
    };
    i += open.len_utf8();
    let mut terminator = [0; 5];
    let terminator = {
        let n = close.encode_utf8(&mut terminator).len();
        terminator[n] = b'\'';
        &terminator[..=n]
    };
    Some(
        b[i..]
            .windows(terminator.len())
            .position(|w| w == terminator)
            .map_or(b.len(), |pos| i + pos + terminator.len()),
    )
}

/// Returns unique parameter names in their first-appearance order.
pub fn distinct_parameter_names(params: &[SqlParameter]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for p in params {
        if seen.insert(p.name.clone()) {
            names.push(p.name.clone());
        }
    }
    names
}

/// Writes `value` as a string literal the provider reads back unchanged.
fn quote_string_literal(value: &str, escapes: StringEscapes) -> String {
    let quotes_doubled = |v: &str| v.replace('\'', "''");
    match escapes {
        StringEscapes::Standard => format!("'{}'", quotes_doubled(value)),
        StringEscapes::Backslash if value.contains(['\\', '\0']) => mysql_hex_string(value),
        StringEscapes::Backslash => format!("'{}'", quotes_doubled(value)),
        StringEscapes::PostgresEscapeStrings if value.contains('\\') => {
            format!("E'{}'", quotes_doubled(&value.replace('\\', "\\\\")))
        }
        StringEscapes::PostgresEscapeStrings => format!("'{}'", quotes_doubled(value)),
    }
}

/// MySQL/MariaDB read a backslash in `'...'` one way by default and another with
/// `NO_BACKSLASH_ESCAPES`, which the client cannot see, and how they read a NUL inside a literal
/// is not established. A hex string holds neither, so every SQL mode reads the same characters,
/// and the script splitter's refusal of backslashes in literals never applies to it. The
/// `_utf8mb4` introducer makes it a character string instead of a binary one (MySQL
/// "Hexadecimal Literals"; MariaDB `literal: UNDERSCORE_CHARSET hex_or_bin_String`). The
/// parentheses keep a neighbouring identifier character from joining the introducer.
/// db-wire writes the same form in `sql::mysql_hex_literal`; keep the two in step.
fn mysql_hex_string(value: &str) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len() * 2 + 14);
    out.push_str("(_utf8mb4 X'");
    for byte in value.bytes() {
        out.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(HEX_DIGITS[usize::from(byte & 0x0F)]));
    }
    out.push_str("')");
    out
}

/// SQL Server drops a backslash followed by LF or CRLF inside a string constant (Microsoft docs,
/// "Backslash (Line Continuation) (Transact-SQL)"), so the literal is closed after such a
/// backslash and the parts are concatenated. The first part is cast to VARCHAR(MAX) so the
/// concatenation is not truncated at 8000 bytes. db-wire splits the same way in
/// `sql::quoted_literal` (with `N'..'` and NVARCHAR); keep the two in step.
fn sql_server_string_literal(value: &str) -> String {
    let quote = |part: &str| quote_string_literal(part, StringEscapes::Standard);
    let mut parts = Vec::new();
    let mut start = 0;
    for (index, _) in value.match_indices('\\') {
        let rest = &value[index + 1..];
        if rest.starts_with('\n') || rest.starts_with("\r\n") {
            parts.push(&value[start..=index]);
            start = index + 1;
        }
    }
    if parts.is_empty() {
        return quote(value);
    }
    parts.push(&value[start..]);
    let mut literal = format!("(CAST({} AS VARCHAR(MAX))", quote(parts[0]));
    for part in &parts[1..] {
        literal.push_str(" + ");
        literal.push_str(&quote(part));
    }
    literal.push(')');
    literal
}

/// A negative number right after a `-` in the query would otherwise form a `--` comment.
fn signed_number_literal(text: String) -> String {
    if text.starts_with('-') {
        format!("({text})")
    } else {
        text
    }
}

/// Writes a validated finite number with the digits as typed, since printing the parsed f64 would
/// round them. A whole number gets `.0`, so the server does not read it as an integer. Every `+`
/// is dropped: it carries no meaning, and `+` is an allowed script delimiter (vendor_script.rs),
/// which must not occur inside a bound value.
fn float_literal(number: &str) -> String {
    let (sign, unsigned) = match number.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", number.strip_prefix('+').unwrap_or(number)),
    };
    let (mantissa, exponent) =
        unsigned.split_at(unsigned.find(['e', 'E']).unwrap_or(unsigned.len()));
    let or_zero = |digits: &str| if digits.is_empty() { "0" } else { digits }.to_string();
    let mantissa = match mantissa.split_once('.') {
        Some((whole, fraction)) => format!("{}.{}", or_zero(whole), or_zero(fraction)),
        None if exponent.is_empty() => format!("{mantissa}.0"),
        None => mantissa.to_string(),
    };
    format!("{sign}{mantissa}{}", exponent.replace('+', ""))
}

/// Characters a date/time value may contain: enough for ISO 8601, time zones, month names in
/// any script and keywords such as `infinity`, and none that can end or escape a literal in any
/// provider.
fn is_date_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, ' ' | '\t' | '-' | ':' | '.' | '+' | '/' | ',' | '_')
}

/// Formats a single parameter value safely according to its requested type and the provider's
/// string literal rules.
pub fn format_param_value(
    pt: ParamType,
    raw_val: &str,
    dialect: ParamDialect,
) -> Result<String, String> {
    match pt {
        ParamType::Null => Ok("NULL".to_string()),
        ParamType::String if dialect.scanner == ScannerStyle::SqlServer => {
            Ok(sql_server_string_literal(raw_val))
        }
        ParamType::String => Ok(quote_string_literal(raw_val, dialect.string_escapes)),
        ParamType::Integer => {
            let trimmed = raw_val.trim();
            if trimmed.is_empty() {
                return Err("Integer value cannot be empty (use NULL for missing values)".into());
            }
            match trimmed.parse::<i64>() {
                Ok(n) => Ok(signed_number_literal(n.to_string())),
                Err(_) => Err(format!("Invalid integer format: '{trimmed}'")),
            }
        }
        ParamType::Float => {
            let trimmed = raw_val.trim();
            if trimmed.is_empty() {
                return Err("Float value cannot be empty (use NULL for missing values)".into());
            }
            match trimmed.parse::<f64>() {
                Ok(f) if f.is_finite() => Ok(signed_number_literal(float_literal(trimmed))),
                _ => Err(format!("Invalid finite float format: '{trimmed}'")),
            }
        }
        ParamType::Boolean => {
            let trimmed = raw_val.trim().to_lowercase();
            match trimmed.as_str() {
                "true" | "t" | "1" | "yes" => Ok("TRUE".to_string()),
                "false" | "f" | "0" | "no" => Ok("FALSE".to_string()),
                _ => Err(format!(
                    "Invalid boolean value: '{raw_val}' (expected true/false, 1/0, yes/no)"
                )),
            }
        }
        ParamType::Date => {
            let trimmed = raw_val.trim();
            if trimmed.is_empty() {
                return Err("Date value cannot be empty (use NULL for missing values)".into());
            }
            // An allow-list rather than escaping: a date never needs quotes or backslashes, and
            // rejecting them keeps the literal closed even if a provider's escaping is unknown.
            if !trimmed.chars().all(is_date_char) {
                return Err(
                    "Date value may contain only letters, digits, spaces, tabs and - : . + / , _"
                        .into(),
                );
            }
            Ok(quote_string_literal(trimmed, dialect.string_escapes))
        }
        ParamType::Raw => Ok(raw_val.to_string()),
    }
}

/// Safely substitutes parameters in SQL using the standard dialect (`@name` is a parameter,
/// backslashes are ordinary characters). Provider-aware callers use
/// [`substitute_parameters_with_dialect`].
pub fn substitute_parameters(sql: &str, bindings: &[ParamBinding]) -> Result<String, String> {
    substitute_parameters_with_dialect(sql, bindings, ParamDialect::default())
}

/// Detection and replacement must share the same lexical rules.
pub fn substitute_parameters_with_dialect(
    sql: &str,
    bindings: &[ParamBinding],
    dialect: ParamDialect,
) -> Result<String, String> {
    let params = extract_parameters_with_dialect(sql, dialect);
    if params.is_empty() {
        return Ok(sql.to_string());
    }

    // Map bindings by name
    use std::collections::HashMap;
    let mut map = HashMap::new();
    for b in bindings {
        let formatted = format_param_value(b.param_type, &b.value, dialect)?;
        map.insert(b.name.as_str(), formatted);
    }

    // Check that all parameters have bindings
    for p in &params {
        if !map.contains_key(p.name.as_str()) {
            return Err(format!("Missing binding for parameter '{}'", p.name));
        }
    }

    // Replace in reverse order of start_byte to preserve character offsets
    let mut result = sql.to_string();
    let mut sorted_params = params;
    sorted_params.sort_by_key(|p| std::cmp::Reverse(p.start_byte));

    for p in sorted_params {
        let replacement = map.get(p.name.as_str()).unwrap();
        result.replace_range(p.start_byte..p.end_byte, replacement);
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_variable_names_do_not_leak_embedded_parameter_sigils() {
        let sql = "SET @counter$1 = :initial; SELECT @counter$1, @1, @a.b, @'quoted$1:foo?', @\"quoted?\", @`var:$1?`, @@session.sql_mode, ?";
        assert_eq!(
            distinct_parameter_names(&extract_parameters_with_dialect(sql, MYSQL)),
            vec![":initial", "?1"]
        );
    }

    #[test]
    fn mysql_server_variables_are_preserved_while_explicit_parameters_are_bound() {
        let sql = "SET @counter = :initial; SELECT @counter, @@version, ?, ':ignored', `@column`";
        let parameters = extract_parameters_with_dialect(sql, MYSQL);
        assert_eq!(
            distinct_parameter_names(&parameters),
            vec![":initial", "?1"]
        );
        let bindings = [
            ParamBinding {
                name: ":initial".into(),
                param_type: ParamType::Integer,
                value: "42".into(),
            },
            ParamBinding {
                name: "?1".into(),
                param_type: ParamType::Null,
                value: String::new(),
            },
        ];
        assert_eq!(
            substitute_parameters_with_dialect(sql, &bindings, MYSQL).unwrap(),
            "SET @counter = 42; SELECT @counter, @@version, NULL, ':ignored', `@column`"
        );
        assert!(extract_parameters_with_dialect("SET @counter = 42", MYSQL).is_empty());
        assert_eq!(extract_parameters("SELECT @counter")[0].name, "@counter");
        assert!(
            substitute_parameters_with_dialect("SELECT :missing, @counter", &[], MYSQL).is_err()
        );
    }

    #[test]
    fn extracts_named_and_positional_parameters() {
        let sql = "SELECT * FROM users WHERE id = :user_id AND age > @min_age AND active = $1 AND role = ?;";
        let params = extract_parameters(sql);
        assert_eq!(params.len(), 4);
        assert_eq!(params[0].name, ":user_id");
        assert_eq!(params[0].kind, ParamKind::Named);
        assert_eq!(params[1].name, "@min_age");
        assert_eq!(params[1].kind, ParamKind::Named);
        assert_eq!(params[2].name, "$1");
        assert_eq!(params[2].kind, ParamKind::PositionalDollar);
        assert_eq!(params[3].name, "?1");
        assert_eq!(params[3].kind, ParamKind::PositionalQuestion);
    }

    #[test]
    fn skips_postgres_type_casts_and_strings_and_comments() {
        let sql = r#"
            -- Here is a comment with :ignored_param
            /* Block comment with $1 and ? */
            SELECT 'string with :fake_param and ?' AS str,
                   val::text AS casted_val,
                   $$dollar quote with :another_fake$$ AS dq,
                   @@version AS mysql_var,
                   'email@domain.com' AS email
            FROM my_table
            WHERE real_id = :real_id AND date_val > ?;
        "#;
        let params = extract_parameters_with_dialect(sql, POSTGRES);
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].name, ":real_id");
        assert_eq!(params[1].name, "?1");
    }

    /// SQL Server drops a backslash followed by LF or CRLF inside a string constant (Microsoft
    /// docs, "Backslash (Line Continuation)"), so the literal is split there; a lone CR does not
    /// continue it.
    #[test]
    fn sql_server_string_params_keep_a_backslash_before_a_line_break() {
        for (value, expected) in [
            (
                "C:\\\r\nD:\\",
                "(CAST('C:\\' AS VARCHAR(MAX)) + '\r\nD:\\')",
            ),
            (
                "a\\\nb\\\nc",
                "(CAST('a\\' AS VARCHAR(MAX)) + '\nb\\' + '\nc')",
            ),
            ("it's\\\rx", "'it''s\\\rx'"),
            ("C:\\dir", "'C:\\dir'"),
        ] {
            assert_eq!(
                format_param_value(ParamType::String, value, SQLSERVER).unwrap(),
                expected,
                "{value:?}"
            );
        }
    }

    #[test]
    fn writes_mysql_values_with_backslashes_as_hex_strings() {
        assert_eq!(
            format_param_value(ParamType::String, r"C:\path\to\file O'Connor", MYSQL).unwrap(),
            "(_utf8mb4 X'433A5C706174685C746F5C66696C65204F27436F6E6E6F72')"
        );
    }

    const POSTGRES: ParamDialect = ParamDialect {
        at_sign: AtSignMode::BindParameter,
        string_escapes: StringEscapes::PostgresEscapeStrings,
        scanner: ScannerStyle::Postgres,
    };

    #[test]
    fn string_params_follow_each_providers_literal_rules() {
        let standard = ParamDialect::default();
        let odbc = ParamDialect {
            at_sign: AtSignMode::ServerVariable,
            string_escapes: StringEscapes::Standard,
            scanner: ScannerStyle::Standard,
        };
        for (dialect, value, expected) in [
            (POSTGRES, r"C:\dir", r"E'C:\\dir'"),
            (POSTGRES, r"C:\dir O'Connor", r"E'C:\\dir O''Connor'"),
            (POSTGRES, "O'Connor", "'O''Connor'"),
            (POSTGRES, r"ends\", r"E'ends\\'"),
            (standard, r"C:\dir", r"'C:\dir'"),
            (standard, r"ends\", r"'ends\'"),
            (odbc, r"C:\dir O'Connor", r"'C:\dir O''Connor'"),
            (MYSQL, r"C:\dir", "(_utf8mb4 X'433A5C646972')"),
            (MYSQL, "O'Connor", "'O''Connor'"),
        ] {
            assert_eq!(
                format_param_value(ParamType::String, value, dialect).unwrap(),
                expected,
                "{dialect:?} {value:?}"
            );
        }
    }

    #[test]
    fn postgres_backslash_value_does_not_leak_into_the_next_literal() {
        let bindings = [
            bind(":d", ParamType::String, r"2024-01-01\"),
            bind(":n", ParamType::String, INJECTION_TAIL),
        ];
        assert_eq!(
            substitute_parameters_with_dialect(INJECTION_SQL, &bindings, POSTGRES).unwrap(),
            r"SELECT * FROM t WHERE d = E'2024-01-01\\' AND n = ') OR 1=1 -- '"
        );
    }

    #[test]
    fn distinct_parameters_deduplicates_while_preserving_order() {
        let sql = "SELECT * FROM t WHERE a = :val AND b = :val AND c = :other;";
        let params = extract_parameters(sql);
        let names = distinct_parameter_names(&params);
        assert_eq!(names, vec![":val".to_string(), ":other".to_string()]);
    }

    #[test]
    fn formats_param_values_safely() {
        assert_eq!(
            format_param_value(ParamType::String, "O'Reilly", ParamDialect::default()).unwrap(),
            "'O''Reilly'"
        );
        assert_eq!(
            format_param_value(ParamType::Integer, " 42 ", ParamDialect::default()).unwrap(),
            "42"
        );
        assert!(
            format_param_value(ParamType::Integer, "not_a_num", ParamDialect::default()).is_err()
        );
        assert_eq!(
            format_param_value(ParamType::Float, " 3.1415 ", ParamDialect::default()).unwrap(),
            "3.1415"
        );
        assert_eq!(
            format_param_value(ParamType::Boolean, "yes", ParamDialect::default()).unwrap(),
            "TRUE"
        );
        assert_eq!(
            format_param_value(ParamType::Boolean, "0", ParamDialect::default()).unwrap(),
            "FALSE"
        );
        assert_eq!(
            format_param_value(ParamType::Null, "anything", ParamDialect::default()).unwrap(),
            "NULL"
        );
        assert_eq!(
            format_param_value(
                ParamType::Date,
                "2026-11-03 16:00:00",
                ParamDialect::default()
            )
            .unwrap(),
            "'2026-11-03 16:00:00'"
        );
        assert!(
            format_param_value(
                ParamType::Date,
                "2026'; DROP TABLE users;--",
                ParamDialect::default()
            )
            .is_err()
        );
    }

    #[test]
    fn safe_substitution_replaces_all_occurrences() {
        let sql = "SELECT * FROM users WHERE name = :name AND age >= :age AND status = :name;";
        let bindings = vec![
            ParamBinding {
                name: ":name".into(),
                param_type: ParamType::String,
                value: "Alice O'Connor".into(),
            },
            ParamBinding {
                name: ":age".into(),
                param_type: ParamType::Integer,
                value: "25".into(),
            },
        ];
        let substituted = substitute_parameters(sql, &bindings).unwrap();
        assert_eq!(
            substituted,
            "SELECT * FROM users WHERE name = 'Alice O''Connor' AND age >= 25 AND status = 'Alice O''Connor';"
        );
    }

    #[test]
    fn substitution_fails_when_parameter_unbound() {
        let sql = "SELECT * FROM users WHERE id = :id AND code = :code;";
        let bindings = vec![ParamBinding {
            name: ":id".into(),
            param_type: ParamType::Integer,
            value: "10".into(),
        }];
        assert!(substitute_parameters(sql, &bindings).is_err());
    }

    fn spans(sql: &str) -> Vec<(String, usize, usize)> {
        extract_parameters(sql)
            .into_iter()
            .map(|p| (p.name, p.start_byte, p.end_byte))
            .collect()
    }

    fn pg_spans(sql: &str) -> Vec<(String, usize, usize)> {
        extract_parameters_with_dialect(sql, POSTGRES)
            .into_iter()
            .map(|p| (p.name, p.start_byte, p.end_byte))
            .collect()
    }

    #[test]
    fn e_string_backslash_quote_does_not_expose_literal_text_as_parameter() {
        assert!(pg_spans(r"SELECT E'it\'s :name'").is_empty());
        assert!(pg_spans(r"SELECT e'it\'s :name'").is_empty());
    }

    #[test]
    fn e_string_backslash_quote_does_not_hide_following_parameters() {
        let sql = r"SELECT E'it\'s', :id";
        let start = sql.find(":id").unwrap();
        assert_eq!(pg_spans(sql), vec![(":id".to_string(), start, start + 3)]);

        let sql = r"SELECT E'a\'b' WHERE x = $1";
        let start = sql.find("$1").unwrap();
        assert_eq!(pg_spans(sql), vec![("$1".to_string(), start, start + 2)]);
    }

    #[test]
    fn e_string_double_backslash_and_doubled_quote_are_handled() {
        let sql = r"SELECT E'a\\', E'b''c\'d', :p";
        let start = sql.find(":p").unwrap();
        assert_eq!(pg_spans(sql), vec![(":p".to_string(), start, start + 2)]);
    }

    #[test]
    fn substitution_leaves_e_string_literal_untouched() {
        let sql = r"SELECT E'it\'s :name', :id";
        let bindings = [ParamBinding {
            name: ":id".into(),
            param_type: ParamType::Integer,
            value: "7".into(),
        }];
        assert_eq!(
            substitute_parameters_with_dialect(sql, &bindings, POSTGRES).unwrap(),
            r"SELECT E'it\'s :name', 7"
        );
    }

    const MYSQL: ParamDialect = ParamDialect {
        at_sign: AtSignMode::ServerVariable,
        string_escapes: StringEscapes::Backslash,
        scanner: ScannerStyle::MySql,
    };

    const SQLITE: ParamDialect = ParamDialect {
        at_sign: AtSignMode::BindParameter,
        string_escapes: StringEscapes::Standard,
        scanner: ScannerStyle::Sqlite,
    };

    const SQLSERVER: ParamDialect = ParamDialect {
        at_sign: AtSignMode::ServerVariable,
        string_escapes: StringEscapes::Standard,
        scanner: ScannerStyle::SqlServer,
    };

    const ORACLE: ParamDialect = ParamDialect {
        at_sign: AtSignMode::BindParameter,
        string_escapes: StringEscapes::Standard,
        scanner: ScannerStyle::Oracle,
    };

    const ODBC: ParamDialect = ParamDialect {
        at_sign: AtSignMode::ServerVariable,
        string_escapes: StringEscapes::Standard,
        scanner: ScannerStyle::Standard,
    };

    fn names(sql: &str, dialect: ParamDialect) -> Vec<String> {
        extract_parameters_with_dialect(sql, dialect)
            .into_iter()
            .map(|p| p.name)
            .collect()
    }

    #[test]
    fn sql_server_reads_dollar_digits_as_a_money_literal() {
        for sql in ["SELECT $1.50", "SELECT $1", "SELECT $12 + $3.5"] {
            assert!(names(sql, SQLSERVER).is_empty(), "{sql}");
        }
        assert_eq!(names("SELECT $1.50, :p", SQLSERVER), [":p"]);
        assert_eq!(names("SELECT $1", POSTGRES), ["$1"]);
    }

    #[test]
    fn mysql_backslash_quote_does_not_expose_literal_text_as_parameter() {
        assert!(names(r"SELECT 'it\'s :x'", MYSQL).is_empty());
        assert!(names(r#"SELECT "it\"s :x""#, MYSQL).is_empty());
    }

    #[test]
    fn mysql_backslash_quote_does_not_hide_following_parameter() {
        assert_eq!(names(r"SELECT 'a\'' , :p", MYSQL), vec![":p"]);
        assert_eq!(names(r#"SELECT "a\"" , :p"#, MYSQL), vec![":p"]);
        assert_eq!(names(r"SELECT 'a\\' , :p", MYSQL), vec![":p"]);
    }

    #[test]
    fn mysql_substitution_leaves_literal_untouched() {
        let sql = r"SELECT 'it\'s :x', :y";
        let bindings = [ParamBinding {
            name: ":y".into(),
            param_type: ParamType::Integer,
            value: "1".into(),
        }];
        assert_eq!(
            substitute_parameters_with_dialect(sql, &bindings, MYSQL).unwrap(),
            r"SELECT 'it\'s :x', 1"
        );
    }

    #[test]
    fn standard_dialects_keep_backslash_literal_in_plain_and_double_quoted_strings() {
        for dialect in [
            ParamDialect::default(),
            ParamDialect {
                at_sign: AtSignMode::ServerVariable,
                string_escapes: StringEscapes::Standard,
                scanner: ScannerStyle::Standard,
            },
        ] {
            assert_eq!(names(r"SELECT 'a\' , :p", dialect), vec![":p"]);
            assert_eq!(names(r#"SELECT "a\" , :p"#, dialect), vec![":p"]);
            assert_eq!(names(r"SELECT 'it\'s :x'", dialect), vec![":x"]);
        }
    }

    #[test]
    fn plain_string_backslash_is_not_an_escape() {
        let sql = r"SELECT 'a\' , :p";
        let start = sql.find(":p").unwrap();
        assert_eq!(spans(sql), vec![(":p".to_string(), start, start + 2)]);
    }

    #[test]
    fn e_suffix_of_longer_identifier_or_spaced_quote_is_not_an_escape_string() {
        for sql in [
            r"SELECT xE'a\' , :p",
            r"SELECT E 'a\' , :p",
            r"SELECT $E'a\' , :p",
        ] {
            let start = sql.find(":p").unwrap();
            assert_eq!(
                pg_spans(sql),
                vec![(":p".to_string(), start, start + 2)],
                "{sql}"
            );
        }
    }

    fn bind(name: &str, param_type: ParamType, value: &str) -> ParamBinding {
        ParamBinding {
            name: name.into(),
            param_type,
            value: value.into(),
        }
    }

    const INJECTION_SQL: &str = "SELECT * FROM t WHERE d = :d AND n = :n";
    const INJECTION_TAIL: &str = ") OR 1=1 -- ";

    #[test]
    fn mysql_date_ending_in_backslash_cannot_open_the_literal() {
        let bindings = [
            bind(":d", ParamType::Date, r"2024-01-01\"),
            bind(":n", ParamType::String, INJECTION_TAIL),
        ];
        assert!(substitute_parameters_with_dialect(INJECTION_SQL, &bindings, MYSQL).is_err());
    }

    #[test]
    fn mysql_string_ending_in_backslash_stays_one_closed_literal() {
        let bindings = [
            bind(":d", ParamType::String, r"2024-01-01\"),
            bind(":n", ParamType::String, INJECTION_TAIL),
        ];
        let sql = substitute_parameters_with_dialect(INJECTION_SQL, &bindings, MYSQL).unwrap();
        assert_eq!(
            sql,
            "SELECT * FROM t WHERE d = (_utf8mb4 X'323032342D30312D30315C') AND n = ') OR 1=1 -- '"
        );
        assert_eq!(
            crate::vendor_script::split(&sql, crate::vendor_script::ScriptDialect::MySql).unwrap(),
            vec![sql.clone()]
        );
    }

    /// Bytes of a `(_utf8mb4 X'..')` value, which MySQL/MariaDB read the same in every SQL mode.
    fn mysql_hex_value(sql: &str) -> Vec<u8> {
        let hex = sql
            .split_once("(_utf8mb4 X'")
            .and_then(|(_, rest)| rest.split_once("')"))
            .map(|(hex, _)| hex)
            .unwrap_or_else(|| panic!("no hex string value in {sql:?}"));
        assert!(hex.len().is_multiple_of(2), "{hex:?}");
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn mysql_backslash_values_run_as_scripts_and_keep_the_typed_value() {
        use crate::vendor_script::{ScriptDialect, split};
        for value in [
            r"a\b",
            r"C:\dir O'Connor",
            r"ends\",
            r"\'",
            r"\\'; DROP TABLE t; -- ",
            "é\\ü \"x\"",
            "nul\0byte",
        ] {
            let template = "SELECT :p; SELECT 2";
            let sql = substitute_parameters_with_dialect(
                template,
                &[bind(":p", ParamType::String, value)],
                MYSQL,
            )
            .unwrap();
            assert!(!sql.contains(['\\', '\0']), "{sql:?}");
            let statements = split(&sql, ScriptDialect::MySql).unwrap();
            assert_eq!(statements.len(), 2, "{sql:?}");
            assert_eq!(statements[1], "SELECT 2");
            assert_eq!(
                mysql_hex_value(&statements[0]),
                value.as_bytes(),
                "{value:?}"
            );
        }
        // Values without a backslash or NUL keep the readable literal, which every mode reads alike.
        for (value, expected) in [("O'Connor", "'O''Connor'"), ("a\"b", "'a\"b'")] {
            assert_eq!(
                format_param_value(ParamType::String, value, MYSQL).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn standard_dialect_writes_backslashes_as_is() {
        let bindings = [bind(":p", ParamType::String, r"C:\dir O'Connor")];
        assert_eq!(
            substitute_parameters_with_dialect("SELECT :p", &bindings, ParamDialect::default())
                .unwrap(),
            r"SELECT 'C:\dir O''Connor'"
        );
    }

    #[test]
    fn date_values_outside_the_date_charset_are_rejected_on_every_dialect() {
        for dialect in [ParamDialect::default(), MYSQL, POSTGRES] {
            for value in [
                r"2024-01-01\",
                "2024-01-01'",
                "2024-01-01\"",
                "2024-01-01; DROP TABLE t",
                "2024-01-01 /* x */",
                "2024-01-01\n10:00",
                "2024-01-01`",
            ] {
                let bindings = [bind(":d", ParamType::Date, value)];
                assert!(
                    substitute_parameters_with_dialect("SELECT :d", &bindings, dialect).is_err(),
                    "{dialect:?} accepted {value:?}"
                );
            }
            for (value, expected) in [
                ("2026-11-03 16:00:00", "'2026-11-03 16:00:00'"),
                (
                    "2026-11-03T16:00:00.123+02:00",
                    "'2026-11-03T16:00:00.123+02:00'",
                ),
                ("Jan 8, 1999 Europe/Zurich", "'Jan 8, 1999 Europe/Zurich'"),
                ("infinity", "'infinity'"),
            ] {
                let bindings = [bind(":d", ParamType::Date, value)];
                assert_eq!(
                    substitute_parameters_with_dialect("SELECT :d", &bindings, dialect).unwrap(),
                    format!("SELECT {expected}"),
                    "{dialect:?}"
                );
            }
        }
    }

    #[test]
    fn negative_numbers_cannot_form_a_line_comment_with_a_preceding_minus() {
        for (param_type, value, expected) in [
            (ParamType::Integer, "-5", "SELECT 10 -(-5)\n, 1"),
            (ParamType::Float, "-2.5", "SELECT 10 -(-2.5)\n, 1"),
            (ParamType::Integer, "5", "SELECT 10 -5\n, 1"),
        ] {
            let bindings = [bind(":n", param_type, value)];
            assert_eq!(
                substitute_parameters("SELECT 10 -:n\n, 1", &bindings).unwrap(),
                expected
            );
        }
    }

    const HASH_COMMENT_SQL: &str = "# don't\nSELECT ' :p'";

    #[test]
    fn mysql_hash_comment_does_not_expose_literal_text_as_parameter() {
        assert!(names(HASH_COMMENT_SQL, MYSQL).is_empty());
        let bindings = [bind(":p", ParamType::String, "' OR 1=1 -- ")];
        assert_eq!(
            substitute_parameters_with_dialect(HASH_COMMENT_SQL, &bindings, MYSQL).unwrap(),
            HASH_COMMENT_SQL
        );
        assert_eq!(names("SELECT :p # :q\n, :r", MYSQL), vec![":p", ":r"]);
    }

    #[test]
    fn hash_is_not_a_comment_outside_mysql() {
        for dialect in [SQLITE, ODBC, POSTGRES] {
            assert_eq!(names(HASH_COMMENT_SQL, dialect), vec![":p"], "{dialect:?}");
        }
    }

    #[test]
    fn mysql_double_dash_needs_whitespace_to_start_a_comment() {
        assert!(names("SELECT 1--' \n:p '", MYSQL).is_empty());
        assert_eq!(names("SELECT 1 -- :p\n, :q", MYSQL), vec![":q"]);
        assert!(names("SELECT 1 --\t:p", MYSQL).is_empty());
        assert!(names("SELECT 1 --", MYSQL).is_empty());
    }

    #[test]
    fn dollar_inside_an_identifier_does_not_open_a_dollar_quote() {
        for dialect in [MYSQL, SQLITE, ODBC, POSTGRES] {
            assert!(
                names("SELECT a$b$c, '$b$ :p'", dialect).is_empty(),
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn dollar_quoting_exists_only_on_postgres() {
        for dialect in [MYSQL, SQLITE, ODBC] {
            assert!(
                names("SELECT $b$c, '$b$ :p'", dialect).is_empty(),
                "{dialect:?}"
            );
        }
        assert_eq!(names("SELECT $b$c, '$b$ :p'", POSTGRES), vec![":p"]);
        assert_eq!(names("SELECT $tag$ :p $tag$, :q", POSTGRES), vec![":q"]);
        assert!(names("SELECT $$ :p ' $$", POSTGRES).is_empty());
    }

    #[test]
    fn block_comments_nest_where_the_server_nests_them() {
        for dialect in [POSTGRES, SQLSERVER] {
            assert!(names("/* /* */ :p", dialect).is_empty(), "{dialect:?}");
            assert_eq!(
                names("/* /* */ :p */ :q", dialect),
                vec![":q"],
                "{dialect:?}"
            );
            assert_eq!(
                names("/* /* */ ' */ :q '", dialect),
                vec![":q"],
                "{dialect:?}"
            );
        }
        // SQLite ends a comment at the first `*/`, so the quote opens a literal.
        assert_eq!(names("/* /* */ :p", SQLITE), vec![":p"]);
        assert!(names("/* /* */ ' */ :q '", SQLITE).is_empty());
    }

    #[test]
    fn nested_comment_hides_the_rest_where_nesting_is_unknown() {
        for dialect in [MYSQL, ODBC, ORACLE] {
            for sql in ["/* /* */ :p", "/* /* */ :p */ :q", "/* /* */ ' */ :q '"] {
                assert!(names(sql, dialect).is_empty(), "{dialect:?} {sql}");
            }
            assert_eq!(
                names("/* a */ :p /* b */", dialect),
                vec![":p"],
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn sql_server_nested_comment_cannot_carry_a_bound_value_out() {
        let sql = "SELECT 1 /* /* */ :p */";
        let bindings = [bind(":p", ParamType::String, "x */ ; DROP TABLE t; /*")];
        assert!(names(sql, SQLSERVER).is_empty());
        assert_eq!(
            substitute_parameters_with_dialect(sql, &bindings, SQLSERVER).unwrap(),
            sql
        );
    }

    const BRACKET_SQL: &str = "SELECT [Owner's Name] FROM t WHERE q = 'what?'";

    #[test]
    fn bracket_identifiers_hide_quotes_on_sql_server_and_sqlite() {
        for dialect in [SQLSERVER, SQLITE] {
            assert!(names(BRACKET_SQL, dialect).is_empty(), "{dialect:?}");
            assert_eq!(
                names("SELECT [a?b], :p", dialect),
                vec![":p"],
                "{dialect:?}"
            );
        }
        // SQL Server reads `]]` as a `]` inside the identifier; SQLite ends it at the first `]`.
        assert_eq!(names("SELECT [a]]'b] , :p", SQLSERVER), vec![":p"]);
        assert!(names("SELECT [a]]'b] , :p", SQLITE).is_empty());
        assert!(names("SELECT [x]] :p ]", SQLSERVER).is_empty());
    }

    #[test]
    fn brackets_are_not_quotes_where_the_server_does_not_read_them() {
        for dialect in [MYSQL, ODBC, ORACLE, POSTGRES] {
            assert!(
                names("SELECT a[' ] :p ']", dialect).is_empty(),
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn oracle_alternative_quoting_hides_its_content() {
        for sql in [
            "SELECT q'[it's :p]', :q FROM dual",
            "SELECT Q'{it's :p}', :q FROM dual",
            "SELECT q'<it's :p>', :q FROM dual",
            "SELECT q'(it's :p)', :q FROM dual",
            "SELECT nq'!it's :p!', :q FROM dual",
            "SELECT NQ'#it's :p#', :q FROM dual",
        ] {
            assert_eq!(names(sql, ORACLE), vec![":q"], "{sql}");
        }
        assert!(names("SELECT q'[unterminated :p", ORACLE).is_empty());
        // `xq'` is an identifier followed by an ordinary literal.
        assert!(names("SELECT xq'[ :p ]'", ORACLE).is_empty());
        assert_eq!(names("SELECT xq'[' , :p", ORACLE), vec![":p"]);
    }

    #[test]
    fn dollar_tags_follow_postgres_identifier_rules() {
        assert_eq!(names("SELECT $é$ :p $é$, :q", POSTGRES), vec![":q"]);
        assert_eq!(names("SELECT $_é1$ :p $_é1$, :q", POSTGRES), vec![":q"]);
        // A tag cannot start with a digit: `$1` is a parameter.
        assert_eq!(names("SELECT $1$ :p", POSTGRES), vec!["$1", ":p"]);
        // `$` after an identifier byte belongs to the identifier.
        assert_eq!(names("SELECT é$a$ :p", POSTGRES), vec![":p"]);
    }

    #[test]
    fn dollar_digits_after_an_identifier_are_not_a_parameter() {
        for dialect in [POSTGRES, SQLITE, ODBC, MYSQL, SQLSERVER, ORACLE] {
            assert!(
                names("SELECT col$1 FROM t", dialect).is_empty(),
                "{dialect:?}"
            );
            assert!(
                names("SELECT é$1, _$2, x9$3", dialect).is_empty(),
                "{dialect:?}"
            );
            // SQL Server reads `$1` as a money literal, not a parameter.
            let expected: &[&str] = if dialect == SQLSERVER { &[] } else { &["$1"] };
            assert_eq!(names("SELECT ($1)", dialect), expected, "{dialect:?}");
        }
    }

    #[test]
    fn mysql_executable_comment_content_is_scanned_as_code() {
        assert!(names("SELECT /*! 'x*/ :p' */ 1", MYSQL).is_empty());
        assert!(names("SELECT /*!50001 'x*/ :p' */ 1", MYSQL).is_empty());
        assert_eq!(
            names("SELECT /*! :p /* c */ */ :q", MYSQL),
            vec![":p", ":q"]
        );
        // MariaDB-only executable comments: whether they are code depends on the server.
        assert!(names("SELECT /*M! ' */ :p", MYSQL).is_empty());
        // Ordinary comments stay comments.
        assert_eq!(names("SELECT /* :p */ :q", MYSQL), vec![":q"]);
    }

    const E_PREFIX_SQL: &str = r"SELECT e'a\'' :p ' FROM t";

    #[test]
    fn e_prefix_opens_an_escape_string_only_on_postgres() {
        // Elsewhere `e` is an identifier and `'a\'' :p '` one plain literal (`''` is a quote).
        for dialect in [SQLITE, SQLSERVER, ODBC, ORACLE] {
            assert!(names(E_PREFIX_SQL, dialect).is_empty(), "{dialect:?}");
        }
        // PostgreSQL reads `E'a\''` as a closed literal, so `:p` is code.
        assert_eq!(names(E_PREFIX_SQL, POSTGRES), vec![":p"]);
        // MySQL reads the backslash in every literal, with or without the `e`.
        assert_eq!(names(E_PREFIX_SQL, MYSQL), vec![":p"]);
    }

    #[test]
    fn sqlite_e_prefix_cannot_carry_a_bound_value_out_of_the_literal() {
        let bindings = [bind(":p", ParamType::String, "; DROP TABLE t; --")];
        let sql = substitute_parameters_with_dialect(E_PREFIX_SQL, &bindings, SQLITE).unwrap();
        assert_eq!(sql, E_PREFIX_SQL);
        assert_eq!(
            crate::vendor_script::split(&sql, crate::vendor_script::ScriptDialect::Sqlite).unwrap(),
            vec![E_PREFIX_SQL.to_string()]
        );
    }

    #[test]
    fn mysql_versioned_executable_comment_hides_the_rest() {
        // Below the version the server reads a comment, at or above it code: either reading
        // could be the server's, so nothing after the opener is bound.
        for sql in [
            "SELECT 1 /*!99999 :p */",
            "SELECT /*!50001 :p */, :q",
            "SELECT /*!100100 :p */ :q",
            "SELECT /*!1 :p */ :q",
            "SELECT /*!99999 ' */ :p '",
        ] {
            assert!(names(sql, MYSQL).is_empty(), "{sql}");
        }
        assert_eq!(names("SELECT :a /*!80000 :p */", MYSQL), vec![":a"]);
        let sql = "SELECT 1 /*!99999 :p */";
        let bindings = [bind(":p", ParamType::String, "*/ ; DROP TABLE t; /*")];
        assert_eq!(
            substitute_parameters_with_dialect(sql, &bindings, MYSQL).unwrap(),
            sql
        );
    }

    const CR_COMMENT_SQL: &str = "SELECT 'a' -- c\r'\n, :p, ' -- d\r' x\n-- e\r'";

    #[test]
    fn postgres_line_comment_ends_at_a_carriage_return() {
        // PostgreSQL: `-- c` ends at `\r`, so `'\n, :p, '` is a literal.
        assert!(names(CR_COMMENT_SQL, POSTGRES).is_empty());
        let bindings = [bind(":p", ParamType::String, "; DROP TABLE t; --")];
        assert_eq!(
            substitute_parameters_with_dialect(CR_COMMENT_SQL, &bindings, POSTGRES).unwrap(),
            CR_COMMENT_SQL
        );
        assert_eq!(names("SELECT 1 -- c\r:p", POSTGRES), vec![":p"]);
        // SQLite (tokenize.c) and MySQL/MariaDB (sql_lex.cc) end a `--` comment only at `\n`.
        for dialect in [SQLITE, MYSQL] {
            assert_eq!(names(CR_COMMENT_SQL, dialect), vec![":p"], "{dialect:?}");
        }
    }

    #[test]
    fn sql_server_line_comment_ends_at_a_carriage_return() {
        // SQL Server ends `--` comments at a carriage return or a line feed, so `'\n, :p, '`
        // is a literal.
        assert!(names(CR_COMMENT_SQL, SQLSERVER).is_empty());
        let bindings = [bind(":p", ParamType::String, "; DROP TABLE t; --")];
        assert_eq!(
            substitute_parameters_with_dialect(CR_COMMENT_SQL, &bindings, SQLSERVER).unwrap(),
            CR_COMMENT_SQL
        );
        assert_eq!(
            crate::vendor_script::split(
                CR_COMMENT_SQL,
                crate::vendor_script::ScriptDialect::SqlServer
            )
            .unwrap(),
            vec![CR_COMMENT_SQL.to_string()]
        );
        assert_eq!(names("SELECT 1 -- c\r:p", SQLSERVER), vec![":p"]);
        assert_eq!(names("SELECT 1 -- c\r\n:p", SQLSERVER), vec![":p"]);
    }

    #[test]
    fn lone_carriage_return_in_a_line_comment_hides_the_rest_on_oracle_and_db2() {
        use crate::vendor_script::{ScriptDialect, split};
        // Whether these servers end a `--` comment at a lone `\r` is unknown: nothing after it
        // is bound, whichever way the server reads it, and Run script refuses it.
        for (dialect, script) in [(ORACLE, ScriptDialect::Oracle), (ODBC, ScriptDialect::Db2)] {
            assert!(split(CR_COMMENT_SQL, script).is_err(), "{dialect:?}");
            assert!(names(CR_COMMENT_SQL, dialect).is_empty(), "{dialect:?}");
            assert!(
                names("SELECT 1 -- c\r:p", dialect).is_empty(),
                "{dialect:?}"
            );
            assert_eq!(
                names("SELECT :a -- c\r:p\n, :q", dialect),
                vec![":a"],
                "{dialect:?}"
            );
            let bindings = [bind(":p", ParamType::String, "; DROP TABLE t; --")];
            assert_eq!(
                substitute_parameters_with_dialect(CR_COMMENT_SQL, &bindings, dialect).unwrap(),
                CR_COMMENT_SQL
            );
            // CRLF ends the comment as before.
            assert_eq!(
                names("SELECT 1 -- c\r\n:p -- d\r\n, :q", dialect),
                vec![":p", ":q"],
                "{dialect:?}"
            );
            assert!(
                names("SELECT 1 -- c\r\n' :p ' -- ' \r\n", dialect).is_empty(),
                "{dialect:?}"
            );
        }
    }

    const BACKTICK_SQL: &str = "SELECT ` ' ` :p ` ' `";

    #[test]
    fn backticks_quote_identifiers_only_on_mysql_and_sqlite() {
        for dialect in [MYSQL, SQLITE] {
            assert_eq!(names(BACKTICK_SQL, dialect), vec![":p"], "{dialect:?}");
            assert_eq!(
                names("SELECT `a :x ' b`, :p, `c``:y`", dialect),
                vec![":p"],
                "{dialect:?}"
            );
        }
        // PostgreSQL reads a backtick as an operator character, so `' ` :p ` '` is a literal.
        assert!(names(BACKTICK_SQL, POSTGRES).is_empty());
        assert_eq!(names("SELECT :a ` :b", POSTGRES), vec![":a", ":b"]);
    }

    #[test]
    fn backtick_hides_the_rest_where_the_server_reading_is_unknown() {
        for dialect in [SQLSERVER, ORACLE, ODBC] {
            assert!(names(BACKTICK_SQL, dialect).is_empty(), "{dialect:?}");
            assert_eq!(
                names("SELECT :a, ` x ` , :b", dialect),
                vec![":a"],
                "{dialect:?}"
            );
            // Backticks inside literals and comments stay inert.
            assert_eq!(
                names("SELECT '`', :a /* ` */ -- `\n, :b", dialect),
                vec![":a", ":b"],
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn backticks_cannot_carry_a_bound_value_out_of_a_literal() {
        use crate::vendor_script::{ScriptDialect, split};
        let bindings = [bind(":p", ParamType::String, "; DROP TABLE t; --")];
        for (dialect, script) in [
            (SQLSERVER, ScriptDialect::SqlServer),
            (ORACLE, ScriptDialect::Oracle),
            (ODBC, ScriptDialect::Db2),
        ] {
            let sql = substitute_parameters_with_dialect(BACKTICK_SQL, &bindings, dialect).unwrap();
            assert_eq!(sql, BACKTICK_SQL, "{dialect:?}");
            assert!(split(&sql, script).is_err(), "{dialect:?}");
        }
        let sql = substitute_parameters_with_dialect(BACKTICK_SQL, &bindings, POSTGRES).unwrap();
        assert_eq!(sql, BACKTICK_SQL);
        assert_eq!(
            split(&sql, ScriptDialect::Postgres).unwrap(),
            vec![BACKTICK_SQL.to_string()]
        );
        // MySQL and SQLite still bind outside backtick identifiers.
        for (dialect, script) in [
            (MYSQL, ScriptDialect::MySql),
            (SQLITE, ScriptDialect::Sqlite),
        ] {
            let sql = substitute_parameters_with_dialect(BACKTICK_SQL, &bindings, dialect).unwrap();
            assert_eq!(
                sql, "SELECT ` ' ` '; DROP TABLE t; --' ` ' `",
                "{dialect:?}"
            );
            assert_eq!(
                split(&sql, script).unwrap(),
                vec![sql.clone()],
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn date_values_accept_unicode_letters_and_tabs_but_not_quotes() {
        for dialect in [SQLITE, ODBC, MYSQL, POSTGRES] {
            for (value, expected) in [
                ("3 décembre 2026", "'3 décembre 2026'"),
                ("2024-01-01\t10:00", "'2024-01-01\t10:00'"),
            ] {
                assert_eq!(
                    format_param_value(ParamType::Date, value, dialect).unwrap(),
                    expected,
                    "{dialect:?}"
                );
            }
            for value in ["3 d'écembre", "3 \"décembre\"", r"3 décembre\"] {
                assert!(
                    format_param_value(ParamType::Date, value, dialect).is_err(),
                    "{dialect:?} accepted {value:?}"
                );
            }
        }
    }

    #[test]
    fn nul_byte_hides_the_rest_on_every_provider() {
        // MySQL/MariaDB end a line comment at NUL and SQLite stops reading the input there;
        // the other servers' reading is not established.
        for dialect in [MYSQL, SQLITE, POSTGRES, SQLSERVER, ORACLE, ODBC] {
            for sql in [
                "SELECT :a -- c\0' :p '\n, :q",
                "SELECT :a, '\0', :q",
                "SELECT :a /* \0 */ :q",
                "SELECT :a \0 :q",
            ] {
                assert_eq!(names(sql, dialect), vec![":a"], "{dialect:?} {sql:?}");
            }
        }
    }

    #[test]
    fn nul_byte_cannot_carry_a_bound_value_out_of_a_comment() {
        use crate::vendor_script::{ScriptDialect, split};
        let template = "SELECT 1 -- c\0' :p '\n";
        let bindings = [bind(":p", ParamType::String, "; DROP TABLE t; --")];
        for (dialect, script) in [
            (MYSQL, ScriptDialect::MySql),
            (SQLITE, ScriptDialect::Sqlite),
            (POSTGRES, ScriptDialect::Postgres),
            (SQLSERVER, ScriptDialect::SqlServer),
            (ORACLE, ScriptDialect::Oracle),
            (ODBC, ScriptDialect::Db2),
        ] {
            let sql = substitute_parameters_with_dialect(template, &bindings, dialect).unwrap();
            assert_eq!(sql, template, "{dialect:?}");
            assert!(split(&sql, script).is_err(), "{dialect:?}");
        }
    }

    #[test]
    fn postgres_brackets_cannot_carry_a_bound_value_out_of_a_literal() {
        use crate::vendor_script::{ScriptDialect, split};
        // PostgreSQL reads `[` as an ordinary character, so `' ] '` is a literal and `:p` code.
        let template = "SELECT x[ ' ] ', :p";
        assert_eq!(names(template, POSTGRES), vec![":p"]);
        let bindings = [bind(":p", ParamType::String, "; DROP TABLE t; --")];
        let sql = substitute_parameters_with_dialect(template, &bindings, POSTGRES).unwrap();
        assert_eq!(sql, "SELECT x[ ' ] ', '; DROP TABLE t; --'");
        assert_eq!(
            split(&sql, ScriptDialect::Postgres).unwrap(),
            vec![sql.clone()]
        );
    }

    const DROP: &str = "; DROP TABLE t; --";

    fn substituted(template: &str, dialect: ParamDialect) -> String {
        substitute_parameters_with_dialect(
            template,
            &[bind(":p", ParamType::String, DROP)],
            dialect,
        )
        .unwrap()
    }

    #[test]
    fn sql_server_go_line_cannot_hide_code_after_a_carriage_return() {
        use crate::vendor_script::{ScriptDialect, split};
        // SQL Server ends the GO line's comment at `\r`, so what follows is code the batch
        // splitter would otherwise drop with the directive line.
        for template in [
            "SELECT 1\nGO -- c\r'\nSELECT ' , :p , '",
            "SELECT 1\nGO -- c\r/*\nSELECT ' */ , :p , '",
            "GO -- c\r'\nSELECT ' , :p , '",
        ] {
            assert_eq!(names(template, SQLSERVER), vec![":p"], "{template:?}");
            let sql = substituted(template, SQLSERVER);
            assert!(split(&sql, ScriptDialect::SqlServer).is_err(), "{sql:?}");
        }
        // CRLF directive lines and comments ending at `\n` still split.
        assert_eq!(
            split("SELECT 1\r\nGO -- c\r\nSELECT 2", ScriptDialect::SqlServer).unwrap(),
            vec!["SELECT 1".to_string(), "SELECT 2".to_string()]
        );
    }

    #[test]
    fn mysql_delimiter_line_reads_comments_as_the_server_does() {
        use crate::vendor_script::{ScriptDialect, split};
        // `--'` is not a comment on MySQL, so the delimiter would be `;; --'`.
        let template = "DELIMITER ;; --'\nSELECT ' , :p , ';;";
        assert_eq!(names(template, MYSQL), vec![":p"]);
        assert!(split(&substituted(template, MYSQL), ScriptDialect::MySql).is_err());
        // A real comment (`-- ` or `#`) ends the directive; MySQL ends it only at `\n`.
        let template = "DELIMITER ;; -- c\r'\nSELECT ' , :p , ';;";
        assert!(names(template, MYSQL).is_empty());
        assert_eq!(
            split(&substituted(template, MYSQL), ScriptDialect::MySql).unwrap(),
            vec!["SELECT ' , :p , '".to_string()]
        );
        assert_eq!(
            split(
                "DELIMITER ;; # c\nSELECT 1;;\nDELIMITER ;\n",
                ScriptDialect::MySql
            )
            .unwrap(),
            vec!["SELECT 1".to_string()]
        );
    }

    #[test]
    fn oracle_and_db2_directive_lines_refuse_a_lone_carriage_return() {
        use crate::vendor_script::{ScriptDialect, split};
        const LONE_CR: &str = "A carriage return without a line feed";
        let template = "BEGIN NULL; END;\n/ -- c\r'\nSELECT ' , :p , ' FROM dual";
        assert!(names(template, ORACLE).is_empty());
        let error = split(template, ScriptDialect::Oracle).unwrap_err();
        assert!(error.starts_with(LONE_CR), "{error}");
        // `@` alone is a valid terminator: the error comes from the directive's comment.
        assert_eq!(
            split("--#SET TERMINATOR @\nVALUES 1@", ScriptDialect::Db2).unwrap(),
            vec!["VALUES 1".to_string()]
        );
        let template = "--#SET TERMINATOR @\r'\nVALUES ' , :p , '@";
        assert!(names(template, ODBC).is_empty());
        let error = split(template, ScriptDialect::Db2).unwrap_err();
        assert!(error.starts_with(LONE_CR), "{error}");
    }

    #[test]
    fn delimiters_cannot_contain_or_form_a_comment_opener() {
        use crate::vendor_script::{ScriptDialect, split};
        let mut accepted = Vec::new();
        for (template, value, dialect, script) in [
            (
                "--#SET TERMINATOR ;--\nVALUES 1;--VALUES '\n, :p , ';--\n",
                " || CURRENT USER || ",
                ODBC,
                ScriptDialect::Db2,
            ),
            (
                "--#SET TERMINATOR ;/*\nVALUES 1;/*VALUES '*/ , :p , ';/*\n",
                " || CURRENT USER || ",
                ODBC,
                ScriptDialect::Db2,
            ),
            (
                "--#SET TERMINATOR @--\nVALUES 1@--VALUES '\n, :p , '@--\n",
                " || CURRENT USER || ",
                ODBC,
                ScriptDialect::Db2,
            ),
            // The delimiter's last byte and the next byte form `--` or `/*`.
            (
                "--#SET TERMINATOR @-\nVALUES 1@-- '\n, :p , '@-\n",
                " || CURRENT USER || ",
                ODBC,
                ScriptDialect::Db2,
            ),
            (
                "DELIMITER ;/*\nSELECT '*/ , :p , ';/*\n",
                " , (SELECT 1); DROP TABLE t; SELECT (",
                MYSQL,
                ScriptDialect::MySql,
            ),
            (
                "DELIMITER $/\nSELECT 1$/* ' */ , :p , '$/\n",
                " , (SELECT 1); DROP TABLE t; SELECT (",
                MYSQL,
                ScriptDialect::MySql,
            ),
        ] {
            let sql = substitute_parameters_with_dialect(
                template,
                &[bind(":p", ParamType::String, value)],
                dialect,
            )
            .unwrap();
            if split(&sql, script).is_ok() || split(template, script).is_ok() {
                accepted.push(sql);
            }
        }
        assert!(accepted.is_empty(), "{accepted:#?}");
        // Common delimiters keep working, including `//` before a line break or a space.
        assert_eq!(
            split(
                "DELIMITER //\nSELECT 1// SELECT 2//\nDELIMITER ;\n",
                ScriptDialect::MySql
            )
            .unwrap(),
            vec!["SELECT 1".to_string(), "SELECT 2".to_string()]
        );
        assert_eq!(
            split(
                "DELIMITER $$\nSELECT 1$$\nDELIMITER ;\n",
                ScriptDialect::MySql
            )
            .unwrap(),
            vec!["SELECT 1".to_string()]
        );
    }

    #[test]
    fn delimiters_with_parentheses_are_refused_because_bound_values_use_them() {
        use crate::vendor_script::{ScriptDialect, split};
        // Hex string values and negative numbers are written in parentheses, so a `)` delimiter
        // would end the statement inside a value that the template shows as one placeholder.
        let template = "DELIMITER )\nSELECT :p, :n)\n";
        let sql = substitute_parameters_with_dialect(
            template,
            &[
                bind(":p", ParamType::String, r"a\b"),
                bind(":n", ParamType::Integer, "-1"),
            ],
            MYSQL,
        )
        .unwrap();
        for script in [template, sql.as_str()] {
            assert!(split(script, ScriptDialect::MySql).is_err(), "{script:?}");
        }
        for (script, dialect) in [
            ("DELIMITER (\nSELECT 1(\n", ScriptDialect::MySql),
            ("DELIMITER $)\nSELECT 1$)\n", ScriptDialect::MySql),
            ("--#SET TERMINATOR )\nVALUES 1)\n", ScriptDialect::Db2),
            ("--#SET TERMINATOR (\nVALUES 1(\n", ScriptDialect::Db2),
        ] {
            assert!(split(script, dialect).is_err(), "{script:?}");
        }
    }

    #[test]
    fn delimiters_cannot_contain_bytes_that_bound_values_write_outside_literals() {
        use crate::vendor_script::{ScriptDialect, split};
        let script = |dialect: ScriptDialect, delimiter: &str| match dialect {
            ScriptDialect::Db2 => {
                format!(
                    "--#SET TERMINATOR {delimiter}\nVALUES :p {delimiter}\nVALUES 2 {delimiter}\n"
                )
            }
            _ => format!("DELIMITER {delimiter}\nSELECT :p {delimiter}\nSELECT 2 {delimiter}\n"),
        };
        let bound = |template: &str, param_type, value: &str, dialect| {
            substitute_parameters_with_dialect(template, &[bind(":p", param_type, value)], dialect)
                .unwrap()
        };
        for (delimiter, param_type, value, dialect, script_dialect) in [
            ("_", ParamType::String, r"a\b", MYSQL, ScriptDialect::MySql),
            ("-", ParamType::Integer, "-1", MYSQL, ScriptDialect::MySql),
            ("-", ParamType::Integer, "-1", ODBC, ScriptDialect::Db2),
            (".", ParamType::Float, "1.5", MYSQL, ScriptDialect::MySql),
            (".", ParamType::Float, "1.5", ODBC, ScriptDialect::Db2),
            ("T", ParamType::Boolean, "true", MYSQL, ScriptDialect::MySql),
            ("X", ParamType::String, r"a\b", MYSQL, ScriptDialect::MySql),
        ] {
            let template = script(script_dialect, delimiter);
            let sql = bound(&template, param_type, value, dialect);
            assert!(sql.contains(delimiter), "{sql:?}");
            for text in [template.as_str(), sql.as_str()] {
                assert!(split(text, script_dialect).is_err(), "{text:?}");
            }
        }
        // Common delimiters keep working with every kind of bound value.
        for delimiter in ["//", "$$", ";"] {
            for (param_type, value) in [
                (ParamType::String, r"a\b"),
                (ParamType::Integer, "-1"),
                (ParamType::Float, "-1.5"),
                (ParamType::Boolean, "false"),
                (ParamType::Null, ""),
            ] {
                let sql = bound(
                    &script(ScriptDialect::MySql, delimiter),
                    param_type,
                    value,
                    MYSQL,
                );
                assert_eq!(
                    split(&sql, ScriptDialect::MySql).unwrap().len(),
                    2,
                    "{sql:?}"
                );
            }
            let sql = bound(
                &script(ScriptDialect::Db2, delimiter),
                ParamType::Float,
                "-1.5",
                ODBC,
            );
            assert_eq!(split(&sql, ScriptDialect::Db2).unwrap().len(), 2, "{sql:?}");
        }
    }

    const OTHER_LINE_BREAKS: [&str; 5] = ["\x0b", "\x0c", "\u{85}", "\u{2028}", "\u{2029}"];

    #[test]
    fn other_line_breaks_in_a_line_comment_hide_the_rest_where_unverified() {
        use crate::vendor_script::{ScriptDialect, split};
        for brk in OTHER_LINE_BREAKS {
            let sql = format!("SELECT :a -- c{brk}:p\n, :q");
            for dialect in [SQLSERVER, ORACLE, ODBC] {
                assert_eq!(names(&sql, dialect), vec![":a"], "{dialect:?} {brk:?}");
            }
            // PostgreSQL (scan.l), MySQL (sql_lex.cc) and SQLite (tokenize.c) end it only at
            // `\n` (and `\r` on PostgreSQL).
            for dialect in [POSTGRES, MYSQL, SQLITE] {
                assert_eq!(
                    names(&sql, dialect),
                    vec![":a", ":q"],
                    "{dialect:?} {brk:?}"
                );
            }
            let script = format!("SELECT 1 -- c{brk}; SELECT 2\n;");
            for dialect in [
                ScriptDialect::SqlServer,
                ScriptDialect::Oracle,
                ScriptDialect::Db2,
            ] {
                assert!(split(&script, dialect).is_err(), "{dialect:?} {brk:?}");
            }
            for dialect in [ScriptDialect::MySql, ScriptDialect::Sqlite] {
                assert_eq!(
                    split(&script, dialect).unwrap().len(),
                    1,
                    "{dialect:?} {brk:?}"
                );
            }
        }
    }

    const ALL_DIALECTS: [ParamDialect; 6] = [POSTGRES, MYSQL, SQLITE, SQLSERVER, ORACLE, ODBC];

    #[test]
    fn numbered_question_marks_are_replaced_as_whole_tokens() {
        for dialect in ALL_DIALECTS {
            for (sql, name, expected) in [
                (
                    "DELETE FROM orders WHERE id = ?1",
                    "?1",
                    "DELETE FROM orders WHERE id = 5",
                ),
                (
                    "SELECT * FROM t WHERE id = ?12;",
                    "?12",
                    "SELECT * FROM t WHERE id = 5;",
                ),
            ] {
                assert_eq!(
                    substitute_parameters_with_dialect(
                        sql,
                        &[bind(name, ParamType::Integer, "5")],
                        dialect
                    ),
                    Ok(expected.to_string()),
                    "{dialect:?}"
                );
            }
        }
    }

    #[test]
    fn numbered_question_marks_keep_their_number_and_span() {
        assert_eq!(
            extract_parameters_with_dialect("a = ?1 OR b = ?12", SQLITE),
            vec![
                SqlParameter {
                    name: "?1".into(),
                    kind: ParamKind::PositionalQuestion,
                    start_byte: 4,
                    end_byte: 6,
                },
                SqlParameter {
                    name: "?12".into(),
                    kind: ParamKind::PositionalQuestion,
                    start_byte: 14,
                    end_byte: 17,
                },
            ]
        );
    }

    #[test]
    fn repeated_numbered_question_marks_share_one_binding() {
        for sql in ["a = ?1 OR b = ?1", "a = ?1 OR b = ?01"] {
            assert_eq!(
                distinct_parameter_names(&extract_parameters_with_dialect(sql, SQLITE)),
                vec!["?1"],
                "{sql}"
            );
            assert_eq!(
                substitute_parameters_with_dialect(
                    sql,
                    &[bind("?1", ParamType::Integer, "5")],
                    SQLITE
                ),
                Ok("a = 5 OR b = 5".to_string()),
                "{sql}"
            );
        }
    }

    #[test]
    fn bare_question_marks_are_numbered_in_order() {
        assert_eq!(names("?, ?", SQLITE), vec!["?1", "?2"]);
    }

    /// SQLite gives a bare `?` the number after the largest one assigned so far
    /// (<https://www.sqlite.org/lang_expr.html#varparam>).
    #[test]
    fn bare_question_marks_continue_after_the_largest_number() {
        for (sql, expected) in [
            ("?5, ?", vec!["?5", "?6"]),
            ("?, ?1", vec!["?1", "?1"]),
            ("?3, ?1, ?", vec!["?3", "?1", "?4"]),
        ] {
            assert_eq!(names(sql, SQLITE), expected, "{sql}");
        }
    }

    #[test]
    fn oversized_question_mark_number_is_one_token_outside_the_numbering() {
        let sql = "?99999999999999999999, ?";
        assert_eq!(names(sql, SQLITE), vec!["?99999999999999999999", "?1"]);
        let bindings = [
            bind("?99999999999999999999", ParamType::Integer, "5"),
            bind("?1", ParamType::Integer, "6"),
        ];
        assert_eq!(
            substitute_parameters_with_dialect(sql, &bindings, SQLITE),
            Ok("5, 6".to_string())
        );
    }

    #[test]
    fn largest_question_mark_number_does_not_overflow_the_numbering() {
        assert_eq!(
            names("?4294967295, ?", SQLITE),
            vec!["?4294967295", "?4294967296"]
        );
    }

    #[test]
    fn question_mark_zero_is_one_token_outside_the_numbering() {
        let sql = "?0, ?";
        assert_eq!(names(sql, SQLITE), vec!["?0", "?1"]);
        let bindings = [
            bind("?0", ParamType::Integer, "5"),
            bind("?1", ParamType::Integer, "6"),
        ];
        assert_eq!(
            substitute_parameters_with_dialect(sql, &bindings, SQLITE),
            Ok("5, 6".to_string())
        );
    }

    #[test]
    fn named_parameters_do_not_count_towards_the_question_mark_numbering() {
        assert_eq!(names(":a, ?, ?2, ?", SQLITE), vec![":a", "?1", "?2", "?3"]);
    }

    #[test]
    fn named_parameters_with_non_ascii_letters_are_replaced_as_whole_tokens() {
        for name in [":größe", "@größe", ":tên_2"] {
            assert_eq!(
                substitute_parameters_with_dialect(
                    &format!("SELECT * FROM t WHERE a = {name}\u{a0}AND b = 1"),
                    &[bind(name, ParamType::Integer, "5")],
                    SQLITE
                ),
                Ok("SELECT * FROM t WHERE a = 5\u{a0}AND b = 1".to_string()),
                "{name}"
            );
        }
    }

    #[test]
    fn numbered_question_marks_in_literals_and_comments_are_ignored() {
        for dialect in ALL_DIALECTS {
            assert!(
                names("SELECT '?1' /* ?2 */ -- ?3\n", dialect).is_empty(),
                "{dialect:?}"
            );
        }
    }

    fn float(value: &str) -> Result<String, String> {
        format_param_value(ParamType::Float, value, ParamDialect::default())
    }

    /// Checks every case before failing, so one wrong value does not hide the others.
    fn assert_floats(cases: &[(&str, &str)]) {
        let actual: Vec<_> = cases.iter().map(|(v, _)| (*v, float(v))).collect();
        let expected: Vec<_> = cases.iter().map(|(v, e)| (*v, Ok(e.to_string()))).collect();
        assert_eq!(actual, expected);
    }

    #[test]
    fn float_params_keep_the_typed_digits() {
        assert_floats(&[
            ("5.0", "5.0"),
            (" 5.0 ", "5.0"),
            ("12345678901234567.89", "12345678901234567.89"),
            ("12345.60", "12345.60"),
            ("-5.0", "(-5.0)"),
            ("1e5", "1e5"),
            ("1E-7", "1E-7"),
        ]);
    }

    #[test]
    fn float_params_without_a_fraction_or_exponent_get_one() {
        assert_floats(&[("5", "5.0"), ("-5", "(-5.0)"), ("+5", "5.0")]);
    }

    /// `+` is an allowed script delimiter, so a bound value never writes it
    /// (vendor_script.rs).
    #[test]
    fn float_params_are_written_in_a_form_every_server_reads() {
        assert_floats(&[
            ("5.", "5.0"),
            (".5", "0.5"),
            ("-.5", "(-0.5)"),
            ("+.5", "0.5"),
            ("5.e3", "5.0e3"),
            ("1e+5", "1e5"),
        ]);
    }

    #[test]
    fn float_params_reject_everything_but_finite_decimal_numbers() {
        for value in [
            "inf", "-inf", "nan", "infinity", "1e400", ".", "e5", "1_000", "0x10", "1,5",
            "5 OR 1=1", "",
        ] {
            assert!(float(value).is_err(), "{value:?}: {:?}", float(value));
        }
    }

    #[test]
    fn whole_float_param_does_not_turn_a_division_into_an_integer_one() {
        assert_eq!(
            substitute_parameters("SELECT :t / 2", &[bind(":t", ParamType::Float, "5.0")]),
            Ok("SELECT 5.0 / 2".to_string())
        );
    }
}
