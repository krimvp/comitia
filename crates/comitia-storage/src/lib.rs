//! A request owns one transaction. Reads see a stable snapshot. Writes acquire
//! the database writer lock before checking credentials or evaluating grants.
use chrono::{DateTime, SecondsFormat, Utc};
use comitia_config::{Config, Database};
pub use sqlx::AssertSqlSafe;
use sqlx::{Postgres, Row as _, Sqlite, Transaction, TypeInfo, ValueRef};
use sqlx::{postgres::PgRow, sqlite::SqliteRow};
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedMutexGuard};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unauthenticated,
    Forbidden,
    NotFound,
    Conflict,
    StaleClaim,
    Internal,
}
pub type Result<T> = std::result::Result<T, Error>;
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        if let Some(db) = e.as_database_error() {
            if db.is_unique_violation() {
                return Error::Conflict;
            }
            if db.is_foreign_key_violation() || db.is_check_violation() {
                return Error::Invalid;
            }
        }
        Self::Internal
    }
}

pub fn now() -> DateTime<Utc> {
    DateTime::from_timestamp_micros(Utc::now().timestamp_micros()).expect("system clock in range")
}
pub fn timestamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}
pub fn parse_time(s: &str) -> Result<DateTime<Utc>> {
    s.parse().map_err(|_| Error::Internal)
}

