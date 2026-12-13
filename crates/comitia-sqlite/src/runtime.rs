use super::{CORRUPT, INCOMPATIBLE, UNREADABLE, check_file};
use serde_json::{Value, json};
use sqlx::{
    Connection, SqliteConnection, SqlitePool,
    migrate::{Migrate, Migrator},
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{io::Read, path::Path, time::Duration};

static SCHEMA: Migrator = sqlx::migrate!("../../migrations/sqlite");
const APP: i64 = 0x434d5253;
const FENCE: i64 = 10001;

fn private(path: &Path) -> Result<(), &'static str> {
    let info = path.symlink_metadata().map_err(|_| UNREADABLE)?;
    if !info.is_file() {
        return Err(UNREADABLE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if info.permissions().mode() & 0o077 != 0 {
            return Err("SQLite database must be private");
        }
    }
    Ok(())
}

pub fn is_native(path: &Path) -> bool {
    if private(path).is_err() {
        return false;
    }
    let mut h = [0_u8; 72];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut h))
        .is_ok()
        && h[68..] == (APP as u32).to_be_bytes()
}

async fn validate(conn: &mut SqliteConnection) -> Result<(), &'static str> {
    let app: i64 = sqlx::query_scalar("PRAGMA application_id")
        .fetch_one(&mut *conn)
        .await
        .map_err(|_| INCOMPATIBLE)?;
    let v: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *conn)
        .await
        .map_err(|_| INCOMPATIBLE)?;
    if app != APP
        || v != FENCE
        || conn
            .dirty_version()
            .await
            .map_err(|_| INCOMPATIBLE)?
            .is_some()
    {
        return Err(INCOMPATIBLE);
    }
    let applied = conn
        .list_applied_migrations()
        .await
        .map_err(|_| INCOMPATIBLE)?;
    if !applied
        .iter()
        .map(|m| (m.version, &m.checksum))
        .eq(SCHEMA.iter().map(|m| (m.version, &m.checksum)))
    {
        return Err(INCOMPATIBLE);
    }
    Ok(())
}

/// New databases are exclusive to the Rust service. Never adopt a Go file.
pub async fn open(path: &Path, create: bool) -> Result<SqlitePool, &'static str> {
    if create {
        let mut file = std::fs::OpenOptions::new();
        file.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            file.mode(0o600);
        }
        file.open(path)
            .map_err(|_| "bootstrap requires an unused private database path")?;
        check_file(path)?;
    } else if !is_native(path) {
        return Err("expected a Rust database. Keep Go databases offline");
    }
    private(path)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        let side = Path::new(&name);
        if side.symlink_metadata().is_ok() {
            private(side)?
        }
    }
    let path = path.canonicalize().map_err(|_| UNREADABLE)?;
    let options = SqliteConnectOptions::new()
        .filename(path)
        .foreign_keys(true)
        .pragma("trusted_schema", "OFF")
        .busy_timeout(Duration::from_secs(10));
    let pool = SqlitePoolOptions::new()
        .max_connections(4)
        .connect_with(options)
        .await
        .map_err(|_| UNREADABLE)?;
    let mut conn = pool.acquire().await.map_err(|_| UNREADABLE)?;
    if create {
        let mut tx = conn.begin().await.map_err(|_| UNREADABLE)?;
        sqlx::query(&format!("PRAGMA user_version={FENCE}"))
            .execute(&mut *tx)
            .await
            .map_err(|_| INCOMPATIBLE)?;
        sqlx::query(&format!("PRAGMA application_id={APP}"))
            .execute(&mut *tx)
            .await
            .map_err(|_| INCOMPATIBLE)?;
        tx.ensure_migrations_table()
            .await
            .map_err(|_| INCOMPATIBLE)?;
        for migration in SCHEMA.iter() {
            tx.apply(migration).await.map_err(|_| INCOMPATIBLE)?;
        }
        tx.commit().await.map_err(|_| UNREADABLE)?;
    }
    validate(&mut conn).await?;
    Ok(pool)
}

pub async fn native_status(path: &Path, verify: bool) -> Result<Value, &'static str> {
    private(path)?;
    let opts = SqliteConnectOptions::new()
        .filename(path.canonicalize().map_err(|_| UNREADABLE)?)
        .read_only(true)
        .pragma("trusted_schema", "OFF");
    let mut conn = SqliteConnection::connect_with(&opts)
        .await
        .map_err(|_| UNREADABLE)?;
    validate(&mut conn).await?;
    if verify {
        let result: String = sqlx::query_scalar("PRAGMA integrity_check(1)")
            .fetch_one(&mut conn)
            .await
            .map_err(|_| CORRUPT)?;
        if result != "ok"
            || sqlx::query("PRAGMA foreign_key_check")
                .fetch_optional(&mut conn)
                .await
                .map_err(|_| CORRUPT)?
                .is_some()
        {
            return Err(CORRUPT);
        }
    }
    Ok(
        json!({"backend":"sqlite","format":"rust","version":SCHEMA.iter().count(),"verified":verify}),
    )
}
