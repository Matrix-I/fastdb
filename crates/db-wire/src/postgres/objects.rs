use super::*;
use crate::objects::{
    DEFINITION_INPUT_LIMIT, DEFINITION_SEARCH_LIMIT, DEFINITION_SOURCE_LIMIT, DefinitionHit,
    DefinitionKind, OBJECT_PAGE_SIZE, ObjectKind, ObjectPage, ObjectSummary,
};
use std::time::Duration;

const DEFINITION_SQL: &str = include_str!("definition_search.sql");
const SEARCH_DEADLINE: Duration = Duration::from_secs(15);
const CANCEL_DEADLINE: Duration = Duration::from_secs(2);

fn discovery(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Sequence => {
            "SELECT c.oid,n.nspname::text,c.relname::text,''::text FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE c.relkind='S'"
        }
        ObjectKind::Routine => {
            "SELECT c.oid,n.nspname::text,c.proname::text,pg_get_function_identity_arguments(c.oid) FROM pg_proc c JOIN pg_namespace n ON n.oid=c.pronamespace WHERE c.prokind IN ('f','p')"
        }
        ObjectKind::Trigger => {
            "SELECT c.oid,n.nspname::text,c.tgname::text,r.relname::text FROM pg_trigger c JOIN pg_class r ON r.oid=c.tgrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE NOT c.tgisinternal"
        }
        ObjectKind::Type => {
            "SELECT c.oid,n.nspname::text,c.typname::text,c.typtype::text FROM pg_type c JOIN pg_namespace n ON n.oid=c.typnamespace WHERE c.typtype IN ('e','d','c','r','m') AND (c.typrelid=0 OR EXISTS(SELECT 1 FROM pg_class r WHERE r.oid=c.typrelid AND r.relkind='c'))"
        }
    }
}

/// None when the qualifier is NULL. Catalog rows come from the query's
/// snapshot, but `pg_get_function_identity_arguments` reads the latest catalog,
/// so a routine dropped after the snapshot has a NULL signature: it no longer
/// exists and is skipped.
fn object_summary(row: &tokio_postgres::Row) -> Option<ObjectSummary> {
    Some(ObjectSummary {
        id: row.get(0),
        schema: row.get(1),
        name: row.get(2),
        qualifier: row.get::<_, Option<String>>(3)?,
    })
}

impl PostgresDriver {
    async fn object_client(&self) -> Result<(Client, SocketGuard)> {
        let (client, task) = Self::connect_with_task(self.config.clone()).await?;
        let guard = SocketGuard(task);
        configure_catalog_read(&client).await?;
        Ok((client, guard))
    }

    pub(super) async fn find_definitions(
        &self,
        schema: &str,
        needle: &str,
        cancel: flume::Receiver<()>,
    ) -> Result<Vec<DefinitionHit>> {
        anyhow::ensure!(
            !schema.is_empty() && schema.len() <= DEFINITION_INPUT_LIMIT,
            "Enter an exact schema name up to {DEFINITION_INPUT_LIMIT} UTF-8 bytes"
        );
        anyhow::ensure!(
            !needle.trim().is_empty() && needle.len() <= DEFINITION_INPUT_LIMIT,
            "Enter search text up to {DEFINITION_INPUT_LIMIT} UTF-8 bytes"
        );
        anyhow::ensure!(
            !schema.contains('\0') && !needle.contains('\0'),
            "Schema and search text cannot contain a NUL character"
        );

        self.run_catalog_search("Definition search", cancel, async |client| {
            query_definitions(client, schema, needle).await
        })
        .await
    }

