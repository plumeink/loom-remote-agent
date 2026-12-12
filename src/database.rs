//! One storage choice for the runtime, catalog, credentials and embedded Core.
//! PostgreSQL schemas are per deployment, never per process or HOME directory.
use loom_core::db::{Connection, Postgres, Result, TransactionBehavior};
use std::{path::Path, sync::OnceLock};

static DATABASE: OnceLock<Postgres> = OnceLock::new();

pub fn configure() -> anyhow::Result<()> {
    let Ok(url) = std::env::var("LOOM_DATABASE_URL") else {
        return Ok(());
    };
    let name = std::env::var("LOOM_NAMESPACE")?;
    anyhow::ensure!(
        !name.trim().is_empty(),
        "LOOM_NAMESPACE is required in cluster mode"
    );
    let pool = Postgres::new(&url, &name)?;
    let mut c = pool.connect()?;
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch(include_str!("postgres.sql"))?;
    tx.commit()?;
    DATABASE
        .set(pool)
        .map_err(|_| anyhow::anyhow!("database already configured"))
}

pub fn cluster() -> std::io::Result<Connection> {
    DATABASE
        .get()
        .ok_or_else(|| std::io::Error::other("shared database unavailable"))?
        .connect()
        .map_err(std::io::Error::other)
}
pub fn shared() -> bool {
    DATABASE.get().is_some()
}
pub fn open(path: impl AsRef<Path>) -> Result<Connection> {
    match DATABASE.get() {
        Some(pool) => Ok(pool.connect()?.dialect(postgres)),
        None => Connection::open(path),
    }
}

// Legacy SQLite queries use scalar JSON paths and positional arguments.
// Keep these host-specific projections out of Core's portable SQL contract.
fn postgres(sql: &str) -> String {
    if sql.starts_with("PRAGMA ") {
        return String::new();
    }
    let mut q = sql.to_owned();
    if q.trim_start().starts_with("INSERT OR IGNORE ") {
        q = q.replacen("INSERT OR IGNORE", "INSERT", 1);
        q.push_str(" ON CONFLICT DO NOTHING");
    }
    for (table, update) in [
        (
            "catalog_diagnostics",
            "(kind,id) DO UPDATE SET details=excluded.details",
        ),
        (
            "oi_last_sync",
            "(instance) DO UPDATE SET succeeded_at=excluded.succeeded_at",
        ),
        (
            "catalog_current",
            "(kind,id) DO UPDATE SET rev=excluded.rev",
        ),
    ] {
        if q.starts_with(&format!("INSERT OR REPLACE INTO {table} ")) {
            q = q.replacen("INSERT OR REPLACE", "INSERT", 1);
            q.push_str(" ON CONFLICT ");
            q.push_str(update);
        }
    }
    q = q
        .replace(
            "max(json_extract(doc,'$.created_at'))",
            "max((doc::jsonb->>'created_at')::bigint)",
        )
        .replace(" BLOB", " BYTEA")
        .replace("document->", "document::jsonb->")
        // Session previews parse the JSON representation, including string quotes.
        .replace("doc -> '$.content'", "(doc::jsonb->'content')::text")
        .replace(
            "generation=generation+1",
            "generation=catalog_refresh.generation+1",
        )
        .replace(
            "WHEN minute=excluded.minute THEN samples+1",
            "WHEN suggestion_usage.minute=excluded.minute THEN suggestion_usage.samples+1",
        )
        .replace(
            "WHERE minute<>excluded.minute OR samples<?",
            "WHERE suggestion_usage.minute<>excluded.minute OR suggestion_usage.samples<?",
        )
        .replace(
            "max(coalesce(doc->>'provider_attempts',0),",
            "greatest(coalesce((doc::jsonb->>'provider_attempts')::bigint,0),",
        )
        .replace(
            "json_group_object(status, n)",
            "coalesce(json_object_agg(status,n),'{}'::json)",
        )
        .replace("json_object(", "json_build_object(")
        .replace(
            "json_extract(doc,'$.receipt_at_ms')",
            "(doc::jsonb->>'receipt_at_ms')::bigint",
        )
        .replace(
            "json_extract(doc,'$.enabled') IS NOT 0",
            "(doc::jsonb->>'enabled')::bool IS DISTINCT FROM false",
        )
        .replace(
            "json_extract(doc,'$.direct_done') IS NOT 1",
            "(doc::jsonb->>'direct_done')::bool IS DISTINCT FROM true",
        )
        .replace(
            "json_set(doc,'$._sequence',seq)",
            "jsonb_set(doc::jsonb,'{_sequence}',to_jsonb(seq))",
        )
        .replace("json_each(?)", "jsonb_array_elements_text(?::jsonb)")
        .replace(
            "json_each(r.doc,'$.inputs') i",
            "jsonb_array_elements(r.doc::jsonb->'inputs') WITH ORDINALITY i(value,key)",
        )
        .replace(
            "json_each(r.doc,'$.transcript') e",
            "jsonb_array_elements(r.doc::jsonb->'transcript') e",
        )
        .replace(
            "doc->>'$.agent_snapshot.context_bytes'",
            "doc::jsonb#>'{agent_snapshot,context_bytes}'",
        )
        .replace("doc->>'$.", "doc->>'")
        .replace("doc->", "doc::jsonb->")
        .replace("(?2 IS NULL OR", "(?2::text IS NULL OR");
    for key in ["admitted_us", "finished_us", "created_at"] {
        q = q.replace(
            &format!("doc::jsonb->>'{key}'"),
            &format!("doc::jsonb->'{key}'"),
        );
    }
    q
}
