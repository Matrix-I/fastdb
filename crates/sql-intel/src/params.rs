//! Parameter detection, validation, and safe SQL substitution.
//!
//! Handles:
//! - Named parameters: `:param_name`, `@param_name` (excluding PostgreSQL type casts `::type`)
//! - Positional parameters: `?`, `$1`, `$2`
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
    /// Backslash is an ordinary character (SQLite, ODBC providers); only `E'...'` honours it.
    /// Values are written as `'...'` with `'` doubled and backslashes kept as-is.
    #[default]
    Standard,
    /// MySQL/MariaDB default: backslash escapes the next byte in `'...'` and `"..."`.
    /// Values are written with `'` and `\` doubled. `NO_BACKSLASH_ESCAPES` and `ANSI_QUOTES`
    /// are not detected.
    Backslash,
    /// PostgreSQL: plain literals are read like `Standard` and `E'...'` honours backslashes.
    /// A value containing a backslash is written as `E'...'` with `\` doubled, which the server
    /// reads the same whatever `standard_conforming_strings` is set to.
    PostgresEscapeStrings,
}

/// Per-provider lexical rules shared by parameter detection and substitution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ParamDialect {
    pub at_sign: AtSignMode,
    pub string_escapes: StringEscapes,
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
/// String literals (`'...'`, `$$...$$`) and comments (`--...`, `/*...*/`) are ignored.
/// PostgreSQL type casts (`::type`) are not treated as parameters.
pub fn extract_parameters(sql: &str) -> Vec<SqlParameter> {
    scan_parameters(sql, ParamDialect::default())
}

/// True when the quote at `quote_at` directly follows a standalone `E`/`e` word, which makes
/// it a PostgreSQL escape string. Mirrors `explicit_e` in `script.rs`: the `E` must not be the
/// tail of a longer word (letters, digits, `_`, `$`, non-ASCII) and no space may separate it.
fn follows_standalone_e(b: &[u8], quote_at: usize) -> bool {
    let is_word_byte = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$') || c >= 128;
    quote_at >= 1
        && b[quote_at - 1].eq_ignore_ascii_case(&b'e')
        && (quote_at == 1 || !is_word_byte(b[quote_at - 2]))
}

