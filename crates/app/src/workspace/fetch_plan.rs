use super::tab_state::script_fetch_query;
use super::*;
use db_wire::sql::{SqlDialect, quote_ident, table_page_suffix};
impl Workspace {
    /// SQL of the first fetch for a tab, as shown in the "SQL" dialog
    pub fn build_query_for_tab(&self, tab_idx: usize) -> String {
        self.build_fetch_query(tab_idx, 0).0
    }

    /// SQL reading one chunk of `fetch.size` rows starting at `offset`, and whether it is
    /// limited by the fetch size (false for raw SQL or a filter with its own LIMIT)
    pub(super) fn build_fetch_query(&self, tab_idx: usize, offset: u64) -> (String, bool) {
        let tab = match self.tabs.get(tab_idx) {
            Some(t) => t,
            None => return ("SELECT 1;".to_string(), false),
        };

        let schema = tab.schema_name.as_deref().unwrap_or("public");
        let table = match tab.table_name.as_deref() {
            Some(t) if !t.is_empty() => t,
            _ => {
                return if self.tab_provider(tab_idx).uses_odbc() {
                    // Execute vendor SQL as written: CTEs, TOP and PL/SQL are not LIMIT dialects.
                    (
                        tab.current_result.script_sql.clone().unwrap_or_default(),
                        false,
                    )
                } else {
                    script_fetch_query(tab, offset)
                };
            }
        };

        let target = SqlDialect(self.tab_provider(tab_idx)).qualified_table(schema, table);

        let filter = tab.filter_sql.trim();
        let (has_order, has_limit) = filter_paging(filter, self.tab_provider(tab_idx));
        // A filter that orders or limits its rows itself already ends the statement,
        // so the header ordering cannot be appended after it
        let order_suffix = if has_order || has_limit {
            String::new()
        } else {
            let mut keys = tab.current_result.grid.ordering.clone();
            if !keys.is_empty()
                && let Some(columns) = self
                    .tab_session(tab_idx)
                    .table_columns
                    .get(&(schema.to_owned(), table.to_owned()))
            {
                for column in columns.iter().filter(|column| column.is_primary_key) {
                    if !keys.iter().any(|key| key.column == column.name) {
                        keys.push(ui_grid::ColumnOrder {
                            column: column.name.clone(),
                            descending: false,
                        });
                    }
                }
            }
            order_suffix(self.tab_provider(tab_idx), &keys)
        };

        let limit_suffix = table_page_suffix(
            self.tab_provider(tab_idx),
            tab.current_result.fetch.size,
            offset,
            !order_suffix.is_empty() || has_order,
        );

        if filter.is_empty() {
            (
                format!("SELECT * FROM {}{}{};", target, order_suffix, limit_suffix),
                true,
            )
        } else {
            // A filter with its own LIMIT decides the row count, so it is not fetched in chunks
            let paged = !has_limit;
            let limit_suffix = if paged { limit_suffix.as_str() } else { "" };

            let sql = filtered_select(
                self.tab_provider(tab_idx),
                &target,
                filter,
                &order_suffix,
                limit_suffix,
            );
            (sql, paged)
        }
    }
}

/// Whether the filter orders or pages its rows itself. Where the provider's lexing is unknown
/// (`filter_clauses` returns `None`) neither is assumed: the fetch stays paged, and a filter that
/// really pages fails on the server instead of silently reading the whole table.
fn filter_paging(filter: &str, provider: DbDriverKind) -> (bool, bool) {
    sql_intel::filter_clauses(filter, super::sql_script::script_dialect(provider))
        .map_or((false, false), |c| {
            (c.order_by, c.limit || c.offset || c.fetch)
        })
}

/// The filter after its leading comments, so a clause keyword behind them is still found. Where
/// the provider's comment reading is unknown the whole filter is used, as before.
pub(super) fn filter_code(filter: &str, provider: DbDriverKind) -> &str {
    let dialect = super::sql_script::script_dialect(provider);
    sql_intel::vendor_script::skip_leading_comments(filter, dialect).unwrap_or(filter)
}