    pub(super) async fn run_catalog_search<T>(
        &self,
        label: &str,
        cancel: flume::Receiver<()>,
        work: impl for<'a> AsyncFnOnce(&'a Client) -> Result<T>,
    ) -> Result<T> {
        let deadline = tokio::time::sleep(SEARCH_DEADLINE);
        tokio::pin!(deadline);
        let EstablishedConnection {
            client,
            task,
            cancellation,
        } = tokio::select! {
            biased;
            _ = cancel.recv_async() => anyhow::bail!("{label} cancelled"),
            _ = &mut deadline => anyhow::bail!("{label} timed out"),
            result = Self::connect_with_notices(self.config.clone(), Arc::default()) => result?,
        };
        let _socket = SocketGuard(task);
        let reason = tokio::select! {
            biased;
            _ = cancel.recv_async() => "cancelled",
            _ = &mut deadline => "timed out",
            result = async {
                configure_catalog_read(&client).await?;
                work(&client).await
            } => return result,
        };
        match tokio::time::timeout(CANCEL_DEADLINE, cancellation.cancel()).await {
            Ok(Ok(())) => anyhow::bail!("{label} {reason}"),
            Ok(Err(error)) => {
                anyhow::bail!("{label} {reason}. Server cancellation failed: {error}")
            }
            Err(_) => anyhow::bail!("{label} {reason}. Server cancellation timed out"),
        }
    }

    pub(super) async fn object_page(&self, kind: ObjectKind, after: u32) -> Result<ObjectPage> {
        let (client, _guard) = self.object_client().await?;
        let sql = format!(
            "{} AND n.nspname NOT IN ('pg_catalog','information_schema') AND n.nspname NOT LIKE 'pg_toast%' AND c.oid>$1 ORDER BY c.oid LIMIT 101",
            discovery(kind)
        );
        let rows = async {
            crate::sql_observer::observe!(
                "PostgreSQL",
                &sql,
                |query| client.query(query, &[&after]).await,
                |rows| Some(rows.len() as u64)
            )
        }
        .await?;
        let more = rows.len() > OBJECT_PAGE_SIZE;
        let page = &rows[..rows.len().min(OBJECT_PAGE_SIZE)];
        // The cursor follows the last row read, so a row skipped below cannot
        // move the next page backwards or past rows not yet returned.
        let next = more.then(|| page.last().map(|r| r.get(0))).flatten();
        let objects = page.iter().filter_map(object_summary).collect();
        Ok(ObjectPage { objects, next })
    }

    pub(super) async fn read_object_source(
        &self,
        kind: ObjectKind,
        object: &ObjectSummary,
    ) -> Result<String> {
        let (client, _guard) = self.object_client().await?;
        let sql = format!("{} AND c.oid=$1", discovery(kind));
        let current = async {
            crate::sql_observer::observe!(
                "PostgreSQL",
                &sql,
                |query| client.query_opt(query, &[&object.id]).await,
                |row| Some(u64::from(row.is_some()))
            )
        }
        .await?
        .as_ref()
        .and_then(object_summary)
        .ok_or_else(|| anyhow::anyhow!("Object no longer exists; refresh the catalog"))?;
        anyhow::ensure!(current == *object, "Object changed; refresh the catalog");
        let sql = match kind {
            ObjectKind::Routine => "SELECT pg_get_functiondef($1)",
            ObjectKind::Trigger => "SELECT pg_get_triggerdef($1,true)",
            ObjectKind::Sequence => {
                "SELECT format('Type: %s\nStart: %s\nIncrement: %s\nMinimum: %s\nMaximum: %s\nCache: %s\nCycle: %s',format_type(seqtypid,NULL),seqstart,seqincrement,seqmin,seqmax,seqcache,seqcycle) FROM pg_sequence WHERE seqrelid=$1"
            }
            ObjectKind::Type => {
                "SELECT format('Type: %s\nKind: %s\nBase: %s\nNot null: %s\nDefault: %s\nEnum labels: %s',format_type(t.oid,NULL),t.typtype,format_type(NULLIF(t.typbasetype,0),t.typtypmod),t.typnotnull,t.typdefault,(SELECT string_agg(quote_literal(e.enumlabel),', ' ORDER BY e.enumsortorder) FROM pg_enum e WHERE e.enumtypid=t.oid)) FROM pg_type t WHERE t.oid=$1"
            }
        };
        let bounded = format!(
            "SELECT CASE WHEN octet_length(source)<=262144 THEN source END FROM ({sql}) AS definition(source)"
        );
        let row = async {
            crate::sql_observer::observe!(
                "PostgreSQL",
                &bounded,
                |query| client.query_opt(query, &[&object.id]).await,
                |row| Some(u64::from(row.is_some()))
            )
        }
        .await?
        .and_then(|r| r.get::<_, Option<String>>(0));
        row.ok_or_else(|| {
            anyhow::anyhow!("Object source exceeds the 256 KiB viewer limit or is unavailable")
        })
    }
}

async fn configure_catalog_read(client: &Client) -> Result<()> {
    async {
        crate::sql_observer::observe!(
            "PostgreSQL",
            "SET search_path=pg_catalog; SET statement_timeout='10s'; BEGIN READ ONLY ISOLATION LEVEL REPEATABLE READ",
            |query| client.batch_execute(query).await
        )
    }
    .await?;
    Ok(())
}

async fn query_definitions(
    client: &Client,
    schema: &str,
    needle: &str,
) -> Result<Vec<DefinitionHit>> {
    let namespace = client
        .query_opt(
            "SELECT oid, has_schema_privilege(oid, 'USAGE') FROM pg_namespace WHERE nspname = ($1::text)::name AND nspname::text = $1",
            &[&schema],
        )
        .await
        .map_err(|error| anyhow::anyhow!("{}", pg_error_message(&error)))?
        .ok_or_else(|| anyhow::anyhow!("Schema does not exist"))?;
    anyhow::ensure!(namespace.get::<_, bool>(1), "Permission denied for schema");
    let oid: u32 = namespace.get(0);
    let limit = DEFINITION_SEARCH_LIMIT as i64 + 1;
    let rows = client
        .query(
            DEFINITION_SQL,
            &[&oid, &needle, &limit, &DEFINITION_SOURCE_LIMIT],
        )
        .await
        .map_err(|error| anyhow::anyhow!("{}", pg_error_message(&error)))?;

    rows.iter()
        .filter_map(|row| definition_hit(row, schema).transpose())
        .collect()
}

