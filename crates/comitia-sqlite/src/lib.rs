//! Offline legacy snapshot verification and a separate, version-fenced Rust database.
mod runtime;
pub use runtime::{expected_history, is_native, matches_checksum, migrate, native_status, open};

use serde_json::{Value, json};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::path::Path;

const CONTRACT: &str = include_str!("../legacy-v1.json");
const UNREADABLE: &str = "cannot read SQLite snapshot";
const INCOMPATIBLE: &str = "SQLite schema differs from the supported legacy baseline";
const REPAIR: &str = "SQLite snapshot requires legacy migration or repair";
const CORRUPT: &str = "SQLite integrity check failed";

fn check_file(path: &Path) -> Result<(), &'static str> {
    let info = path.symlink_metadata().map_err(|_| UNREADABLE)?;
    if !info.is_file() {
        return Err("expected a regular SQLite snapshot");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if info.permissions().mode() & 0o077 != 0 {
            return Err("SQLite snapshot must be private (0600 or 0400)");
        }
    }
    // Immutable mode skips recovery and ignores WAL contents. Never use it to
    // inspect a live store or accept an ambiguous multi-file snapshot.
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut sidecar = path.as_os_str().to_owned();
        sidecar.push(suffix);
        match std::fs::symlink_metadata(sidecar) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("use a standalone, offline SQLite snapshot without sidecars"),
        }
    }
    Ok(())
}

pub async fn inspect(path: &Path, verify: bool) -> Result<Value, &'static str> {
    snapshot(path, verify).await?;
    Ok(json!({"backend":"sqlite", "schema_version":1, "verified":verify}))
}

/// Open and verify one immutable legacy snapshot. Import reads this same handle.
pub async fn snapshot(path: &Path, verify: bool) -> Result<SqliteConnection, &'static str> {
    check_file(path)?;
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .immutable(true)
        .pragma("trusted_schema", "OFF")
        .pragma("query_only", "ON");
    let mut db = SqliteConnection::connect_with(&opts)
        .await
        .map_err(|_| UNREADABLE)?;

    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut db)
        .await
        .map_err(|_| UNREADABLE)?;
    match version {
        1 => {}
        0 => return Err(REPAIR),
        _ => return Err("unsupported SQLite schema version"),
    }

    // The legacy user_version only fences incompatible writers. Schema additions,
    // projections and historical repairs also change within that version.
    let matches: bool = sqlx::query_scalar(
        "WITH expected AS (SELECT value FROM json_each(?, '$.schema')),
              actual AS (SELECT sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*')
         SELECT NOT EXISTS (SELECT * FROM expected EXCEPT SELECT * FROM actual)
            AND NOT EXISTS (SELECT * FROM actual EXCEPT SELECT * FROM expected)",
    )
    .bind(CONTRACT)
    .fetch_one(&mut db)
    .await
    .map_err(|_| INCOMPATIBLE)?;
    if !matches {
        return Err(INCOMPATIBLE);
    }

    let pending: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT value FROM json_each(?, '$.generations')
                        EXCEPT SELECT generation FROM comitia_generations)
             OR EXISTS (SELECT 1 FROM comitia_message_repairs)
             OR EXISTS (SELECT 1 FROM comitia_creator_repairs)",
    )
    .bind(CONTRACT)
    .fetch_one(&mut db)
    .await
    .map_err(|_| INCOMPATIBLE)?;
    if pending {
        return Err(REPAIR);
    }

    if verify {
        let result: String = sqlx::query_scalar("PRAGMA integrity_check(1)")
            .fetch_one(&mut db)
            .await
            .map_err(|_| CORRUPT)?;
        if result != "ok" {
            return Err(CORRUPT);
        }
        if sqlx::query("PRAGMA foreign_key_check")
            .fetch_optional(&mut db)
            .await
            .map_err(|_| CORRUPT)?
            .is_some()
        {
            return Err("SQLite foreign key check failed");
        }
    }
    check_file(path)?;
    Ok(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn refuses_missing_unrelated_and_future_databases_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        assert_eq!(inspect(&db, false).await.unwrap_err(), UNREADABLE);
        assert!(!db.exists());
        fs::File::options()
            .create_new(true)
            .write(true)
            .open(&db)
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).unwrap();
        }
        for (version, error) in [
            (0, REPAIR),
            (1, INCOMPATIBLE),
            (2, "unsupported SQLite schema version"),
        ] {
            let opts = SqliteConnectOptions::new().filename(&db);
            let mut conn = SqliteConnection::connect_with(&opts).await.unwrap();
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "PRAGMA user_version={version}"
            )))
            .execute(&mut conn)
            .await
            .unwrap();
            conn.close().await.unwrap();
            let before = fs::read(&db).unwrap();
            assert_eq!(inspect(&db, true).await.unwrap_err(), error);
            assert_eq!(before, fs::read(&db).unwrap());
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn rejects_exposed_files_links_and_sidecars() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        fs::write(&db, []).unwrap();
        fs::set_permissions(&db, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(check_file(&db).is_err());
        fs::set_permissions(&db, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(check_file(&db).is_ok());
        let link = dir.path().join("alias");
        symlink(&db, &link).unwrap();
        assert!(check_file(&link).is_err());
        for suffix in ["-wal", "-shm", "-journal"] {
            let path = dir.path().join(format!("test.db{suffix}"));
            fs::write(&path, []).unwrap();
            assert!(check_file(&db).is_err());
            fs::remove_file(path).unwrap();
        }
    }
}

mod recovery;
pub use recovery::{backup, restore};
