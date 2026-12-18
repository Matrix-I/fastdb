//! Autocomplete schema-cache reload time at the PostgreSQL benchmark fixture's size
//! and a larger schema (P3-02 before/after measurement). Run with:
//! `cargo run --release -p sql-intel --example schema_cache_load`
use std::time::Instant;

use anyhow::Result;
use sql_intel::SchemaCache;

const RUNS: usize = 3;

struct Schema {
    tables: Vec<(String, String)>,
    columns: Vec<(String, String, String, bool)>,
}

/// `tables` tables spread over 20 schemas, each with `cols` varchar columns
fn schema(tables: usize, cols: usize) -> Schema {
    let tables: Vec<(String, String)> = (0..tables)
        .map(|t| (format!("s{:02}", t % 20), format!("table_{t:05}")))
        .collect();
    let columns = tables
        .iter()
        .flat_map(|(schema, table)| {
            (0..cols).map(move |c| (schema.clone(), table.clone(), format!("col_{c:03}"), c == 0))
        })
        .collect();
    Schema { tables, columns }
}

/// The reload `apply_schema_metadata_for` performed before P3-02: one autocommit
/// insert per row
fn per_row(cache: &SchemaCache, schema: &Schema) -> Result<()> {
    cache.clear()?;
    for (s, t) in &schema.tables {
        cache.add_table(s, t, "BASE TABLE")?;
    }
    for (s, t, c, pk) in &schema.columns {
        cache.add_column(s, t, c, "varchar", *pk)?;
    }
    Ok(())
}

/// The reload after P3-02: one transaction
fn bulk(cache: &SchemaCache, schema: &Schema) -> Result<()> {
    cache.replace_all(
        schema.tables.iter().map(|(s, t)| sql_intel::CachedTable {
            schema: s,
            table: t,
            table_type: "BASE TABLE",
        }),
        schema
            .columns
            .iter()
            .map(|(s, t, c, pk)| sql_intel::CachedColumn {
                schema: s,
                table: t,
                column: c,
                data_type: "varchar",
                is_pk: *pk,
            }),
    )
}

/// Milliseconds for each of `RUNS` reloads
fn runs(mut reload: impl FnMut() -> Result<()>) -> Result<Vec<String>> {
    (0..RUNS)
        .map(|_| {
            let start = Instant::now();
            reload()?;
            Ok(format!("{:.1}", start.elapsed().as_secs_f64() * 1000.0))
        })
        .collect()
}

fn main() -> Result<()> {
    for (tables, cols) in [(2_000, 5), (10_000, 10)] {
        let schema = schema(tables, cols);
        let cache = SchemaCache::new()?;
        let ms = runs(|| per_row(&cache, &schema))?;
        println!("{tables} x {cols} per-row ms: {}", ms.join(", "));
        let ms = runs(|| bulk(&cache, &schema))?;
        println!("{tables} x {cols} bulk ms: {}", ms.join(", "));
    }
    Ok(())
}
