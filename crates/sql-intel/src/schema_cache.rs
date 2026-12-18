use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use std::sync::Mutex;

pub struct SchemaCache {
    conn: Mutex<Connection>,
}

/// One table for `SchemaCache::replace_all`
pub struct CachedTable<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    pub table_type: &'a str,
}

/// One column for `SchemaCache::replace_all`
pub struct CachedColumn<'a> {
    pub schema: &'a str,
    pub table: &'a str,
    pub column: &'a str,
    pub data_type: &'a str,
    pub is_pk: bool,
}

impl SchemaCache {
    pub fn new() -> Result<Self> {
        let conn = Connection::open_in_memory()
            .context("Failed to open SQLite in-memory database for SchemaCache")?;

        conn.execute_batch(
            r#"
            CREATE TABLE tables (
                schema_name TEXT NOT NULL,
                table_name TEXT NOT NULL,
                table_type TEXT NOT NULL,
                PRIMARY KEY (schema_name, table_name)
            );

            CREATE TABLE columns (
                schema_name TEXT NOT NULL,
                table_name TEXT NOT NULL,
                column_name TEXT NOT NULL,
                data_type TEXT NOT NULL,
                is_pk INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (schema_name, table_name, column_name)
            );

            CREATE INDEX idx_tables_name ON tables (table_name);
            CREATE INDEX idx_columns_table ON columns (table_name, column_name);
            "#,
        )?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn add_table(&self, schema: &str, table: &str, table_type: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO tables (schema_name, table_name, table_type) VALUES (?1, ?2, ?3);",
            params![schema, table, table_type],
        )?;
        Ok(())
    }

    pub fn add_column(
        &self,
        schema: &str,
        table: &str,
        column: &str,
        data_type: &str,
        is_pk: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO columns (schema_name, table_name, column_name, data_type, is_pk) VALUES (?1, ?2, ?3, ?4, ?5);",
            params![schema, table, column, data_type, if is_pk { 1 } else { 0 }],
        )?;
        Ok(())
    }

    pub fn search_tables(&self, prefix: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let pattern = format!("{}%", prefix);
        let mut stmt = conn.prepare(
            "SELECT table_name FROM tables WHERE table_name LIKE ?1 ORDER BY table_name LIMIT 50;",
        )?;

        let rows = stmt.query_map(params![pattern], |row| row.get(0))?;
        let mut results = Vec::new();
        for r in rows {
            results.push(r?);
        }
        Ok(results)
    }

    pub fn search_columns(&self, table: &str, prefix: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let pattern = format!("{}%", prefix);
        let mut results = Vec::new();
        if table.is_empty() {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT column_name FROM columns WHERE column_name LIKE ?1 ORDER BY column_name LIMIT 50;",
            )?;
            let rows = stmt.query_map(params![pattern], |row| row.get(0))?;
            for r in rows {
                results.push(r?);
            }
        } else {
            let mut stmt = conn.prepare(
                "SELECT column_name FROM columns WHERE table_name = ?1 AND column_name LIKE ?2 ORDER BY column_name LIMIT 50;",
            )?;
            let rows = stmt.query_map(params![table, pattern], |row| row.get(0))?;
            for r in rows {
                results.push(r?);
            }
        }
        Ok(results)
    }

    pub fn clear(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch("DELETE FROM tables; DELETE FROM columns;")?;
        Ok(())
    }

    /// Replaces every cached table and column in one transaction under one lock: much
    /// faster than per-row inserts, and an error keeps the previous schema (the
    /// uncommitted transaction rolls back when dropped)
    pub fn replace_all<'a>(
        &self,
        tables: impl IntoIterator<Item = CachedTable<'a>>,
        columns: impl IntoIterator<Item = CachedColumn<'a>>,
    ) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        tx.execute_batch("DELETE FROM tables; DELETE FROM columns;")?;
        {
            let mut insert_table = tx.prepare(
                "INSERT OR REPLACE INTO tables (schema_name, table_name, table_type) VALUES (?1, ?2, ?3);",
            )?;
            for t in tables {
                insert_table.execute(params![t.schema, t.table, t.table_type])?;
            }
            let mut insert_column = tx.prepare(
                "INSERT OR REPLACE INTO columns (schema_name, table_name, column_name, data_type, is_pk) VALUES (?1, ?2, ?3, ?4, ?5);",
            )?;
            for c in columns {
                insert_column.execute(params![
                    c.schema,
                    c.table,
                    c.column,
                    c.data_type,
                    if c.is_pk { 1 } else { 0 }
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_schema_cache_queries() {
        let cache = SchemaCache::new().unwrap();
        cache.add_table("public", "users", "BASE TABLE").unwrap();
        cache.add_table("public", "orders", "BASE TABLE").unwrap();

        cache
            .add_column("public", "users", "id", "int", true)
            .unwrap();
        cache
            .add_column("public", "users", "email", "varchar", false)
            .unwrap();
        cache
            .add_column("public", "orders", "total", "numeric", false)
            .unwrap();

        let tables = cache.search_tables("us").unwrap();
        assert_eq!(tables, vec!["users"]);

        let cols = cache.search_columns("users", "em").unwrap();
        assert_eq!(cols, vec!["email"]);

        let all_cols = cache.search_columns("users", "").unwrap();
        assert_eq!(all_cols.len(), 2);
    }

    fn table<'a>(table: &'a str) -> CachedTable<'a> {
        CachedTable {
            schema: "public",
            table,
            table_type: "BASE TABLE",
        }
    }

    fn column<'a>(table: &'a str, column: &'a str) -> CachedColumn<'a> {
        CachedColumn {
            schema: "public",
            table,
            column,
            data_type: "varchar",
            is_pk: false,
        }
    }

    #[test]
    fn replace_all_loads_tables_and_their_columns() {
        let cache = SchemaCache::new().unwrap();
        cache
            .replace_all(
                [table("users"), table("orders")],
                [
                    column("users", "email"),
                    column("users", "id"),
                    column("orders", "total"),
                ],
            )
            .unwrap();
        assert_eq!(cache.search_tables("").unwrap(), vec!["orders", "users"]);
        assert_eq!(
            cache.search_columns("users", "").unwrap(),
            vec!["email", "id"]
        );
        assert_eq!(cache.search_columns("orders", "to").unwrap(), vec!["total"]);
    }

    #[test]
    fn replace_all_drops_tables_from_the_previous_load() {
        let cache = SchemaCache::new().unwrap();
        cache.add_table("public", "old", "BASE TABLE").unwrap();
        cache
            .add_column("public", "old", "gone", "int", false)
            .unwrap();
        cache
            .replace_all(
                [table("new"), table("new")],
                [column("new", "a"), column("new", "a")],
            )
            .unwrap();
        assert_eq!(cache.search_tables("").unwrap(), vec!["new"]);
        assert_eq!(cache.search_columns("", "").unwrap(), vec!["a"]);

        cache.replace_all([], []).unwrap();
        assert!(cache.search_tables("").unwrap().is_empty());
        assert!(cache.search_columns("", "").unwrap().is_empty());
    }

    #[test]
    fn a_failed_replace_all_keeps_the_previous_schema() {
        let cache = SchemaCache::new().unwrap();
        cache.replace_all([table("kept")], []).unwrap();
        // Break the transaction: its DELETE FROM columns fails on the dropped table
        cache
            .conn
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE columns;")
            .unwrap();
        assert!(
            cache
                .replace_all([table("new")], [column("new", "a")])
                .is_err()
        );
        assert_eq!(cache.search_tables("").unwrap(), vec!["kept"]);
    }
}
