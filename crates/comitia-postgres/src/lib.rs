//! PostgreSQL migrations and verified runtime connections.
use serde_json::{Value, json};
use sqlx::migrate::{Migrate, Migrator};
use sqlx::postgres::{PgConnectOptions, PgConnection, PgSslMode};
use sqlx::{ConnectOptions, Connection, Executor};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

static MIGRATIONS: Migrator = sqlx::migrate!("../../migrations/postgres");
pub fn expected_history() -> impl Iterator<Item = (i64, &'static [u8])> {
    MIGRATIONS.iter().map(|m| (m.version, m.checksum.as_ref()))
}

// Alpha.5 retired an obsolete name in the first SQL comment. The statements
// are byte-identical. Accept only the two pinned digests for this transition,
// without rewriting an installed ledger or masking future drift.
pub fn matches_checksum(version: i64, actual: &[u8], expected: &[u8]) -> bool {
    const PREVIOUS: &[u8] = &[
        148, 157, 157, 31, 47, 142, 114, 176, 244, 39, 100, 224, 65, 215, 15, 103, 233, 127, 5,
        146, 204, 183, 107, 66, 17, 5, 96, 31, 208, 104, 108, 104, 176, 201, 213, 160, 144, 143,
        43, 56, 123, 47, 18, 10, 99, 30, 227, 178,
    ];
    const CURRENT: &[u8] = &[
        170, 34, 186, 134, 41, 238, 225, 151, 164, 107, 11, 15, 208, 135, 64, 95, 16, 210, 1, 232,
        65, 183, 52, 226, 89, 11, 241, 29, 19, 136, 42, 20, 74, 37, 241, 182, 254, 3, 156, 181,
        228, 178, 15, 90, 142, 110, 91, 143,
    ];
    actual == expected || (version == 1 && actual == PREVIOUS && expected == CURRENT)
}

const BAD_FILE: &str = "PostgreSQL URL file must be a readable, private regular file";
const BAD_URL: &str = "invalid PostgreSQL URL or unsupported connection option";
const HISTORY: &str = "cannot read PostgreSQL migration history";
const DRIFT: &str = "PostgreSQL migration history is incompatible with this binary";
const SCHEMA: &str = "PostgreSQL schema is incomplete or inaccessible";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Status,
    Migrate,
    Verify,
    VerifyRuntime,
}

/// Check the secret and connection settings offline. Never include a path,
/// connection string or driver error in output.
pub fn validate(url_file: &Path, production: bool) -> Result<(), &'static str> {
    options(url_file, production).map(drop)
}

fn options(path: &Path, production: bool) -> Result<PgConnectOptions, &'static str> {
    // PgConnectOptions inherits these independently of the application's
    // configuration layers. Reject them before parsing (including pgpass).
    if [
        "PGHOST",
        "PGHOSTADDR",
        "PGPORT",
        "PGUSER",
        "PGDATABASE",
        "PGPASSWORD",
        "PGPASSFILE",
        "PGSSLROOTCERT",
        "PGSSLCERT",
        "PGSSLKEY",
        "PGSSLMODE",
        "PGAPPNAME",
        "PGOPTIONS",
    ]
    .iter()
    .any(|key| std::env::var_os(key).is_some())
    {
        return Err("unset PostgreSQL client environment overrides and use a private URL file");
    }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(BAD_FILE);
    }
    let file = File::open(path).map_err(|_| BAD_FILE)?;
    let metadata = file.metadata().map_err(|_| BAD_FILE)?;
    if !metadata.is_file() {
        return Err(BAD_FILE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(BAD_FILE);
        }
    }

    let mut secret = String::new();
    file.take(8193)
        .read_to_string(&mut secret)
        .map_err(|_| BAD_FILE)?;
    let url = secret.trim_end_matches(['\r', '\n']);
    if secret.len() > 8192 || url.contains(['#', '\0']) || url.contains(char::is_whitespace) {
        return Err(BAD_URL);
    }
    let address = url
        .strip_prefix("postgresql://")
        .or_else(|| url.strip_prefix("postgres://"))
        .ok_or(BAD_URL)?;
    let (location, query) = address.split_once('?').unwrap_or((address, ""));
    let (authority, database) = location.split_once('/').ok_or(BAD_URL)?;
    let (user, host) = authority.rsplit_once('@').ok_or(BAD_URL)?;
    if user.is_empty()
        || user.starts_with(':')
        || user.contains('@')
        || host.is_empty()
        || host.starts_with(':')
        || database.is_empty()
        || database.contains('/')
        || matches!(database, "." | "..")
    {
        return Err(BAD_URL);
    }
    if !matches!(user.split_once(':'), Some((_, password)) if !password.is_empty()) {
        return Err("a PostgreSQL password is required in the private URL file");
    }

    // SQLx warns with the raw value of unrecognized parameters. Reject those
    // before invoking the driver, including host and socket overrides.
    let mut mode = None;
    let mut root = None;
    if !query.is_empty() {
        for option in query.split('&') {
            let (key, value) = option.split_once('=').ok_or(BAD_URL)?;
            match key {
                "sslmode" if mode.is_none() => mode = Some(value),
                "sslrootcert" if root.is_none() && !value.is_empty() => root = Some(value),
                _ => return Err(BAD_URL),
            }
        }
    }
    let opts: PgConnectOptions = url.parse().map_err(|_| BAD_URL)?;
    if opts.get_socket().is_some() || opts.get_database().is_none() {
        return Err(BAD_URL);
    }
    let loopback = opts
        .get_host()
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback());
    if (production || !loopback)
        && (mode != Some("verify-full") || !matches!(opts.get_ssl_mode(), PgSslMode::VerifyFull))
    {
        return Err("production or remote PostgreSQL requires sslmode=verify-full");
    }
    Ok(opts.application_name("comitia").disable_statement_logging())
}