/// The clause keyword the filter starts with, after its leading comments, as a whole word
/// (`having_children` is a condition, not `HAVING`). Where the provider's comment reading is
/// unknown the comments are not skipped, so the filter reads as a condition.
pub(super) fn leading_clause(filter: &str, provider: DbDriverKind) -> Option<&'static str> {
    let dialect = super::sql_script::script_dialect(provider);
    fn skip(text: &str, dialect: sql_intel::vendor_script::ScriptDialect) -> &str {
        sql_intel::vendor_script::skip_leading_comments(text, dialect).unwrap_or(text)
    }
    fn word(text: &str) -> (String, &str) {
        let end = text
            .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
            .unwrap_or(text.len());
        (text[..end].to_ascii_uppercase(), &text[end..])
    }
    let (first, rest) = word(skip(filter.trim(), dialect));
    match first.as_str() {
        "WHERE" => Some("WHERE"),
        "HAVING" => Some("HAVING"),
        "LIMIT" => Some("LIMIT"),
        "OFFSET" => Some("OFFSET"),
        "FETCH" => Some("FETCH"),
        "ORDER" if word(skip(rest, dialect)).0 == "BY" => Some("ORDER BY"),
        "GROUP" if word(skip(rest, dialect)).0 == "BY" => Some("GROUP BY"),
        _ => None,
    }
}

/// Why a table tab's filter cannot be fetched, checked before its first and every next page.
/// A filter ending inside a comment or literal would swallow the appended order and page
/// suffix (SQLite ends an open block comment at the end of input), so every page would read
/// the whole table.
fn filter_refusal(filter: &str, provider: DbDriverKind) -> Option<&'static str> {
    let dialect = super::sql_script::script_dialect(provider);
    (sql_intel::read_filter(filter.trim(), dialect) == sql_intel::FilterReading::Unterminated)
        .then_some("The filter ends inside an unterminated comment, string or quoted name; close it before running")
}

impl Workspace {
    /// `filter_refusal` for a table tab; script tabs have no filter.
    pub(super) fn table_filter_refusal(&self, tab_idx: usize) -> Option<&'static str> {
        let tab = self.tabs.get(tab_idx)?;
        tab.table_name.as_ref()?;
        filter_refusal(&tab.filter_sql, self.tab_provider(tab_idx))
    }
}

/// The suffixes start on a new line so a filter ending in a line comment cannot comment them out.
fn filtered_select(
    provider: DbDriverKind,
    target: &str,
    filter: &str,
    order_suffix: &str,
    limit_suffix: &str,
) -> String {
    let keyword = if leading_clause(filter, provider).is_some() {
        ""
    } else {
        "WHERE "
    };
    let tail = format!("{order_suffix}{limit_suffix}");
    let separator = if tail.is_empty() { "" } else { "\n" };
    format!("SELECT * FROM {target} {keyword}{filter}{separator}{tail};")
}

