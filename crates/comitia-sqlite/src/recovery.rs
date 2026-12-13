//! Recovery only accepts the native Rust format. Keep the SQLite writer's
//! normal locking active while taking a consistent snapshot with VACUUM INTO.
use super::{UNREADABLE, native_status};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::NamedTempFile;

const DESTINATION: &str = "use a new SQLite destination with no database or sidecars";
const UNSAFE: &str = "SQLite recovery requires private regular files in trusted directories";
const COPY: &str = "cannot create verified SQLite snapshot";
const SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// The source may be open for normal service use. Backups never checkpoint
/// the running daemon or copy its files individually.
pub async fn backup(source: &Path, destination: &Path) -> Result<(), &'static str> {
    snapshot(source, destination, true).await
}

/// A restore takes a standalone backup and creates a separate verified store.
/// Switching the running service to that store is an explicit operator action.
pub async fn restore(source: &Path, destination: &Path) -> Result<(), &'static str> {
    snapshot(source, destination, false).await
}

pub(crate) fn trusted_path(path: &Path) -> Result<PathBuf, &'static str> {
    let name = path.file_name().ok_or(UNSAFE)?;
    if SUFFIXES
        .iter()
        .any(|suffix| name.as_encoded_bytes().ends_with(suffix.as_bytes()))
    {
        return Err(UNSAFE);
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let meta = dir.symlink_metadata().map_err(|_| UNSAFE)?;
    if !meta.is_dir() {
        return Err(UNSAFE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o022 != 0 {
            return Err(UNSAFE);
        }
    }
    Ok(dir.canonicalize().map_err(|_| UNSAFE)?.join(name))
}

fn sidecars(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    SUFFIXES.into_iter().map(move |suffix| {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        name.into()
    })
}

pub(crate) fn source_files(path: &Path, live: bool) -> Result<(), &'static str> {
    for file in std::iter::once(path.to_owned()).chain(sidecars(path)) {
        let meta = match file.symlink_metadata() {
            Ok(meta) => meta,
            Err(e) if file != path && e.kind() == ErrorKind::NotFound => continue,
            Err(_) => return Err(UNREADABLE),
        };
        if (file != path && !live) || !meta.is_file() {
            return Err(UNSAFE);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            // SQLite can unlink a live journal between path lookup and stat.
            // Zero links means it already vanished, just like NotFound above.
            // Offline sidecars and non-regular files were rejected earlier.
            if file != path && meta.nlink() == 0 {
                continue;
            }
            if meta.nlink() != 1 || meta.mode() & 0o077 != 0 {
                return Err(UNSAFE);
            }
        }
    }
    Ok(())
}

pub(crate) fn unused(path: &Path) -> Result<(), &'static str> {
    for file in std::iter::once(path.to_owned()).chain(sidecars(path)) {
        if !matches!(file.symlink_metadata(),Err(e) if e.kind()==ErrorKind::NotFound) {
            return Err(DESTINATION);
        }
    }
    Ok(())
}

// A valid migration ledger can survive accidental DDL. Rebuild the expected
// catalog from the embedded migrations and refuse both missing and extra SQL.
pub(crate) async fn catalog(conn: &mut SqliteConnection) -> Result<Vec<String>, &'static str> {
    sqlx::query_scalar("SELECT sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY name")
        .fetch_all(conn)
        .await
        .map_err(|_| COPY)
}