pub async fn run(url_file: &Path, production: bool, action: Action) -> Result<Value, &'static str> {
    let opts = options(url_file, production)?;
    let mut conn = tokio::time::timeout(Duration::from_secs(10), PgConnection::connect_with(&opts))
        .await
        .map_err(|_| "PostgreSQL connection timed out")?
        .map_err(|_| "cannot connect to PostgreSQL")?;
    let mut tx = conn.begin().await.map_err(|_| HISTORY)?;
    if action == Action::Migrate {
        // Serialize creation of the namespace as well as migration application.
        // READ COMMITTED gives the waiter a fresh snapshot after taking the lock.
        tx.execute("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(|_| HISTORY)?;
        tx.execute("SET LOCAL lock_timeout = '10s'")
            .await
            .map_err(|_| HISTORY)?;
        tx.execute("SELECT pg_catalog.pg_advisory_xact_lock(4850180524445458689)")
            .await
            .map_err(|_| "cannot acquire PostgreSQL migration lock")?;
        tx.execute("CREATE SCHEMA IF NOT EXISTS comitia")
            .await
            .map_err(|_| "cannot create PostgreSQL schema")?;
    } else {
        tx.execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await
            .map_err(|_| HISTORY)?;
    }
    tx.execute("SET LOCAL statement_timeout = '30s'")
        .await
        .map_err(|_| HISTORY)?;
    tx.execute("SET LOCAL search_path = comitia")
        .await
        .map_err(|_| HISTORY)?;

    let applied = check_history(&mut tx).await?;
    if applied > 0 {
        check_schema(&mut tx, applied).await?;
    }
    if action == Action::Migrate {
        tx.ensure_migrations_table(&MIGRATIONS.table_name)
            .await
            .map_err(|_| HISTORY)?;
        for migration in MIGRATIONS.iter().skip(applied) {
            tx.apply(&MIGRATIONS.table_name, migration)
                .await
                .map_err(|_| "PostgreSQL migration failed")?;
        }
    }
    let count = if action == Action::Migrate {
        check_history(&mut tx).await?
    } else {
        applied
    };
    let pending = MIGRATIONS.iter().count() - count;
    if action != Action::Status && pending != 0 {
        return Err("PostgreSQL has pending migrations");
    }
    if count != applied {
        check_schema(&mut tx, count).await?;
    }
    if action == Action::VerifyRuntime {
        check_runtime(&mut tx).await?;
    }
    tx.commit()
        .await
        .map_err(|_| "PostgreSQL transaction outcome unknown, check db status")?;
    Ok(json!({
        "backend": "postgres",
        "version": MIGRATIONS.iter().take(count).next_back().map_or(0, |m| m.version),
        "pending": pending,
        "status": if pending == 0 { "current" } else { "pending" }
    }))
}

// The applied versions must be an exact prefix, including successful checksums.
// Never create SQLx's metadata table just to inspect a fresh database.
async fn check_history(conn: &mut PgConnection) -> Result<usize, &'static str> {
    let exists: bool =
        sqlx::query_scalar("SELECT to_regclass('comitia._sqlx_migrations') IS NOT NULL")
            .fetch_one(&mut *conn)
            .await
            .map_err(|_| HISTORY)?;
    let history = if exists {
        if conn
            .dirty_version(&MIGRATIONS.table_name)
            .await
            .map_err(|_| HISTORY)?
            .is_some()
        {
            return Err(DRIFT);
        }
        conn.list_applied_migrations(&MIGRATIONS.table_name)
            .await
            .map_err(|_| HISTORY)?
    } else {
        Vec::new()
    };
    if history.is_empty() {
        // Never adopt an existing database with absent or truncated history.
        let occupied: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM pg_catalog.pg_class WHERE relnamespace =
             to_regnamespace('comitia') AND relkind IN ('r','v','m','f','p','S')
             AND relname <> '_sqlx_migrations')",
        )
        .fetch_one(&mut *conn)
        .await
        .map_err(|_| HISTORY)?;
        if occupied {
            return Err(DRIFT);
        }
    }
    let mut expected = MIGRATIONS.iter();
    for row in &history {
        let migration = expected.next().ok_or(DRIFT)?;
        if row.version != migration.version
            || !matches_checksum(row.version, &row.checksum, &migration.checksum)
        {
            return Err(DRIFT);
        }
    }
    Ok(history.len())
}