fn order_suffix(provider: DbDriverKind, keys: &[ui_grid::ColumnOrder]) -> String {
    if keys.is_empty() {
        return String::new();
    }
    let fields = keys
        .iter()
        .map(|key| {
            format!(
                "{} {}",
                quote_ident(provider, &key.column),
                if key.descending { "DESC" } else { "ASC" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(" ORDER BY {fields}")
}

#[cfg(test)]
mod provider_tests {
    use super::{quote_ident, table_page_suffix};
    use db_wire::DbDriverKind;

    #[test]
    fn sqlite_composite_sort_and_filter_use_the_requested_priority() {
        use db_wire::{DatabaseDriver, SqliteDriver};
        let keys = [
            ui_grid::ColumnOrder {
                column: "group".into(),
                descending: false,
            },
            ui_grid::ColumnOrder {
                column: "rank".into(),
                descending: true,
            },
        ];
        let suffix = super::order_suffix(DbDriverKind::Sqlite, &keys);
        assert_eq!(suffix, " ORDER BY \"group\" ASC, \"rank\" DESC");
        db_wire::get_runtime().block_on(async {
            let driver = SqliteDriver::new_memory();
            driver.execute_query("CREATE TABLE entries (id INTEGER PRIMARY KEY, \"group\" INTEGER, rank INTEGER)").await.unwrap();
            driver.execute_query("INSERT INTO entries VALUES (1, 2, 8), (2, 1, 1), (3, 1, 7), (4, 1, 0)").await.unwrap();
            let (pager, _, _) = driver.execute_query(&format!("SELECT id FROM entries WHERE rank > 0{suffix} LIMIT 2")).await.unwrap();
            assert_eq!(pager.total_rows(), 2);
            assert_eq!(pager.get_cell(0, 0).unwrap(), b"3");
            assert_eq!(pager.get_cell(1, 0).unwrap(), b"2");
        });
    }

    #[test]
    fn enterprise_table_paging_uses_vendor_syntax() {
        assert_eq!(
            table_page_suffix(DbDriverKind::SqlServer, 50, 100, false),
            " ORDER BY (SELECT NULL) OFFSET 100 ROWS FETCH NEXT 50 ROWS ONLY"
        );
        assert_eq!(
            table_page_suffix(DbDriverKind::SqlServer, 50, 0, true),
            " OFFSET 0 ROWS FETCH NEXT 50 ROWS ONLY"
        );
        for kind in [DbDriverKind::Oracle, DbDriverKind::Db2] {
            assert_eq!(
                table_page_suffix(kind, 50, 100, false),
                " OFFSET 100 ROWS FETCH NEXT 50 ROWS ONLY"
            );
            assert_eq!(quote_ident(kind, "a\"b"), "\"a\"\"b\"");
        }
    }

    #[test]
    fn mariadb_uses_mysql_identifier_quoting() {
        assert_eq!(
            quote_ident(DbDriverKind::MariaDb, "user`name"),
            "`user``name`"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{filter_paging, filter_refusal, filtered_select};
    use db_wire::DbDriverKind::*;

    #[test]
    fn unknown_lexing_keeps_the_fetch_paged() {
        // `filter_clauses` returns None for each of these; a word inside a literal or comment
        // must not count as the filter's own paging.
        for (provider, filter) in [
            (Oracle, "name = q'[x FETCH y]'"),
            (Db2, "x = 1 /* a /* LIMIT 1 */ */"),
            (SqlServer, "x = `a` -- OFFSET"),
            (MySql, "x = 1 --OFFSET"),
        ] {
            assert_eq!(filter_paging(filter, provider), (false, false), "{filter}");
        }
        assert_eq!(filter_paging("x = 1 LIMIT 5", Postgres), (false, true));
        assert_eq!(filter_paging("ORDER BY id", Postgres), (true, false));
    }

    #[test]
    fn a_filter_ending_inside_a_comment_or_literal_is_refused() {
        // SQLite ends an open block comment at the end of input, so the page suffix would be
        // swallowed and every page would read the whole table.
        use db_wire::{DatabaseDriver, SqliteDriver};
        let sql = filtered_select(Postgres, "t", "id > 0 /* note", "", " LIMIT 1");
        db_wire::get_runtime().block_on(async {
            let driver = SqliteDriver::new_memory();
            driver
                .execute_query("CREATE TABLE t (id INTEGER)")
                .await
                .unwrap();
            driver
                .execute_query("INSERT INTO t VALUES (1), (2), (3)")
                .await
                .unwrap();
            let (pager, _, _) = driver.execute_query(&sql).await.unwrap();
            assert_eq!(pager.total_rows(), 3);
        });
        for provider in [Postgres, MySql, Sqlite, SqlServer, Oracle, Db2] {
            for filter in ["id > 0 /* note", "name = 'abc", "id > 0 /* see /* old note"] {
                assert!(
                    filter_refusal(filter, provider).is_some(),
                    "{provider:?} {filter}"
                );
            }
            assert_eq!(filter_refusal("id > 0 /* note */", provider), None);
            assert_eq!(filter_refusal("", provider), None);
        }
        // An unknown reading is left to the server.
        assert_eq!(filter_refusal("x = q'[it's]'", Oracle), None);
        assert_eq!(filter_refusal("x = 1 /* a /* b */", Sqlite), None);
    }

    #[test]
    fn a_filter_ordering_by_itself_gets_one_order_by_despite_a_backslash() {
        for provider in [SqlServer, Sqlite, Oracle, Db2, Postgres, MySql] {
            let filter = r"path = 'C:\temp' ORDER BY id";
            let (has_order, has_limit) = filter_paging(filter, provider);
            assert_eq!((has_order, has_limit), (true, false), "{provider:?}");
            let suffix = db_wire::sql::table_page_suffix(provider, 50, 0, has_order);
            let sql = filtered_select(Postgres, "t", filter, "", &suffix);
            assert_eq!(sql.matches("ORDER BY").count(), 1, "{sql}");
        }
    }

    #[test]
    fn a_filter_starting_with_a_comment_keeps_its_own_clause_keyword() {
        for provider in [Postgres, MySql, Sqlite, SqlServer, Oracle, Db2] {
            assert_eq!(
                filtered_select(provider, "t", "-- c\nWHERE x = 1", "", ""),
                "SELECT * FROM t -- c\nWHERE x = 1;"
            );
            assert_eq!(
                filtered_select(provider, "t", "/* c */ ORDER BY id", "", " LIMIT 5"),
                "SELECT * FROM t /* c */ ORDER BY id\n LIMIT 5;"
            );
        }
        // MySQL reads `--c` as code, so the filter is a condition.
        assert_eq!(
            filtered_select(MySql, "t", "--c\nWHERE x = 1", "", ""),
            "SELECT * FROM t WHERE --c\nWHERE x = 1;"
        );
        // SQLite ends the comment only at LF: the WHERE after a lone CR is commented out.
        assert_eq!(
            filtered_select(Sqlite, "t", "-- c\rWHERE x = 1\nx = 2", "", ""),
            "SELECT * FROM t WHERE -- c\rWHERE x = 1\nx = 2;"
        );
    }

    #[test]
    fn only_a_whole_clause_keyword_starts_the_filter_clause() {
        for clause in [
            "WHERE x = 1",
            "where(x = 1)",
            "ORDER BY id",
            "order\n  by id",
            "GROUP BY id",
            "HAVING count(*) > 1",
            "LIMIT 5",
            "OFFSET 5",
            "FETCH FIRST 5 ROWS ONLY",
        ] {
            assert_eq!(
                filtered_select(Postgres, "t", clause, "", ""),
                format!("SELECT * FROM t {clause};")
            );
        }
        // Columns that merely start with a keyword are conditions, not clauses.
        for condition in [
            "having_children",
            "where_flag = 1",
            "order_id > 5",
            "group_id = 2",
            "limit_x < 3",
            "offset_ms = 0",
            "fetched",
            "ORDER BYTES = 1",
        ] {
            assert_eq!(
                filtered_select(Postgres, "t", condition, "", " LIMIT 200"),
                format!("SELECT * FROM t WHERE {condition}\n LIMIT 200;")
            );
        }
    }

    #[test]
    fn suffixes_survive_a_filter_ending_in_a_line_comment() {
        let sql = filtered_select(Postgres, "t", "x = 1 -- note", " ORDER BY id", " LIMIT 10");
        assert_eq!(
            sql,
            "SELECT * FROM t WHERE x = 1 -- note\n ORDER BY id LIMIT 10;"
        );
        let sql = filtered_select(Postgres, "t", "ORDER BY id", "", " LIMIT 10");
        assert_eq!(sql, "SELECT * FROM t ORDER BY id\n LIMIT 10;");
        assert_eq!(
            filtered_select(Postgres, "t", "x = 1", "", ""),
            "SELECT * FROM t WHERE x = 1;"
        );
    }
}