async fn snapshot(source: &Path, destination: &Path, live: bool) -> Result<(), &'static str> {
    let source = trusted_path(source)?;
    let destination = trusted_path(destination)?;
    source_files(&source, live)?;
    unused(&destination)?;
    native_status(&source, true).await?;
    let parent = destination.parent().ok_or(DESTINATION)?;
    // A private, pre-created empty file on the destination filesystem. The
    // final name is never visible until verification and fsync have succeeded.
    let temp = NamedTempFile::new_in(parent).map_err(|_| COPY)?;
    source_files(temp.path(), false)?;
    let options = SqliteConnectOptions::new()
        .filename(&source)
        .read_only(true)
        .pragma("trusted_schema", "OFF")
        .busy_timeout(Duration::from_secs(10));
    let mut conn = SqliteConnection::connect_with(&options)
        .await
        .map_err(|_| UNREADABLE)?;
    let mut model = SqliteConnection::connect("sqlite::memory:")
        .await
        .map_err(|_| COPY)?;
    sqlx::migrate!("../../migrations/sqlite")
        .run(&mut model)
        .await
        .map_err(|_| COPY)?;
    let expected = catalog(&mut model).await?;
    if catalog(&mut conn).await? != expected {
        return Err("unexpected SQLite recovery schema");
    }
    sqlx::query("VACUUM INTO ?")
        .bind(temp.path().to_str().ok_or(COPY)?)
        .execute(&mut conn)
        .await
        .map_err(|_| COPY)?;
    conn.close().await.map_err(|_| COPY)?;
    source_files(&source, live)?;
    source_files(temp.path(), false)?;
    native_status(temp.path(), true).await?;
    let mut verified = SqliteConnection::connect_with(&options.filename(temp.path()))
        .await
        .map_err(|_| COPY)?;
    if catalog(&mut verified).await? != expected {
        return Err(COPY);
    }
    verified.close().await.map_err(|_| COPY)?;
    temp.as_file().sync_all().map_err(|_| COPY)?;
    unused(&destination)?;
    temp.persist_noclobber(&destination)
        .map_err(|_| DESTINATION)?;
    #[cfg(unix)]
    fs::File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(
            |_| "SQLite snapshot published, directory durability uncertain. Verify before use",
        )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::open;
    use tempfile::tempdir;

    #[cfg(unix)]
    #[test]
    fn live_journal_can_disappear_during_inspection() {
        use std::os::unix::fs::{OpenOptionsExt, symlink};
        let dir = tempdir().unwrap();
        let db = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let journal = sidecars(db.path()).last().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..3000 {
                    fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .mode(0o600)
                        .open(&journal)
                        .unwrap();
                    fs::remove_file(&journal).unwrap();
                }
            });
            for _ in 0..15000 {
                source_files(db.path(), true).unwrap();
            }
        });
        symlink(db.path(), &journal).unwrap();
        assert_eq!(source_files(db.path(), true), Err(UNSAFE));
        fs::remove_file(&journal).unwrap();
        let other = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        fs::hard_link(other.path(), &journal).unwrap();
        assert_eq!(source_files(db.path(), true), Err(UNSAFE));
    }

    #[tokio::test]
    async fn restore_is_a_standalone_verified_point_in_time() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("live.db");
        let copy = dir.path().join("backup 'one'.db");
        let restored = dir.path().join("restored.db");
        let pool = open(&db, true).await.unwrap();
        sqlx::query("INSERT INTO workspaces VALUES('w','before','2026-01-01T00:00:00Z')")
            .execute(&pool)
            .await
            .unwrap();
        backup(&db, &copy).await.unwrap();
        sqlx::query("UPDATE workspaces SET name='after'")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        let before = fs::read(&copy).unwrap();
        assert_eq!(backup(&db, &copy).await, Err(DESTINATION));
        assert_eq!(restore(&copy, &db).await, Err(DESTINATION));
        restore(&copy, &restored).await.unwrap();
        assert_eq!(fs::read(&copy).unwrap(), before);
        for (file, want) in [(&db, "after"), (&restored, "before")] {
            native_status(file, true).await.unwrap();
            let p = open(file, false).await.unwrap();
            let value: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id='w'")
                .fetch_one(&p)
                .await
                .unwrap();
            assert_eq!(value, want);
            p.close().await;
        }
    }

    #[tokio::test]
    async fn live_wal_backup_includes_committed_rows_only() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("live");
        let copy = dir.path().join("copy");
        let pool = open(&db, true).await.unwrap();
        let mut writer = pool.acquire().await.unwrap();
        sqlx::query("PRAGMA journal_mode=WAL")
            .execute(&mut *writer)
            .await
            .unwrap();
        sqlx::query("INSERT INTO workspaces VALUES('w','committed','2026-01-01T00:00:00Z')")
            .execute(&mut *writer)
            .await
            .unwrap();
        let mut uncommitted = writer.begin().await.unwrap();
        sqlx::query("UPDATE workspaces SET name='pending'")
            .execute(&mut *uncommitted)
            .await
            .unwrap();
        assert!(dir.path().join("live-wal").exists());
        backup(&db, &copy).await.unwrap();
        uncommitted.rollback().await.unwrap();
        let recovered = open(&copy, false).await.unwrap();
        let value: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id='w'")
            .fetch_one(&recovered)
            .await
            .unwrap();
        assert_eq!(value, "committed");
    }

    #[tokio::test]
    async fn refuses_incompatible_and_partial_snapshots() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("source");
        let output = dir.path().join("output");
        let pool = open(&db, true).await.unwrap();
        let mut writer = pool.acquire().await.unwrap();
        sqlx::query("DROP INDEX grants_parent")
            .execute(&mut *writer)
            .await
            .unwrap();
        assert!(restore(&db, &output).await.is_err());
        assert!(!output.exists());
        sqlx::query("CREATE INDEX grants_parent ON grants(parent_grant_id)")
            .execute(&mut *writer)
            .await
            .unwrap();
        sqlx::query("UPDATE _sqlx_migrations SET checksum=x'00'")
            .execute(&mut *writer)
            .await
            .unwrap();
        drop(writer);
        pool.close().await;
        assert!(restore(&db, &output).await.is_err());
        assert!(!output.exists());
        fs::remove_file(&db).unwrap();
        open(&db, true).await.unwrap().close().await;
        let stale = dir.path().join("output-wal");
        fs::write(&stale, []).unwrap();
        assert!(backup(&db, &output).await.is_err());
        fs::rename(stale, dir.path().join("source-wal")).unwrap();
        assert!(restore(&db, &output).await.is_err());
        assert!(!output.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn private_files_and_no_symlinks() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempdir().unwrap();
        let db = dir.path().join("source");
        let link = dir.path().join("link");
        let output = dir.path().join("output");
        open(&db, true).await.unwrap().close().await;
        symlink(&db, &link).unwrap();
        assert!(backup(&link, &output).await.is_err());
        assert!(restore(&db, &link).await.is_err());
        fs::remove_file(&link).unwrap();
        fs::hard_link(&db, &link).unwrap();
        assert!(backup(&db, &output).await.is_err());
        fs::remove_file(&link).unwrap();
        fs::set_permissions(&db, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(backup(&db, &output).await.is_err());
        fs::set_permissions(&db, fs::Permissions::from_mode(0o400)).unwrap();
        backup(&db, &output).await.unwrap();
        assert_eq!(
            output.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[tokio::test]
    async fn concurrent_publication_allows_exactly_one_success() {
        let dir = tempdir().unwrap();
        let db = dir.path().join("source");
        let output = dir.path().join("output");
        open(&db, true).await.unwrap().close().await;
        let (first, second) = tokio::join!(backup(&db, &output), backup(&db, &output));
        assert_ne!(first.is_ok(), second.is_ok());
        native_status(&output, true).await.unwrap();
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }
}