async fn check_schema(conn: &mut PgConnection, applied: usize) -> Result<(), &'static str> {
    // Resolve every required column without scanning any application data.
    conn.execute(
        "SELECT id, name, admin, created_at FROM comitia.principals LIMIT 0;
         SELECT id, principal_id, parent_id, token_hash, expires_at, revoked_at, created_at
             FROM comitia.sessions LIMIT 0;
         SELECT id, name, created_at FROM comitia.workspaces LIMIT 0;
         SELECT id, workspace_id, name, created_at FROM comitia.contexts LIMIT 0;
         SELECT id, session_id, context_id, parent_grant_id, issuer_session_id,
                permissions, expires_at, revoked_at, created_at FROM comitia.grants LIMIT 0",
    )
    .await
    .map_err(|_| SCHEMA)?;
    if applied >= 2 {
        conn.execute(
            "SELECT context_id, archived_at FROM comitia.context_archives LIMIT 0;
             SELECT context_id, creator_grant_id, creating_grant_id
                 FROM comitia.context_creators LIMIT 0",
        )
        .await
        .map_err(|_| SCHEMA)?;
    }
    if applied >= 3 {
        conn.execute(
            "SELECT id,context_id,session_id,instance_id,instance_label,dedupe_key,body,seq,envelope,created_at,
                    attempt_task_id,attempt_version,attempt_token_hash FROM comitia.messages LIMIT 0;
             SELECT id,context_id,title,body,status,outcome_reason,lease_owner_session_id,lease_instance,
                    lease_label,lease_version,lease_expires_at,lease_token_hash,created_at,updated_at FROM comitia.tasks LIMIT 0;
             SELECT session_id,operation_id,fingerprint,result FROM comitia.task_mutation_receipts LIMIT 0;
             SELECT session_id,instance_id,context_id,seq,updated_at FROM comitia.acks LIMIT 0"
        ).await.map_err(|_| SCHEMA)?;
    }
    if applied >= 4 {
        conn.execute(
            "SELECT context_id,parent_context_id,task_id,creator_session_id,parent_readable FROM comitia.context_parents LIMIT 0;
             SELECT id,context_id,kind,uri,created_at FROM comitia.refs LIMIT 0;
             SELECT session_id,context_id,instance_id,label,last_seen,resume FROM comitia.instance_presence LIMIT 0;
             SELECT id,occurred_at,session_id,operation,context_id,subject_id FROM comitia.audit_events LIMIT 0"
        ).await.map_err(|_| SCHEMA)?;
    }
    if applied >= 5 {
        conn.execute("SELECT authentication FROM comitia.audit_events LIMIT 0")
            .await
            .map_err(|_| SCHEMA)?;
    }
    if applied >= 6 {
        conn.execute(
            "SELECT session_id,issuer,subject FROM comitia.federated_users LIMIT 0;
            SELECT session_id,context_id,expires_at FROM comitia.federated_presence LIMIT 0",
        )
        .await
        .map_err(|_| SCHEMA)?;
    }
    if applied >= 7 {
        conn.execute(
            "SELECT session_id,name,owner,mode,issuer,subject,client_id,token_hash,status,
                    generation,synced,action,valid_after,requested_by,updated_at
             FROM comitia.agents LIMIT 0",
        )
        .await
        .map_err(|_| SCHEMA)?;
    }
    let complete: bool = sqlx::query_scalar(include_str!("verify_constraints.sql"))
        .bind(applied as i32)
        .fetch_one(&mut *conn)
        .await
        .map_err(|_| SCHEMA)?;
    if !complete {
        return Err(SCHEMA);
    }
    Ok(())
}

/// Check the actual service login, independently of the schema-owner migration path.
pub async fn check_runtime(conn: &mut PgConnection) -> Result<(), &'static str> {
    let allowed: bool = sqlx::query_scalar(include_str!("runtime_privileges.sql"))
        .fetch_one(conn)
        .await
        .map_err(|_| "cannot verify PostgreSQL runtime grants")?;
    if !allowed {
        return Err("unsafe or incomplete PostgreSQL runtime grants");
    }
    Ok(())
}

/// Runtime connections never run DDL. Each transaction selects the schema
/// explicitly, without relying on search paths inherited from the server.
pub async fn open(url_file: &Path, production: bool) -> Result<sqlx::PgPool, &'static str> {
    run(url_file, production, Action::Verify).await?;
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(12)
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options(url_file, production)?)
        .await
        .map_err(|_| HISTORY)
}
