use crate::alias::is_word_char;
use crate::schema_cache::SchemaCache;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Keyword,
    Table,
    Column,
    Function,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub detail: String,
    pub kind: CompletionKind,
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "JOIN",
    "INNER JOIN",
    "LEFT JOIN",
    "RIGHT JOIN",
    "ON",
    "GROUP BY",
    "ORDER BY",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "INSERT INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE FROM",
    "CREATE TABLE",
    "DROP TABLE",
    "ALTER TABLE",
    "AS",
    "DISTINCT",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS NULL",
    "IS NOT NULL",
    "UNION ALL",
    "UNION",
    "EXISTS",
    "BETWEEN",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
];

const SQL_FUNCTIONS: &[&str] = &[
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "COALESCE",
    "NULLIF",
    "NOW",
    "LOWER",
    "UPPER",
    "TRIM",
    "LENGTH",
    "SUBSTRING",
    "CONCAT",
    "ROUND",
    "DATE_TRUNC",
];

/// Whether `after_dot` is still the name being typed right after a dot: a bare word or a
/// quoted name not closed yet. Otherwise an earlier dot (`u.id`, `public.users`, `1.5`)
/// would hide every other suggestion for the rest of the script.
fn is_name_in_progress(after_dot: &str) -> bool {
    let close = match after_dot.chars().next() {
        Some(quote @ ('"' | '`')) => quote,
        Some('[') => ']',
        _ => return after_dot.chars().all(is_word_char),
    };
    // A doubled closing quote is an escaped one and does not close the name
    !after_dot[1..]
        .replace(&format!("{close}{close}"), "")
        .contains(close)
}

