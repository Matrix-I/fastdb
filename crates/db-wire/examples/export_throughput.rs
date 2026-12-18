//! Export throughput over an in-memory result large enough to spill to disk (P2-03
//! before/after measurement). Run with:
//! `cargo run --release -p db-wire --example export_throughput`
use std::io::{self, Write};
use std::time::Instant;

use anyhow::{Result, ensure};
use db_wire::DbDriverKind;
use db_wire::export::{export_to_csv_rows, export_to_sql_inserts_for_target};
use db_wire::sql::SqlDialect;
use mem_engine::{ColumnMeta, DataType, QueryResultPager};
use serde_json::json;

const ROWS: u64 = 200_000;
const COLUMNS: usize = 20;
const RUNS: usize = 5;
const SQL_BATCH: usize = 100;

/// Counts written bytes, so the export is not optimized away and its size is checked
struct CountingSink(u64);

impl Write for CountingSink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len() as u64;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Same cell shape as the desktop benchmark: 36-byte text, NULL every 17 cells.
/// About 150 MB of cells, so most pages are spilled under the 64 MiB default budget.
fn pager() -> Result<QueryResultPager> {
    let columns: Vec<ColumnMeta> = (0..COLUMNS)
        .map(|c| ColumnMeta::new(format!("c{c}"), DataType::Text))
        .collect();
    let pager = QueryResultPager::new(columns)?;
    for row in 0..ROWS {
        let cells: Vec<Option<String>> = (0..COLUMNS)
            .map(|c| {
                (!(row as usize + c).is_multiple_of(17))
                    .then(|| format!("{row:08}-{c:02}-abcdefghijklmnopqrstuvwx"))
            })
            .collect();
        pager.append_row(cells)?;
    }
    Ok(pager)
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

/// Median milliseconds over `RUNS` exports, and the bytes one export writes
fn measure(mut export: impl FnMut(&mut CountingSink) -> Result<u64>) -> Result<(f64, u64)> {
    let mut samples = Vec::with_capacity(RUNS);
    let mut bytes = 0;
    for _ in 0..RUNS {
        let mut sink = CountingSink(0);
        let start = Instant::now();
        let rows = export(&mut sink)?;
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        ensure!(rows == ROWS, "exported {rows} of {ROWS} rows");
        bytes = sink.0;
    }
    Ok((median(samples), bytes))
}

fn main() -> Result<()> {
    let pager = pager()?;
    let dialect = SqlDialect(DbDriverKind::Postgres);
    let target = dialect.quote_ident("t");
    let (csv_ms, csv_bytes) = measure(|sink| export_to_csv_rows(&pager, sink, ROWS))?;
    let (sql_ms, sql_bytes) = measure(|sink| {
        export_to_sql_inserts_for_target(&target, dialect, &pager, sink, SQL_BATCH, ROWS)
    })?;
    println!(
        "{}",
        json!({
            "rows": ROWS,
            "columns": COLUMNS,
            "runs": RUNS,
            "csv_ms": csv_ms,
            "csv_bytes": csv_bytes,
            "sql_ms": sql_ms,
            "sql_bytes": sql_bytes,
        })
    );
    Ok(())
}
