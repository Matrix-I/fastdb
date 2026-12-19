//! Client batch boundaries. Directives never reach the server and are never replayed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptDialect {
    Postgres,
    MySql,
    Sqlite,
    SqlServer,
    Oracle,
    Db2,
}

/// Split a complete script before executing any part. Ambiguous backslash quoting
/// is rejected because its meaning depends on server session settings.
pub fn split(sql: &str, dialect: ScriptDialect) -> Result<Vec<String>, String> {
    split_impl(sql, dialect, false)
}

/// An explicitly selected Oracle block can use the end of selection as its boundary.
pub fn split_selection(sql: &str, dialect: ScriptDialect) -> Result<Vec<String>, String> {
    split_impl(sql, dialect, true)
}

fn split_impl(sql: &str, dialect: ScriptDialect, selected: bool) -> Result<Vec<String>, String> {
    // SQLite stops reading at the first NUL (tokenize.c `CC_NUL`), so the rest would be dropped
    // silently; MySQL/MariaDB end a line comment there (sql_lex.cc), and how any server reads on
    // is not established. Refuse the script rather than guess its boundaries.
    if sql.contains('\0') {
        return Err(NUL_REFUSED.into());
    }
    if dialect == ScriptDialect::Postgres {
        return crate::split_session_script(sql);
    }
    let bytes = sql.as_bytes();
    let mut i = 0;
    let mut start = 0;
    let mut has_code = false;
    let mut delimiter = ";".to_string();
    let mut words = Vec::new();
    let mut trigger_depth: usize = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        if i == 0 || bytes[i - 1] == b'\n' {
            let end = sql[i..].find('\n').map_or(sql.len(), |n| i + n);
            let raw_line = &sql[i..end];
            let line = raw_line.trim();
            // Cut at a comment only where the server starts one (`--'` is code on MySQL).
            let comment_at = (i..end).find(|&k| starts_line_comment(&bytes[k..], dialect));
            let command = comment_at.map_or(raw_line, |k| &sql[i..k]).trim();
            let first = command.split_whitespace().next().unwrap_or("");
            let is_go = dialect == ScriptDialect::SqlServer && first.eq_ignore_ascii_case("GO");
            let is_slash = dialect == ScriptDialect::Oracle && command == "/";
            let directive =
                if dialect == ScriptDialect::MySql && first.eq_ignore_ascii_case("DELIMITER") {
                    Some(command.get(first.len()..).unwrap_or("").trim())
                } else if dialect == ScriptDialect::Db2
                    && line.to_ascii_uppercase().starts_with("--#SET TERMINATOR")
                {
                    Some(line["--#SET TERMINATOR".len()..].trim())
                } else {
                    None
                };
            if let Some(new_delimiter) = directive {
                check_directive_comment(sql, comment_at, end, dialect)?;
                if has_code {
                    return Err("A delimiter directive cannot interrupt a statement".into());
                }
                if new_delimiter.is_empty()
                    || new_delimiter.len() > 16
                    || !new_delimiter.bytes().all(|b| {
                        // Bound values (params.rs `format_param_value`) are written outside
                        // quotes with letters, digits, spaces and `( ) _ - .` (`(_utf8mb4 X'..')`,
                        // `(-1)`, `1.5`, `TRUE`, `E'..'`), so a delimiter holding any of them could
                        // end a statement inside a value the template shows as one placeholder.
                        b.is_ascii_punctuation()
                            && !matches!(
                                b,
                                b'\'' | b'"' | b'`' | b'\\' | b'(' | b')' | b'_' | b'-' | b'.'
                            )
                    })
                    || new_delimiter.starts_with('#')
                    // The parameter scanner reads a comment opener inside the delimiter as a
                    // comment, while the splitter skips the delimiter whole and goes on in code.
                    || ["--", "/*", "*/"]
                        .iter()
                        .any(|opener| new_delimiter.contains(opener))
                    || (dialect == ScriptDialect::MySql && new_delimiter.contains('#'))
                {
                    return Err("Use a delimiter of 1–16 punctuation bytes without quotes, backslashes, ( ) _ - . or comment markers".into());
                }
                delimiter = new_delimiter.into();
                i = end;
                start = end;
                continue;
            }
            if is_go || is_slash {
                check_directive_comment(sql, comment_at, end, dialect)?;
                if is_go && !command.eq_ignore_ascii_case("GO") {
                    return Err(
                        "GO repetition counts/options are unsupported; batches are never replayed"
                            .into(),
                    );
                }
                if has_code {
                    out.push(sql[start..i].trim().to_owned());
                } else if is_slash {
                    return Err("Slash without a pending PL/SQL block is unsupported; statements are never replayed".into());
                }
                has_code = false;
                words.clear();
                i = end;
                start = end;
                continue;
            }
        }
        if bytes[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if starts_line_comment(&bytes[i..], dialect) {
            i = line_comment_end(sql, i, dialect)?;
            continue;
        }
        if bytes[i..].starts_with(b"/*") {
            if dialect == ScriptDialect::MySql && bytes[i..].starts_with(b"/*!") {
                return Err("MySQL executable comments are unsupported in Run script".into());
            }
            let mut depth = 1;
            i += 2;
            while i < bytes.len() && depth > 0 {
                if bytes[i..].starts_with(b"/*") && matches!(dialect, ScriptDialect::SqlServer) {
                    depth += 1;
                    i += 2;
                } else if bytes[i..].starts_with(b"*/") {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if depth != 0 {
                return Err("Unterminated SQL comment".into());
            }
            continue;
        }
        let oracle_block = dialect == ScriptDialect::Oracle && oracle_block(&words);
        if dialect != ScriptDialect::SqlServer
            && !oracle_block
            && trigger_depth == 0
            && sql[i..].starts_with(&delimiter)
        {
            // The delimiter's tail and the next bytes could form `--` or `/*` (`@-` before
            // `- `), which the parameter scanner reads as a comment the splitter skips past.
            if (1..delimiter.len()).any(|k| {
                starts_line_comment(&bytes[i + k..], dialect) || bytes[i + k..].starts_with(b"/*")
            }) {
                return Err(
                    "The delimiter and the text after it form a comment marker; add a space after the delimiter"
                        .into(),
                );
            }
            if has_code {
                if delimiter == ";"
                    && matches!(dialect, ScriptDialect::Db2 | ScriptDialect::MySql)
                    && words.first().is_some_and(|word| word == "BEGIN")
                    && words
                        .get(1)
                        .is_some_and(|word| matches!(word.as_str(), "ATOMIC" | "NOT"))
                {
                    return Err("Use a custom delimiter for a compound statement".into());
                }
                if delimiter == ";"
                    && matches!(dialect, ScriptDialect::MySql | ScriptDialect::Db2)
                    && words.first().is_some_and(|word| word == "CREATE")
                    && words.iter().any(|word| {
                        matches!(
                            word.as_str(),
                            "PROCEDURE" | "FUNCTION" | "TRIGGER" | "EVENT"
                        )
                    })
                {
                    return Err("Use a custom delimiter for a stored program body".into());
                }
                let end = if dialect == ScriptDialect::Sqlite || dialect == ScriptDialect::Oracle {
                    i + delimiter.len()
                } else {
                    i
                };
                out.push(sql[start..end].trim().to_owned());
            }
            i += delimiter.len();
            start = i;
            has_code = false;
            words.clear();
            continue;
        }
        has_code = true;
        if dialect == ScriptDialect::Oracle
            && let Some(prefix_len) = oracle_quote_prefix(&bytes[i..])
        {
            let open = *bytes
                .get(i + prefix_len)
                .ok_or("Unterminated Oracle q literal")?;
            if !open.is_ascii() {
                return Err("Use an ASCII delimiter for Oracle q literals".into());
            }
            let close = match open {
                b'[' => b']',
                b'(' => b')',
                b'{' => b'}',
                b'<' => b'>',
                other => other,
            };
            i += prefix_len + 1;
            loop {
                if i + 1 >= bytes.len() {
                    return Err("Unterminated Oracle q literal".into());
                }
                if bytes[i] == close && bytes[i + 1] == b'\'' {
                    i += 2;
                    break;
                }
                i += 1;
            }
        } else if bytes[i] == b'`'
            && matches!(
                dialect,
                ScriptDialect::SqlServer | ScriptDialect::Oracle | ScriptDialect::Db2
            )
        {
            // Only MySQL and SQLite quote identifiers with backticks; how these servers read
            // one is not established, so the statement boundaries after it are unknown.
            return Err(
                "Backticks are not identifier quotes on this database; use double quotes instead"
                    .into(),
            );
        } else if matches!(bytes[i], b'\'' | b'"' | b'`')
            || (matches!(dialect, ScriptDialect::Sqlite | ScriptDialect::SqlServer)
                && bytes[i] == b'[')
        {
            let quote = if bytes[i] == b'[' { b']' } else { bytes[i] };
            i += 1;
            loop {
                if i >= bytes.len() {
                    return Err("Unterminated SQL literal or identifier".into());
                }
                if bytes[i] == b'\\' && dialect == ScriptDialect::MySql {
                    return Err(
                        "Backslash quoting depends on SQL mode; use doubled quotes instead".into(),
                    );
                }
                if bytes[i] == quote {
                    i += 1;
                    // SQLite ends `[...]` at the first `]` (tokenize.c `CC_QUOTE2`); SQL Server
                    // reads `]]` as a `]` inside the name.
                    if quote == b']' && dialect == ScriptDialect::Sqlite {
                        break;
                    }
                    if bytes.get(i) == Some(&quote) {
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] >= 128 {
            let begin = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || matches!(bytes[i], b'_' | b'$')
                    || bytes[i] >= 128)
                && !bytes[i..].starts_with(delimiter.as_bytes())
            {
                i += 1;
            }
            let word = sql[begin..i].to_ascii_uppercase();
            if dialect == ScriptDialect::Sqlite
                && words.first().is_some_and(|word| word == "CREATE")
                && words.iter().take(4).any(|word| word == "TRIGGER")
            {
                match word.as_str() {
                    "BEGIN" | "CASE" => trigger_depth += 1,
                    "END" => {
                        trigger_depth = trigger_depth
                            .checked_sub(1)
                            .ok_or("Unmatched trigger END")?
                    }
                    _ => {}
                }
            }
            words.push(word);
        } else {
            i += 1;
        }
    }
    if trigger_depth != 0 {
        return Err("Unterminated SQLite trigger body".into());
    }
    if has_code {
        if (dialect == ScriptDialect::Oracle && oracle_block(&words) && !selected)
            || (matches!(dialect, ScriptDialect::MySql | ScriptDialect::Db2) && delimiter != ";")
        {
            return Err("Missing script terminator for procedural statement".into());
        }
        out.push(sql[start..].trim().to_owned());
    }
    Ok(out)
}

const NUL_REFUSED: &str = "Scripts containing NUL bytes are unsupported";

/// True when a line comment starts at `bytes[0]`: `--`, which MySQL reads as a comment only
/// before whitespace, a control character or the end of input, and `#` on MySQL.
pub fn starts_line_comment(bytes: &[u8], dialect: ScriptDialect) -> bool {
    match bytes {
        [b'#', ..] => dialect == ScriptDialect::MySql,
        [b'-', b'-', rest @ ..] => {
            dialect != ScriptDialect::MySql
                || rest
                    .first()
                    .is_none_or(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        }
        _ => false,
    }
}

/// A directive line is dropped up to its `\n`, so its comment must end there as the server
/// would read it: text after a comment the server ends earlier (`GO -- c\r'` on SQL Server)
/// would be code the server never receives while the parameter scanner reads it as code.
fn check_directive_comment(
    sql: &str,
    comment_at: Option<usize>,
    end: usize,
    dialect: ScriptDialect,
) -> Result<(), String> {
    let Some(start) = comment_at else {
        return Ok(());
    };
    let comment_end = line_comment_end(sql, start, dialect)?;
    if sql.as_bytes()[comment_end..end]
        .iter()
        .all(u8::is_ascii_whitespace)
    {
        Ok(())
    } else {
        Err(
            "Text after a comment on a directive line is unsupported; put it on its own line"
                .into(),
        )
    }
}

/// Index of the byte ending the line comment that starts at `start`. PostgreSQL (scan.l) and
/// SQL Server (documented) end a `--` comment at a carriage return or a line feed; MySQL (sql_lex.cc) and SQLite
/// (tokenize.c) end it only at `\n`. Oracle and Db2 do not document whether a lone `\r` ends
/// it, so such a comment is refused rather than guessed, as are other line breaks (VT, FF,
/// NEL, U+2028, U+2029) on SQL Server, Oracle and Db2.
pub fn line_comment_end(sql: &str, start: usize, dialect: ScriptDialect) -> Result<usize, String> {
    let bytes = sql.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'\n' {
        if matches!(
            dialect,
            ScriptDialect::SqlServer | ScriptDialect::Oracle | ScriptDialect::Db2
        ) && crate::params::is_unverified_line_break(&bytes[i..])
        {
            return Err("Line breaks other than LF and CRLF inside a -- comment are unsupported on this database".into());
        }
        if bytes[i] == b'\r' {
            match dialect {
                ScriptDialect::Postgres | ScriptDialect::SqlServer => break,
                ScriptDialect::Oracle | ScriptDialect::Db2 if bytes.get(i + 1) != Some(&b'\n') => {
                    return Err("A carriage return without a line feed inside a -- comment is unsupported; use LF or CRLF line endings".into());
                }
                _ => {}
            }
        }
        i += 1;
    }
    Ok(i)
}

/// Index just past the block comment that starts at `start` (`/*`). PostgreSQL (scan.l `xc`)
/// and SQL Server nest block comments. Elsewhere nesting is not established, so a comment that
/// holds another `/*` is refused, as are an unterminated comment and a MySQL executable `/*!`.
pub fn block_comment_end(sql: &str, start: usize, dialect: ScriptDialect) -> Result<usize, String> {
    let bytes = sql.as_bytes();
    if dialect == ScriptDialect::MySql && bytes[start..].starts_with(b"/*!") {
        return Err("MySQL executable comments are unsupported here".into());
    }
    let nests = matches!(dialect, ScriptDialect::Postgres | ScriptDialect::SqlServer);
    let mut depth = 1;
    let mut i = start + 2;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"/*") {
            if !nests {
                return Err("Nested block comments are unsupported on this database".into());
            }
            depth += 1;
            i += 2;
        } else if bytes[i..].starts_with(b"*/") {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return Ok(i);
            }
        } else {
            i += 1;
        }
    }
    Err("Unterminated SQL comment".into())
}

/// `sql` after its leading whitespace and comments, read as `dialect`'s server reads them;
/// an error where that reading is unknown (see `line_comment_end` and `block_comment_end`).
pub fn skip_leading_comments(mut sql: &str, dialect: ScriptDialect) -> Result<&str, String> {
    loop {
        sql = sql.trim_start();
        if starts_line_comment(sql.as_bytes(), dialect) {
            sql = &sql[line_comment_end(sql, 0, dialect)?..];
        } else if sql.starts_with("/*") {
            sql = &sql[block_comment_end(sql, 0, dialect)?..];
        } else {
            return Ok(sql);
        }
    }
}

fn oracle_quote_prefix(bytes: &[u8]) -> Option<usize> {
    match bytes {
        [b'q' | b'Q', b'\'', ..] => Some(2),
        [b'n' | b'N', b'q' | b'Q', b'\'', ..] => Some(3),
        _ => None,
    }
}

fn oracle_block(words: &[String]) -> bool {
    words.first().is_some_and(|first| {
        matches!(first.as_str(), "BEGIN" | "DECLARE")
            || (first == "CREATE"
                && words.iter().take(6).any(|word| {
                    matches!(
                        word.as_str(),
                        "PROCEDURE" | "FUNCTION" | "PACKAGE" | "TRIGGER" | "TYPE"
                    )
                }))
    })
}

#[cfg(test)]
mod tests {
    use super::{ScriptDialect::*, line_comment_end, skip_leading_comments, split};

    #[test]
    fn leading_comments_are_skipped_the_way_the_server_reads_them() {
        let sql = "-- a\n /* b */\tWHERE x";
        for dialect in [Postgres, MySql, Sqlite, SqlServer, Oracle, Db2] {
            assert_eq!(skip_leading_comments(sql, dialect), Ok("WHERE x"));
        }
        // PostgreSQL and SQL Server nest block comments; elsewhere nesting is unknown.
        for dialect in [Postgres, SqlServer] {
            assert_eq!(
                skip_leading_comments("/* a /* b */ c */ WHERE x", dialect),
                Ok("WHERE x")
            );
        }
        for dialect in [MySql, Sqlite, Oracle, Db2] {
            assert!(skip_leading_comments("/* a /* b */ c */ WHERE x", dialect).is_err());
        }
        assert_eq!(
            skip_leading_comments("-- a\rWHERE x", SqlServer),
            Ok("WHERE x")
        );
        assert_eq!(skip_leading_comments("-- a\rWHERE x", Sqlite), Ok(""));
        assert_eq!(skip_leading_comments("# a\nWHERE x", MySql), Ok("WHERE x"));
        assert_eq!(
            skip_leading_comments("--a\nWHERE x", MySql),
            Ok("--a\nWHERE x")
        );
        assert!(skip_leading_comments("/*!50000 x */ WHERE x", MySql).is_err());
        assert!(skip_leading_comments("/* open", Postgres).is_err());
    }

    #[test]
    fn line_comment_ends_at_cr_on_postgres_and_sql_server_only() {
        let sql = "-- c\rX\nY";
        assert_eq!(line_comment_end(sql, 0, Postgres), Ok(4));
        assert_eq!(line_comment_end(sql, 0, SqlServer), Ok(4));
        assert_eq!(line_comment_end(sql, 0, MySql), Ok(6));
        assert_eq!(line_comment_end(sql, 0, Sqlite), Ok(6));
        assert!(line_comment_end(sql, 0, Oracle).is_err());
    }

    #[test]
    fn mysql_delimiters_preserve_compound_bodies_and_ignore_quoted_directives() {
        let sql = "DELIMITER $$\nCREATE PROCEDURE p() BEGIN SELECT 'a;$$'; SELECT 2; END$$\nDELIMITER ;\nCALL p(); # comment\nSELECT 3;";
        let parts = split(sql, MySql).unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(
            parts[0],
            "CREATE PROCEDURE p() BEGIN SELECT 'a;$$'; SELECT 2; END"
        );
        assert_eq!(parts[1], "CALL p()");
        assert_eq!(split("SELECT 1--2; SELECT 3;", MySql).unwrap().len(), 2);
        assert!(parts[2].ends_with("SELECT 3"));
        assert!(split("DELIMITER\nSELECT 1;", MySql).is_err());
        assert!(
            split(
                "DELIMITER //\nCREATE PROCEDURE p() BEGIN SELECT 1; END",
                MySql
            )
            .is_err()
        );
        assert!(split("SELECT 'a\\b';", MySql).is_err());
        assert!(split("SELECT 1;\nDELIMITER 'x'\nSELECT 2;", MySql).is_err());
    }

    #[test]
    fn sqlserver_go_keeps_batch_scope_and_never_repeats_writes() {
        let sql = "DECLARE @n int = 1; SELECT @n, 'GO';\nGO -- separator\nBEGIN TRANSACTION; SELECT 2;\ngo\nROLLBACK;";
        let parts = split(sql, SqlServer).unwrap();
        assert_eq!(parts.len(), 3);
        assert!(parts[0].starts_with("DECLARE @n"));
        assert!(parts[1].contains("BEGIN TRANSACTION; SELECT 2;"));
        assert_eq!(parts[2], "ROLLBACK;");
        assert!(split("INSERT INTO t VALUES (1);\nGO 2", SqlServer).is_err());
        assert_eq!(
            split("SELECT '[GO]'; /*\nGO\n*/ SELECT [GO];", SqlServer)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn oracle_slash_and_db2_terminator_preserve_nested_blocks() {
        let sql = "DECLARE n NUMBER := 1;\nBEGIN SELECT q'[a;/]' INTO n FROM DUAL; BEGIN NULL; END; END;\n/\nSELECT 1 FROM DUAL;";
        let parts = split(sql, Oracle).unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].ends_with("END;"));
        assert_eq!(parts[1], "SELECT 1 FROM DUAL;");
        assert!(split("BEGIN NULL; END;", Oracle).is_err());
        assert_eq!(
            super::split_selection("BEGIN NULL; END;", Oracle).unwrap(),
            ["BEGIN NULL; END;"]
        );
        assert!(split("BEGIN ATOMIC VALUES 1; VALUES 2; END;", Db2).is_err());
        assert!(split("BEGIN NOT ATOMIC SELECT 1; SELECT 2; END;", MySql).is_err());
        let parts = split("--#SET TERMINATOR @\nBEGIN ATOMIC VALUES 1; VALUES 2; END@\n--#SET TERMINATOR ;\nVALUES 3;", Db2).unwrap();
        assert_eq!(parts, ["BEGIN ATOMIC VALUES 1; VALUES 2; END", "VALUES 3"]);
    }

    #[test]
    fn sqlite_triggers_and_postgres_dollar_bodies_remain_whole() {
        let sql = "CREATE TEMP TRIGGER tr AFTER INSERT ON t BEGIN INSERT INTO log VALUES (CASE WHEN new.id = 1 THEN 'a;' ELSE 'b' END); UPDATE log SET v = 'done'; END; SELECT 1;";
        let parts = split(sql, Sqlite).unwrap();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].ends_with("END;"));
        assert_eq!(
            split("BEGIN; SELECT 1; ROLLBACK;", Sqlite).unwrap().len(),
            3
        );
        assert!(
            split(
                "CREATE TRIGGER tr AFTER INSERT ON t BEGIN SELECT 1;",
                Sqlite
            )
            .is_err()
        );
        assert_eq!(
            split("DO $$BEGIN RAISE NOTICE 'a;b'; END$$; SELECT 1;", Postgres)
                .unwrap()
                .len(),
            2
        );
        assert!(split("SELECT 'unterminated", Postgres).is_err());
    }

    #[test]
    fn backticks_quote_only_on_mysql_and_sqlite() {
        for dialect in [MySql, Sqlite] {
            assert_eq!(
                split("SELECT `a;b`; SELECT 2;", dialect).unwrap().len(),
                2,
                "{dialect:?}"
            );
        }
        // Elsewhere the server's reading of a backtick is not established: refuse the script.
        for sql in [
            "SELECT ` ' ` ; DROP TABLE t; ` ' ` FROM dual",
            "SELECT 1 `\nGO\nSELECT 2",
        ] {
            for dialect in [SqlServer, Oracle, Db2] {
                assert!(split(sql, dialect).is_err(), "{dialect:?} {sql:?}");
            }
        }
        // Backticks inside literals and comments stay inert.
        for dialect in [SqlServer, Oracle, Db2] {
            assert!(
                split("SELECT '`' FROM t /* ` */ -- `\n;", dialect).is_ok(),
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn sqlserver_line_comment_ends_at_a_carriage_return() {
        // SQL Server ends `--` at CR or LF, so `'\nGO\n'` is one literal in one batch.
        let sql = "SELECT 'a' -- c\r'\nGO\n'";
        assert_eq!(split(sql, SqlServer).unwrap(), vec![sql.to_string()]);
        assert_eq!(
            split("SELECT 1 -- c\r\nGO\nSELECT 2", SqlServer).unwrap(),
            vec!["SELECT 1 -- c".to_string(), "SELECT 2".to_string()]
        );
    }

    #[test]
    fn lone_carriage_return_in_a_line_comment_is_refused_on_oracle_and_db2() {
        for dialect in [Oracle, Db2] {
            assert!(
                split("SELECT 1 FROM t -- c\r; DROP TABLE t;\n", dialect).is_err(),
                "{dialect:?}"
            );
            assert_eq!(
                split("SELECT 1 FROM t; -- c\r\nSELECT 2 FROM t;", dialect)
                    .unwrap()
                    .len(),
                2,
                "{dialect:?}"
            );
        }
        // MySQL and SQLite end `--` comments only at `\n`.
        for dialect in [MySql, Sqlite] {
            assert_eq!(
                split("SELECT 1 -- c\r; SELECT 2\n;", dialect)
                    .unwrap()
                    .len(),
                1,
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn brackets_follow_each_providers_identifier_rules() {
        // SQLite ends `[...]` at the first `]` (tokenize.c `CC_QUOTE2`), so the `;` is code.
        assert_eq!(
            split("SELECT [a]] ; SELECT 2 ]", Sqlite).unwrap(),
            vec!["SELECT [a]] ;".to_string(), "SELECT 2 ]".to_string()]
        );
        // SQL Server reads `]]` as a `]` inside the identifier, so GO is part of the name.
        assert_eq!(split("SELECT [a]]\nGO\n]", SqlServer).unwrap().len(), 1);
        // MySQL, Oracle and Db2 do not quote with brackets.
        for dialect in [MySql, Oracle, Db2] {
            assert_eq!(
                split("SELECT 1 [ FROM t; SELECT 2 ] FROM t;", dialect)
                    .unwrap()
                    .len(),
                2,
                "{dialect:?}"
            );
        }
    }

    #[test]
    fn nul_bytes_are_refused_on_every_provider() {
        for dialect in [MySql, Sqlite, SqlServer, Oracle, Db2, Postgres] {
            for sql in [
                "SELECT 1 -- c\0\n; SELECT 2;",
                "SELECT 1 # c\0\n; SELECT 2;",
                "SELECT '\0';",
                "SELECT 1 /* \0 */;",
                "SELECT 1 \0;",
            ] {
                if dialect == Sqlite && sql.contains('#') {
                    continue;
                }
                assert!(split(sql, dialect).is_err(), "{dialect:?} {sql:?}");
            }
        }
    }
}