/// Columns: oid, name, kind, qualifier, source. None when the qualifier is
/// NULL: a routine dropped while the search ran has no signature in the latest
/// catalog, and it no longer exists.
fn definition_hit(row: &tokio_postgres::Row, schema: &str) -> Result<Option<DefinitionHit>> {
    let kind = match row.get::<_, &str>(2) {
        "view" => DefinitionKind::View,
        "materialized view" => DefinitionKind::MaterializedView,
        "routine" => DefinitionKind::Routine,
        "trigger" => DefinitionKind::Trigger,
        "rule" => DefinitionKind::Rule,
        "index" => DefinitionKind::Index,
        "constraint" => DefinitionKind::Constraint,
        "policy" => DefinitionKind::Policy,
        "statistics" => DefinitionKind::Statistics,
        _ => anyhow::bail!("Unexpected PostgreSQL definition kind"),
    };
    let Some(qualifier) = row.get::<_, Option<String>>(3) else {
        return Ok(None);
    };
    Ok(Some(DefinitionHit {
        kind,
        object: ObjectSummary {
            id: row.get(0),
            schema: schema.into(),
            name: row.get(1),
            qualifier,
        },
        source: row.get(4),
    }))
}

#[cfg(test)]
mod tests {
    use crate::objects::{DefinitionKind, ObjectSummary};

    /// Runs each query on the live test server and returns its single row,
    /// or None when the FASTDB_TEST_PG_* variables are unset.
    fn live_rows(queries: &[&str]) -> Option<Vec<tokio_postgres::Row>> {
        let Ok(port) = std::env::var("FASTDB_TEST_PG_PORT") else {
            assert!(
                std::env::var_os("FASTDB_REQUIRE_DB_TESTS").is_none(),
                "FASTDB_TEST_PG_PORT required"
            );
            return None;
        };
        crate::get_runtime().block_on(async {
            let mut config = tokio_postgres::Config::new();
            config
                .host(std::env::var("FASTDB_TEST_PG_HOST").unwrap_or_else(|_| "127.0.0.1".into()))
                .port(port.parse().unwrap())
                .dbname("postgres")
                .user(std::env::var("FASTDB_TEST_PG_USER").unwrap_or_else(|_| "postgres".into()))
                .connect_timeout(std::time::Duration::from_secs(5));
            if let Ok(password) = std::env::var("FASTDB_TEST_PG_PASSWORD") {
                config.password(password);
            }
            let (client, connection) = config.connect(tokio_postgres::NoTls).await.unwrap();
            let task = tokio::spawn(connection);
            let mut rows = Vec::new();
            for query in queries {
                rows.push(client.query_one(*query, &[]).await.unwrap());
            }
            drop(client);
            task.abort();
            Some(rows)
        })
    }

    /// A NULL qualifier means the routine vanished after the snapshot: the row
    /// is skipped instead of panicking, and other rows keep their exact values.
    #[test]
    fn object_summary_skips_a_null_qualifier() {
        let Some(rows) = live_rows(&[
            "SELECT 1::oid, 'a'::text, 'b'::text, NULL::text",
            "SELECT 1::oid, 'a'::text, 'b'::text, 'integer'::text",
        ]) else {
            return;
        };
        assert_eq!(super::object_summary(&rows[0]), None);
        assert_eq!(
            super::object_summary(&rows[1]),
            Some(ObjectSummary {
                id: 1,
                schema: "a".into(),
                name: "b".into(),
                qualifier: "integer".into(),
            })
        );
    }

    /// Same as above for definition search rows (oid, name, kind, qualifier,
    /// source); an unknown kind is still an error.
    #[test]
    fn definition_hit_skips_a_null_qualifier() {
        let Some(rows) = live_rows(&[
            "SELECT 1::oid, 'b'::text, 'routine'::text, NULL::text, 'src'::text",
            "SELECT 1::oid, 'b'::text, 'routine'::text, 'integer'::text, 'src'::text",
            "SELECT 1::oid, 'b'::text, 'unknown'::text, ''::text, 'src'::text",
        ]) else {
            return;
        };
        assert!(super::definition_hit(&rows[0], "a").unwrap().is_none());
        let hit = super::definition_hit(&rows[1], "a").unwrap().unwrap();
        assert_eq!(hit.kind, DefinitionKind::Routine);
        assert_eq!(
            hit.object,
            ObjectSummary {
                id: 1,
                schema: "a".into(),
                name: "b".into(),
                qualifier: "integer".into(),
            }
        );
        assert_eq!(hit.source.as_deref(), Some("src"));
        assert!(super::definition_hit(&rows[2], "a").is_err());
    }
}