pub fn get_completions(query: &str, cursor_pos: usize, cache: &SchemaCache) -> Vec<CompletionItem> {
    let prefix = &query[..cursor_pos.min(query.len())];
    let mut items = Vec::new();

    // Check if cursor follows a dot (e.g. `table.`, `users.`)
    if let Some(last_dot_pos) = prefix.rfind('.')
        && let after_dot = &prefix[last_dot_pos + 1..]
        && is_name_in_progress(after_dot)
    {
        // A quoted name ("apiClient" or `apiClient`) loses its closing quote here
        let before_dot = prefix[..last_dot_pos]
            .trim_end()
            .trim_end_matches(['"', '`']);

        // Extract identifier before dot
        let table_ident = before_dot
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .next_back()
            .unwrap_or("");

        if !table_ident.is_empty() {
            // `f.` completes the columns of the table that `f` is an alias of
            let resolved = crate::alias::resolve_alias(query, table_ident);
            let table_ident = resolved.as_deref().unwrap_or(table_ident);
            if let Ok(cols) = cache.search_columns(table_ident, after_dot) {
                for col in cols {
                    items.push(CompletionItem {
                        label: col,
                        detail: format!("Column ({table_ident})"),
                        kind: CompletionKind::Column,
                    });
                }
                return items;
            }
        }
    }

    // Extract current word prefix
    let current_word = prefix
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next_back()
        .unwrap_or("")
        .to_uppercase();

    // Context check: after FROM or JOIN?
    let trimmed_upper = prefix.trim_end().to_uppercase();
    let is_after_from_or_join = trimmed_upper.ends_with("FROM")
        || trimmed_upper.ends_with("JOIN")
        || trimmed_upper.contains("FROM ")
        || trimmed_upper.contains("JOIN ");

    if is_after_from_or_join && let Ok(tables) = cache.search_tables(&current_word.to_lowercase()) {
        for tbl in tables {
            items.push(CompletionItem {
                label: tbl,
                detail: "Table".to_string(),
                kind: CompletionKind::Table,
            });
        }
    }

    // Suggest matching SQL Keywords
    for &kw in SQL_KEYWORDS {
        if current_word.is_empty() || kw.starts_with(&current_word) {
            items.push(CompletionItem {
                label: kw.to_string(),
                detail: "Keyword".to_string(),
                kind: CompletionKind::Keyword,
            });
        }
    }

    // Suggest matching SQL Functions
    for &func in SQL_FUNCTIONS {
        if current_word.is_empty() || func.starts_with(&current_word) {
            items.push(CompletionItem {
                label: format!("{func}()"),
                detail: "Function".to_string(),
                kind: CompletionKind::Function,
            });
        }
    }

    // Suggest general table names
    if !is_after_from_or_join && let Ok(tables) = cache.search_tables(&current_word.to_lowercase())
    {
        for tbl in tables {
            items.push(CompletionItem {
                label: tbl,
                detail: "Table".to_string(),
                kind: CompletionKind::Table,
            });
        }
    }

    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_completion_keywords_and_tables() {
        let cache = SchemaCache::new().unwrap();
        cache
            .add_table("public", "customers", "BASE TABLE")
            .unwrap();
        cache
            .add_column("public", "customers", "email", "varchar", false)
            .unwrap();

        // 1. Keyword completion
        let res = get_completions("SEL", 3, &cache);
        assert!(res.iter().any(|item| item.label == "SELECT"));

        // 2. Table completion after FROM
        let res2 = get_completions("SELECT * FROM cust", 18, &cache);
        assert!(res2.iter().any(|item| item.label == "customers"));

        // 3. Column completion after dot
        let res3 = get_completions("SELECT customers.", 17, &cache);
        assert!(res3.iter().any(|item| item.label == "email"));
    }

    #[test]
    fn test_column_completion_through_a_table_alias() {
        let cache = SchemaCache::new().unwrap();
        cache
            .add_table("public", "featureFlag", "BASE TABLE")
            .unwrap();
        cache
            .add_column("public", "featureFlag", "flagName", "varchar", false)
            .unwrap();

        let sql = "SELECT * FROM \"featureFlag\" f WHERE f.";
        let res = get_completions(sql, sql.len(), &cache);
        assert!(
            res.iter()
                .any(|item| item.label == "flagName" && item.kind == CompletionKind::Column)
        );
    }

    #[test]
    fn test_column_completion_after_a_quoted_table() {
        let cache = SchemaCache::new().unwrap();
        cache
            .add_table("public", "apiClient", "BASE TABLE")
            .unwrap();
        cache
            .add_column("public", "apiClient", "clientId", "varchar", false)
            .unwrap();

        for sql in [
            "SELECT \"apiClient\".",
            "SELECT `apiClient`.",
            "SELECT \"apiClient\".cli",
        ] {
            let res = get_completions(sql, sql.len(), &cache);
            assert!(res.iter().any(|item| item.label == "clientId"), "{sql}");
        }
    }

    fn users_cache() -> SchemaCache {
        let cache = SchemaCache::new().unwrap();
        cache.add_table("public", "users", "BASE TABLE").unwrap();
        for column in ["id", "flagName", "a$b"] {
            cache
                .add_column("public", "users", column, "varchar", false)
                .unwrap();
        }
        cache
    }

    /// Suggestions with the caret at the end of `sql`
    fn complete(sql: &str) -> Vec<(CompletionKind, String)> {
        get_completions(sql, sql.len(), &users_cache())
            .into_iter()
            .map(|item| (item.kind, item.label))
            .collect()
    }

    fn assert_suggests(sql: &str, kind: CompletionKind, label: &str) {
        let items = complete(sql);
        assert!(
            items.contains(&(kind, label.to_string())),
            "{sql:?} should suggest {label}, got {items:?}"
        );
    }

    #[test]
    fn test_keywords_after_an_earlier_dot() {
        for (sql, keyword) in [
            ("SELECT u.id FROM users u; SEL", "SELECT"),
            ("SELECT * FROM public.users; SEL", "SELECT"),
            ("SELECT * FROM t WHERE x > 1.5 AN", "AND"),
        ] {
            assert_suggests(sql, CompletionKind::Keyword, keyword);
        }
    }

    #[test]
    fn test_functions_after_an_earlier_dot() {
        for sql in [
            "SELECT u.id FROM users u; SELECT COU",
            "SELECT * FROM public.users; SELECT COU",
            "SELECT 1.5, COU",
        ] {
            assert_suggests(sql, CompletionKind::Function, "COUNT()");
        }
    }

    #[test]
    fn test_tables_after_an_earlier_dot() {
        for sql in [
            "SELECT u.id FROM users u; SELECT * FROM use",
            "SELECT * FROM public.users; SELECT * FROM use",
            "SELECT 1.5 FROM use",
        ] {
            assert_suggests(sql, CompletionKind::Table, "users");
        }
    }

    #[test]
    fn test_keywords_after_a_finished_quoted_column() {
        for sql in [
            "SELECT * FROM users u WHERE u.\"id\" AN",
            "SELECT * FROM users u WHERE u.[id] AN",
        ] {
            assert_suggests(sql, CompletionKind::Keyword, "AND");
        }
    }

    #[test]
    fn test_only_columns_right_after_a_dot() {
        let columns = |labels: &[&str]| -> Vec<(CompletionKind, String)> {
            labels
                .iter()
                .map(|label| (CompletionKind::Column, label.to_string()))
                .collect()
        };
        for (sql, expected) in [
            (
                "SELECT * FROM users u WHERE u.",
                columns(&["a$b", "flagName", "id"]),
            ),
            ("SELECT * FROM users u WHERE u.fl", columns(&["flagName"])),
            (
                "SELECT x.id FROM public.t x; SELECT * FROM users u WHERE u.fl",
                columns(&["flagName"]),
            ),
            ("SELECT \"users\".fl", columns(&["flagName"])),
            ("SELECT * FROM users t WHERE t.a$", columns(&["a$b"])),
        ] {
            assert_eq!(complete(sql), expected, "{sql}");
        }
    }

    #[test]
    fn test_unfinished_quoted_column_suggests_nothing_else() {
        for sql in [
            "SELECT * FROM users u WHERE u.\"fl",
            "SELECT * FROM users u WHERE u.`fl",
            "SELECT * FROM users u WHERE u.\"flag name",
            "SELECT * FROM users u WHERE u.\"a\"\"b",
            "SELECT * FROM users u WHERE u.[sel",
            "SELECT * FROM users u WHERE u.[a]]sel",
        ] {
            assert_eq!(complete(sql), vec![], "{sql}");
        }
    }
}