#[derive(Clone)]
pub enum Store {
    Local(sqlx::SqlitePool, Arc<Mutex<()>>),
    Remote(sqlx::PgPool),
}
enum Tx {
    Local(Transaction<'static, Sqlite>),
    Remote(Transaction<'static, Postgres>),
}
pub struct Db {
    inner: Tx,
    _writer: Option<OwnedMutexGuard<()>>,
    pub now: DateTime<Utc>,
}

// Fail closed if a newer migrator has changed the database under a live pool.
const LEDGER: &str = "SELECT version, checksum, success FROM _sqlx_migrations
    ORDER BY version LIMIT $1";
fn check_history(
    rows: Vec<(i64, Vec<u8>, bool)>,
    matches_checksum: fn(i64, &[u8], &[u8]) -> bool,
    mut expected: impl Iterator<Item = (i64, &'static [u8])>,
) -> Result<()> {
    for (version, checksum, success) in rows {
        let (wanted, digest) = expected.next().ok_or(Error::Internal)?;
        if !success || version != wanted || !matches_checksum(version, &checksum, digest) {
            return Err(Error::Internal);
        }
    }
    if expected.next().is_none() {
        Ok(())
    } else {
        Err(Error::Internal)
    }
}

// Independent CLI processes cannot share the in-process writer queue.
// Retry only SQLITE_BUSY while acquiring the reserved lock. No statement in
// the transaction, including COMMIT, may be replayed automatically.
async fn sqlite_writer(pool: &sqlx::SqlitePool) -> Result<Transaction<'static, Sqlite>> {
    use tokio::time::{Duration, sleep, timeout};

    timeout(Duration::from_secs(15), async {
        loop {
            match pool.begin_with("BEGIN IMMEDIATE").await {
                Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("5") => {
                    sleep(Duration::from_millis(10)).await;
                }
                result => return result.map_err(Error::from),
            }
        }
    })
    .await
    .map_err(|_| Error::Internal)?
}

impl Store {
    pub async fn open(cfg: &Config, create: bool) -> std::result::Result<Self, &'static str> {
        match &cfg.database {
            Database::Sqlite { path } => Ok(Self::Local(
                comitia_sqlite::open(path, create).await?,
                Default::default(),
            )),
            Database::Postgres { url_file } => Ok(Self::Remote(
                comitia_postgres::open(url_file, cfg.production).await?,
            )),
        }
    }

    pub async fn begin(&self, write: bool) -> Result<Db> {
        // SQLite busy handlers can repeatedly lose the writer race. Queue in
        // FIFO order before borrowing a connection so readers keep capacity.
        // BEGIN IMMEDIATE still coordinates with other processes.
        let writer = match self {
            Store::Local(_, queue) if write => Some(queue.clone().lock_owned().await),
            _ => None,
        };
        let inner = match self {
            Store::Local(pool, _) => {
                let mut tx = if write {
                    sqlite_writer(pool).await?
                } else {
                    pool.begin().await?
                };
                // Establish the snapshot before taking the request timestamp.
                let ledger = sqlx::query_as(LEDGER)
                    .bind(comitia_sqlite::expected_history().count() as i64 + 1)
                    .fetch_all(&mut *tx)
                    .await?;
                check_history(
                    ledger,
                    comitia_sqlite::matches_checksum,
                    comitia_sqlite::expected_history(),
                )?;
                Tx::Local(tx)
            }
            Store::Remote(pool) => {
                let mut tx = pool.begin().await?;
                if !write {
                    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
                        .execute(&mut *tx)
                        .await?;
                } else {
                    sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                        .execute(&mut *tx)
                        .await?;
                }
                sqlx::query("SET LOCAL search_path = comitia")
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("SET LOCAL statement_timeout = '15s'")
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("SET LOCAL lock_timeout = '8s'")
                    .execute(&mut *tx)
                    .await?;
                // The migrator takes the same lock. Serial admission is deliberate
                // until per-conversation locking can preserve grant revocation.
                if write {
                    sqlx::query("SELECT pg_catalog.pg_advisory_xact_lock(4850180524445458689)")
                        .execute(&mut *tx)
                        .await?;
                }
                let ledger = sqlx::query_as(LEDGER)
                    .bind(comitia_postgres::expected_history().count() as i64 + 1)
                    .fetch_all(&mut *tx)
                    .await?;
                check_history(
                    ledger,
                    comitia_postgres::matches_checksum,
                    comitia_postgres::expected_history(),
                )?;
                Tx::Remote(tx)
            }
        };
        Ok(Db {
            inner,
            _writer: writer,
            now: now(),
        })
    }
}

pub enum Row {
    Local(SqliteRow),
    Remote(PgRow),
}
impl Row {
    pub fn optional(&self, i: usize) -> Result<Option<String>> {
        let text = match self {
            Row::Local(row) => {
                let raw = row.try_get_raw(i)?;
                if raw.is_null() {
                    return Ok(None);
                }
                match raw.type_info().name() {
                    "INTEGER" | "BOOLEAN" => row.try_get::<i64, _>(i)?.to_string(),
                    _ => row.try_get(i)?,
                }
            }
            Row::Remote(row) => {
                let raw = row.try_get_raw(i)?;
                if raw.is_null() {
                    return Ok(None);
                }
                match raw.type_info().name() {
                    "BOOL" => i32::from(row.try_get::<bool, _>(i)?).to_string(),
                    "INT4" => row.try_get::<i32, _>(i)?.to_string(),
                    "INT8" => row.try_get::<i64, _>(i)?.to_string(),
                    "TIMESTAMPTZ" => timestamp(row.try_get(i)?),
                    _ => row.try_get(i)?,
                }
            }
        };
        Ok(Some(text))
    }
    pub fn text(&self, i: usize) -> Result<String> {
        self.optional(i)?.ok_or(Error::Internal)
    }
    pub fn num(&self, i: usize) -> Result<i64> {
        self.text(i)?.parse().map_err(|_| Error::Internal)
    }
}

// Only static SQL uses the ts($N) marker. Bound values never enter the SQL
// string. PostgreSQL stores typed instants, SQLite stores UTC RFC3339.
fn statement(sql: impl sqlx::SqlSafeStr, pg: bool) -> AssertSqlSafe<String> {
    let sql = sql.into_sql_str();
    AssertSqlSafe(
        sql.as_str()
            .replace("ts($", if pg { "timestamptz($" } else { "($" }),
    )
}

macro_rules! query {
    ($self:expr, $sql:expr, $args:expr, $method:ident, $map:ident) => {
        match &mut $self.inner {
            Tx::Local(tx) => {
                let sql = statement($sql, false);
                let mut q = sqlx::query(sql);
                for a in $args {
                    q = q.bind(*a)
                }
                let result = q.$method(&mut **tx).await?;
                $map!(result, Local)
            }
            Tx::Remote(tx) => {
                let sql = statement($sql, true);
                let mut q = sqlx::query(sql);
                for a in $args {
                    q = q.bind(*a)
                }
                let result = q.$method(&mut **tx).await?;
                $map!(result, Remote)
            }
        }
    };
}
macro_rules! changed {
    ($r:expr,$b:ident) => {
        Ok($r.rows_affected())
    };
}
macro_rules! many {
    ($r:expr,$b:ident) => {
        Ok($r.into_iter().map(Row::$b).collect())
    };
}
macro_rules! single {
    ($r:expr,$b:ident) => {
        Ok($r.map(Row::$b))
    };
}
impl Db {
    pub fn is_postgres(&self) -> bool {
        matches!(self.inner, Tx::Remote(_))
    }
    pub async fn exec(&mut self, sql: impl sqlx::SqlSafeStr, params: &[&str]) -> Result<u64> {
        query!(self, sql, params, execute, changed)
    }
    async fn insert_import(
        &mut self,
        sql: impl sqlx::SqlSafeStr,
        params: &[Option<&str>],
    ) -> Result<u64> {
        query!(self, sql, params, execute, changed)
    }
    pub async fn rows(&mut self, sql: impl sqlx::SqlSafeStr, params: &[&str]) -> Result<Vec<Row>> {
        query!(self, sql, params, fetch_all, many)
    }
    pub async fn one(
        &mut self,
        sql: impl sqlx::SqlSafeStr,
        params: &[&str],
    ) -> Result<Option<Row>> {
        query!(self, sql, params, fetch_optional, single)
    }
    pub async fn commit(self) -> Result<()> {
        match self.inner {
            Tx::Local(tx) => tx.commit().await?,
            Tx::Remote(tx) => tx.commit().await?,
        }
        Ok(())
    }
}

mod changes;
pub use changes::Changes;

mod import;
pub use import::import_sqlite;

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::poll;
    use std::time::Duration;