fn scan_parameters(sql: &str, dialect: ParamDialect) -> Vec<SqlParameter> {
    let mode = dialect.at_sign;
    let backslash_escapes = dialect.string_escapes == StringEscapes::Backslash;
    let mut params = Vec::new();
    let b = sql.as_bytes();
    let len = b.len();
    let mut i = 0;

    let mut question_index = 1;

    while i < len {
        // Skip whitespace
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment: `--`
        if i + 1 < len && b[i] == b'-' && b[i + 1] == b'-' {
            i += 2;
            while i < len && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        // Block comment: `/* ... */`
        if i + 1 < len && b[i] == b'/' && b[i + 1] == b'*' {
            i += 2;
            let mut depth = 1;
            while i < len && depth > 0 {
                if i + 1 < len && b[i] == b'/' && b[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if i + 1 < len && b[i] == b'*' && b[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }

        // Quoted string literal: `'...'`
        if b[i] == b'\'' {
            let escape_string = backslash_escapes || follows_standalone_e(b, i);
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

        // Quoted identifier: `"..."` or `` `...` ``; under MySQL rules `"..."` is a string.
        if b[i] == b'"' || b[i] == b'`' {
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

        // Dollar-quoted string: `$$...$$` or `$tag$...$tag$`
        if b[i] == b'$'
            && i + 1 < len
            && let Some(tag_len) = scan_dollar_quote_tag(&b[i..])
        {
            let tag = &sql[i..i + tag_len];
            i += tag_len;
            if let Some(pos) = sql[i..].find(tag) {
                i += pos + tag_len;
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
                    i += 2;
                    while i < len && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                        i += 1;
                    }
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

        // Positional parameter: `$1`, `$2`
        if b[i] == b'$' && i + 1 < len && b[i + 1].is_ascii_digit() {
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

        // Positional parameter: `?`
        if b[i] == b'?' {
            let start = i;
            let name = format!("?{question_index}");
            question_index += 1;
            i += 1;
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

fn scan_dollar_quote_tag(b: &[u8]) -> Option<usize> {
    if b.is_empty() || b[0] != b'$' {
        return None;
    }
    let mut i = 1;
    while i < b.len() {
        if b[i] == b'$' {
            return Some(i + 1);
        }
        if !b[i].is_ascii_alphanumeric() && b[i] != b'_' {
            return None;
        }
        i += 1;
    }
    None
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
        StringEscapes::Backslash => format!("'{}'", quotes_doubled(&value.replace('\\', "\\\\"))),
        StringEscapes::PostgresEscapeStrings if value.contains('\\') => {
            format!("E'{}'", quotes_doubled(&value.replace('\\', "\\\\")))
        }
        StringEscapes::PostgresEscapeStrings => format!("'{}'", quotes_doubled(value)),
    }
}

/// A negative number right after a `-` in the query would otherwise form a `--` comment.
fn signed_number_literal(text: String) -> String {
    if text.starts_with('-') {
        format!("({text})")
    } else {
        text
    }
}

/// Characters a date/time value may contain: enough for ISO 8601, time zones, month names and
/// keywords such as `infinity`, and none that can end or escape a literal in any provider.
fn is_date_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | ':' | '.' | '+' | '/' | ',' | '_')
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
                Ok(f) if f.is_finite() => Ok(signed_number_literal(f.to_string())),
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
                    "Date value may contain only letters, digits, spaces and - : . + / , _".into(),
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
        let params = extract_parameters(sql);
        assert_eq!(params.len(), 2);
        assert_eq!(params[0].name, ":real_id");
        assert_eq!(params[1].name, "?1");
    }

    #[test]
    fn escapes_backslashes_and_single_quotes_in_string_params() {
        assert_eq!(
            format_param_value(ParamType::String, r"C:\path\to\file O'Connor", MYSQL).unwrap(),
            r"'C:\\path\\to\\file O''Connor'"
        );
    }

    const POSTGRES: ParamDialect = ParamDialect {
        at_sign: AtSignMode::BindParameter,
        string_escapes: StringEscapes::PostgresEscapeStrings,
    };

    #[test]
    fn string_params_follow_each_providers_literal_rules() {
        let standard = ParamDialect::default();
        let odbc = ParamDialect {
            at_sign: AtSignMode::ServerVariable,
            string_escapes: StringEscapes::Standard,
        };
        for (dialect, value, expected) in [
            (POSTGRES, r"C:\dir", r"E'C:\\dir'"),
            (POSTGRES, r"C:\dir O'Connor", r"E'C:\\dir O''Connor'"),
            (POSTGRES, "O'Connor", "'O''Connor'"),
            (POSTGRES, r"ends\", r"E'ends\\'"),
            (standard, r"C:\dir", r"'C:\dir'"),
            (standard, r"ends\", r"'ends\'"),
            (odbc, r"C:\dir O'Connor", r"'C:\dir O''Connor'"),
            (MYSQL, r"C:\dir", r"'C:\\dir'"),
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

    #[test]
    fn e_string_backslash_quote_does_not_expose_literal_text_as_parameter() {
        assert!(spans(r"SELECT E'it\'s :name'").is_empty());
        assert!(spans(r"SELECT e'it\'s :name'").is_empty());
    }

    #[test]
    fn e_string_backslash_quote_does_not_hide_following_parameters() {
        let sql = r"SELECT E'it\'s', :id";
        let start = sql.find(":id").unwrap();
        assert_eq!(spans(sql), vec![(":id".to_string(), start, start + 3)]);

        let sql = r"SELECT E'a\'b' WHERE x = $1";
        let start = sql.find("$1").unwrap();
        assert_eq!(spans(sql), vec![("$1".to_string(), start, start + 2)]);
    }

    #[test]
    fn e_string_double_backslash_and_doubled_quote_are_handled() {
        let sql = r"SELECT E'a\\', E'b''c\'d', :p";
        let start = sql.find(":p").unwrap();
        assert_eq!(spans(sql), vec![(":p".to_string(), start, start + 2)]);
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
            substitute_parameters(sql, &bindings).unwrap(),
            r"SELECT E'it\'s :name', 7"
        );
    }

    const MYSQL: ParamDialect = ParamDialect {
        at_sign: AtSignMode::ServerVariable,
        string_escapes: StringEscapes::Backslash,
    };

    fn names(sql: &str, dialect: ParamDialect) -> Vec<String> {
        extract_parameters_with_dialect(sql, dialect)
            .into_iter()
            .map(|p| p.name)
            .collect()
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
                spans(sql),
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
        assert_eq!(
            substitute_parameters_with_dialect(INJECTION_SQL, &bindings, MYSQL).unwrap(),
            r"SELECT * FROM t WHERE d = '2024-01-01\\' AND n = ') OR 1=1 -- '"
        );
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
}
