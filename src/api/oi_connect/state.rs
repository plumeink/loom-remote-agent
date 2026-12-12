use super::origin;
use anyhow::{Context, Result, ensure};
use loom_core::db::{Connection, OptionalExtension, params};
use std::{fs, path::Path, time::Duration};

pub(super) struct Pending {
    pub key: String,
    pub origin: String,
    pub identity: String,
    pub remote_id: String,
    pub device_code: String,
    pub user_code: String,
    pub verification_url: String,
    pub expires: i64,
    pub complete: bool,
}

impl Pending {
    fn read(row: &loom_core::db::Row<'_>) -> loom_core::db::Result<Self> {
        Ok(Self {
            key: row.get(0)?,
            origin: row.get(1)?,
            identity: row.get(2)?,
            remote_id: row.get(3)?,
            device_code: row.get(4)?,
            user_code: row.get(5)?,
            verification_url: row.get(6)?,
            expires: row.get(7)?,
            complete: row.get(8)?,
        })
    }
}

fn prepare_local(path: &Path) -> Result<()> {
    // Pre-create with private permissions, including when another API process is starting.
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            ensure!(
                fs::symlink_metadata(path)?.is_file(),
                "invalid OI private store"
            );
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn open(home: &Path) -> Result<Connection> {
    let path = home.join("state").join("oi-credentials.db");
    if !crate::database::shared() {
        prepare_local(&path)?;
    }
    let db = crate::database::open(path)?;
    db.busy_timeout(Duration::from_secs(5))?;
    db.execute_batch("CREATE TABLE IF NOT EXISTS credentials (
        origin TEXT NOT NULL, identity TEXT NOT NULL, token TEXT NOT NULL, PRIMARY KEY(origin,identity));
        CREATE TABLE IF NOT EXISTS pairings (
        id TEXT PRIMARY KEY, origin TEXT NOT NULL, identity TEXT NOT NULL, remote_id TEXT NOT NULL,
        device_code TEXT NOT NULL, user_code TEXT NOT NULL, verification_url TEXT NOT NULL,
        expires INTEGER NOT NULL, complete INTEGER NOT NULL DEFAULT 0, actor TEXT NOT NULL,
        UNIQUE(actor, origin, identity));")?;
    Ok(db)
}

pub(crate) fn paired_token(home: &Path, raw: &str, identity: &str) -> Result<Option<String>> {
    let key = origin(raw)?.origin().ascii_serialization();
    let db = open(home).context("OI credential store unavailable")?;
    Ok(db
        .query_row(
            "SELECT token FROM credentials WHERE origin=?1 AND identity=?2",
            params![key, identity],
            |r| r.get(0),
        )
        .optional()?)
}

pub(super) fn lookup(home: &Path, actor: &str, key: &str) -> Result<Option<Pending>> {
    Ok(open(home)?.query_row("SELECT id,origin,identity,remote_id,device_code,user_code,verification_url,expires,complete
        FROM pairings WHERE actor=?1 AND id=?2", params![actor,key], Pending::read).optional()?)
}

pub(super) fn active(
    home: &Path,
    actor: &str,
    origin: &str,
    identity: &str,
    now: i64,
) -> Result<Option<Pending>> {
    let db = open(home)?;
    db.execute("DELETE FROM pairings WHERE expires<=?1", [now])?;
    Ok(db.query_row("SELECT id,origin,identity,remote_id,device_code,user_code,verification_url,expires,complete
        FROM pairings WHERE actor=?1 AND origin=?2 AND identity=?3 AND complete=0",
        params![actor,origin,identity], Pending::read).optional()?)
}

pub(super) fn save(home: &Path, actor: &str, rec: Pending, now: i64) -> Result<Pending> {
    let mut db = open(home)?;
    let tx = db.transaction_with_behavior(loom_core::db::TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM pairings WHERE actor=?1 AND origin=?2 AND identity=?3 AND (expires<=?4 OR complete=1)",
        params![actor,rec.origin,rec.identity,now])?;
    tx.execute("INSERT INTO pairings (id,origin,identity,remote_id,device_code,user_code,verification_url,expires,actor)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(actor,origin,identity) DO NOTHING",
        params![rec.key,rec.origin,rec.identity,rec.remote_id,rec.device_code,rec.user_code,rec.verification_url,rec.expires,actor])?;
    let winner=tx.query_row("SELECT id,origin,identity,remote_id,device_code,user_code,verification_url,expires,complete
        FROM pairings WHERE actor=?1 AND origin=?2 AND identity=?3",params![actor,rec.origin,rec.identity],Pending::read)?;
    tx.commit()?;
    Ok(winner)
}

pub(super) fn grant(home: &Path, rec: &Pending, token: &str) -> Result<()> {
    let mut db = open(home)?;
    let tx = db.transaction_with_behavior(loom_core::db::TransactionBehavior::Immediate)?;
    ensure!(
        tx.execute(
            "UPDATE pairings SET complete=1,device_code='' WHERE id=?1 AND complete=0",
            [&rec.key]
        )? == 1,
        "pairing was replaced or already completed"
    );
    tx.execute(
        "INSERT INTO credentials(origin,identity,token) VALUES (?1,?2,?3)
        ON CONFLICT(origin,identity) DO UPDATE SET token=excluded.token",
        params![rec.origin, rec.identity, token],
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn forget(home: &Path, key: &str) -> Result<()> {
    open(home)?.execute("DELETE FROM pairings WHERE id=?1 AND complete=0", [key])?;
    Ok(())
}