    #[tokio::test]
    async fn independent_writers_survive_a_busy_begin() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("busy.db");
        let primary = Store::open(
            &Config {
                database: Database::Sqlite { path: path.clone() },
                production: false,
            },
            true,
        )
        .await
        .unwrap();
        // Another process has a separate pool and cannot share our writer queue.
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(path)
                    .busy_timeout(Duration::from_millis(5)),
            )
            .await
            .unwrap();
        let other = Store::Local(pool, Default::default());
        let first = primary.begin(true).await.unwrap();
        let second = other.begin(true);
        tokio::pin!(second);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut second)
                .await
                .is_err()
        );
        first.commit().await.unwrap();
        let transaction = tokio::time::timeout(Duration::from_secs(2), second)
            .await
            .unwrap()
            .unwrap();
        transaction.commit().await.unwrap();
    }

    #[tokio::test]
    async fn queued_sqlite_writers_keep_read_capacity_and_do_not_overtake() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(
            &Config {
                database: Database::Sqlite {
                    path: home.path().join("queue.db"),
                },
                production: false,
            },
            true,
        )
        .await
        .unwrap();
        let current = store.begin(true).await.unwrap();
        // Poll in a known order without depending on task scheduling.
        let mut waiters = (0..12)
            .map(|_| Box::pin(store.begin(true)))
            .collect::<Vec<_>>();
        for waiter in &mut waiters {
            assert!(poll!(waiter.as_mut()).is_pending());
        }
        let reader = tokio::time::timeout(Duration::from_secs(2), store.begin(false))
            .await
            .unwrap()
            .unwrap();
        reader.commit().await.unwrap();
        drop(waiters.remove(0)); // A disconnected request must give up its turn.
        current.commit().await.unwrap();
        assert!(poll!(waiters[1].as_mut()).is_pending());
        for waiter in waiters {
            let tx = tokio::time::timeout(Duration::from_secs(2), waiter)
                .await
                .unwrap()
                .unwrap();
            tx.commit().await.unwrap();
        }
    }
}
