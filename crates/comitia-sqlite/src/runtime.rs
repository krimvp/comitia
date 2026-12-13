use super::recovery::{source_files, trusted_path, unused};
use super::{CORRUPT, INCOMPATIBLE, UNREADABLE, check_file};
use serde_json::{Value, json};
use sqlx::{
    Connection, SqliteConnection, SqlitePool,
    migrate::{Migrate, Migrator},
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{io::Read, path::Path, time::Duration};

static SCHEMA: Migrator = sqlx::migrate!("../../migrations/sqlite");
pub fn expected_history() -> impl Iterator<Item = (i64, &'static [u8])> {
    SCHEMA.iter().map(|m| (m.version, m.checksum.as_ref()))
}

// Alpha.5 retired an obsolete name in the first SQL comment. The statements
// are byte-identical. Accept only the two pinned digests for this transition,
// without rewriting an installed ledger or masking future drift.
pub fn matches_checksum(version: i64, actual: &[u8], expected: &[u8]) -> bool {
    const PREVIOUS: &[u8] = &[
        237, 223, 50, 28, 4, 122, 97, 220, 153, 144, 120, 40, 170, 79, 67, 58, 202, 47, 142, 170,
        84, 140, 215, 74, 58, 205, 182, 191, 253, 161, 51, 123, 19, 145, 59, 98, 55, 98, 118, 88,
        140, 85, 107, 51, 6, 92, 46, 203,
    ];
    const CURRENT: &[u8] = &[
        219, 195, 112, 76, 12, 54, 136, 201, 157, 184, 60, 31, 89, 84, 56, 21, 57, 181, 59, 105,
        25, 141, 84, 176, 212, 37, 77, 191, 93, 186, 12, 47, 234, 244, 29, 26, 47, 103, 230, 107,
        151, 113, 170, 167, 84, 34, 194, 232,
    ];
    actual == expected || (version == 1 && actual == PREVIOUS && expected == CURRENT)
}

const APP: i64 = 0x434d5253;
const FENCE: i64 = 10001;

pub fn is_native(path: &Path) -> bool {
    if trusted_path(path).is_err() || source_files(path, true).is_err() {
        return false;
    }
    let mut h = [0_u8; 72];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut h))
        .is_ok()
        && h[68..] == (APP as u32).to_be_bytes()
}

async fn history(conn: &mut SqliteConnection) -> Result<usize, &'static str> {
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
            .dirty_version(&SCHEMA.table_name)
            .await
            .map_err(|_| INCOMPATIBLE)?
            .is_some()
    {
        return Err(INCOMPATIBLE);
    }
    let applied = conn
        .list_applied_migrations(&SCHEMA.table_name)
        .await
        .map_err(|_| INCOMPATIBLE)?;
    if applied.len() < 4
        || applied.len() > SCHEMA.iter().count()
        || !applied.iter().zip(SCHEMA.iter()).all(|(m, expected)| {
            m.version == expected.version
                && matches_checksum(m.version, &m.checksum, &expected.checksum)
        })
    {
        return Err(INCOMPATIBLE);
    }
    let mut model = SqliteConnection::connect("sqlite::memory:")
        .await
        .map_err(|_| INCOMPATIBLE)?;
    model
        .ensure_migrations_table(&SCHEMA.table_name)
        .await
        .map_err(|_| INCOMPATIBLE)?;
    for migration in SCHEMA.iter().take(applied.len()) {
        model
            .apply(&SCHEMA.table_name, migration)
            .await
            .map_err(|_| INCOMPATIBLE)?;
    }
    if super::recovery::catalog(&mut model).await? != super::recovery::catalog(conn).await? {
        return Err(INCOMPATIBLE);
    }
    Ok(applied.len())
}

async fn validate(conn: &mut SqliteConnection) -> Result<(), &'static str> {
    if history(conn).await? != SCHEMA.iter().count() {
        return Err(
            "pending SQLite migrations. Back up with the previous version and run db migrate",
        );
    }
    Ok(())
}

pub async fn migrate(path: &Path) -> Result<Value, &'static str> {
    if !is_native(path) {
        return Err("migration requires an existing Rust SQLite database");
    }
    check_file(path)?;
    let opts = SqliteConnectOptions::new()
        .filename(path.canonicalize().map_err(|_| UNREADABLE)?)
        .pragma("trusted_schema", "OFF")
        .foreign_keys(true);
    let mut conn = SqliteConnection::connect_with(&opts)
        .await
        .map_err(|_| UNREADABLE)?;
    let mut tx = conn
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|_| UNREADABLE)?;
    let count = history(&mut tx).await?;
    for migration in SCHEMA.iter().skip(count) {
        tx.apply(&SCHEMA.table_name, migration)
            .await
            .map_err(|_| INCOMPATIBLE)?;
    }
    validate(&mut tx).await?;
    check_integrity(&mut tx).await?;
    tx.commit().await.map_err(|_| UNREADABLE)?;
    native_status(path, true).await
}

/// New databases are exclusive to the Rust service. Never adopt a legacy file.
pub async fn open(path: &Path, create: bool) -> Result<SqlitePool, &'static str> {
    let normalized = trusted_path(path)?;
    let path = normalized.as_path();
    if create {
        unused(path)?;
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
        return Err("expected a Rust database. Keep legacy databases offline");
    }
    source_files(path, true)?;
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
        sqlx::query(sqlx::AssertSqlSafe(format!("PRAGMA user_version={FENCE}")))
            .execute(&mut *tx)
            .await
            .map_err(|_| INCOMPATIBLE)?;
        sqlx::query(sqlx::AssertSqlSafe(format!("PRAGMA application_id={APP}")))
            .execute(&mut *tx)
            .await
            .map_err(|_| INCOMPATIBLE)?;
        tx.ensure_migrations_table(&SCHEMA.table_name)
            .await
            .map_err(|_| INCOMPATIBLE)?;
        for migration in SCHEMA.iter() {
            tx.apply(&SCHEMA.table_name, migration)
                .await
                .map_err(|_| INCOMPATIBLE)?;
        }
        tx.commit().await.map_err(|_| UNREADABLE)?;
    }
    validate(&mut conn).await?;
    Ok(pool)
}

pub async fn native_status(path: &Path, verify: bool) -> Result<Value, &'static str> {
    let path = trusted_path(path)?;
    source_files(&path, true)?;
    let opts = SqliteConnectOptions::new()
        .filename(path.canonicalize().map_err(|_| UNREADABLE)?)
        .read_only(true)
        .pragma("trusted_schema", "OFF");
    let mut conn = SqliteConnection::connect_with(&opts)
        .await
        .map_err(|_| UNREADABLE)?;
    let applied = history(&mut conn).await?;
    let pending = SCHEMA.iter().count() - applied;
    if verify {
        if pending != 0 {
            return Err("SQLite migrations are pending");
        }
        check_integrity(&mut conn).await?;
    }
    Ok(
        json!({"backend":"sqlite","format":"rust","version":applied,"pending":pending,"verified":verify}),
    )
}
async fn check_integrity(conn: &mut SqliteConnection) -> Result<(), &'static str> {
    let result: String = sqlx::query_scalar("PRAGMA integrity_check(1)")
        .fetch_one(&mut *conn)
        .await
        .map_err(|_| CORRUPT)?;
    if result != "ok"
        || sqlx::query("PRAGMA foreign_key_check")
            .fetch_optional(&mut *conn)
            .await
            .map_err(|_| CORRUPT)?
            .is_some()
    {
        return Err(CORRUPT);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn upgrade_preserves_prior_audit_events_and_blocks_drift() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("v4.db");
        let file = tempfile::NamedTempFile::new_in(&dir).unwrap();
        file.persist_noclobber(&db).unwrap();
        let mut conn = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&db))
            .await
            .unwrap();
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "PRAGMA user_version={FENCE}; PRAGMA application_id={APP};"
        )))
        .execute(&mut conn)
        .await
        .unwrap();
        conn.ensure_migrations_table(&SCHEMA.table_name)
            .await
            .unwrap();
        for migration in SCHEMA.iter().take(4) {
            conn.apply(&SCHEMA.table_name, migration).await.unwrap();
        }
        sqlx::raw_sql("INSERT INTO principals VALUES ('p','example',1,'2026-01-01T00:00:00Z');
          INSERT INTO sessions VALUES ('s','p',NULL,'hash','2027-01-01T00:00:00Z',NULL,'2026-01-01T00:00:00Z');
          INSERT INTO audit_events VALUES ('e','2026-01-01T00:00:00Z','s','bootstrap',NULL,NULL);")
            .execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        let before = fs::read(&db).unwrap();
        assert_eq!(native_status(&db, false).await.unwrap()["pending"], 2);
        assert!(open(&db, false).await.is_err());
        assert_eq!(before, fs::read(&db).unwrap());
        assert_eq!(migrate(&db).await.unwrap()["pending"], 0);
        migrate(&db).await.unwrap();
        let pool = open(&db, false).await.unwrap();
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT authentication FROM audit_events WHERE id='e'")
                .fetch_one(&pool)
                .await
                .unwrap(),
            "session"
        );
        assert!(
            sqlx::query("DELETE FROM audit_events")
                .execute(&pool)
                .await
                .is_err()
        );
        sqlx::query("DROP INDEX sessions_parent")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        assert!(migrate(&db).await.is_err());
        assert!(open(&db, false).await.is_err());
    }
}
