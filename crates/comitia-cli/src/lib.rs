//! Rust alpha server, client, and operator commands.
mod client;
mod runtime;
use std::{path::PathBuf, process::ExitCode};

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use comitia_config::{Config, Database, Overrides};
use comitia_postgres::Action;
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    name = "comitia",
    version,
    about = "Comitia Rust alpha server, client and database operations"
)]
struct Cli {
    /// Explicit TOML configuration file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Trusted access-token policy for this daemon or local call.
    #[arg(long, global = true)]
    identity_policy: Option<PathBuf>,
    /// Base URL for remote requests, without /v1.
    #[arg(long, global = true)]
    server_url: Option<String>,
    /// Private file containing a session token for client requests.
    #[arg(long, global = true)]
    credential_file: Option<PathBuf>,
    /// Private OAuth client credentials and pinned HTTPS server for an agent.
    #[arg(long, global = true, conflicts_with_all = ["credential_file", "server_url", "identity_policy"])]
    agent_file: Option<PathBuf>,
    #[command(flatten)]
    overrides: Overrides,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Initialize a fresh Rust database and issue an owner credential once.
    Bootstrap {
        #[arg(long, default_value = "owner")]
        name: String,
        /// Lifetime in seconds or a duration such as 24h.
        #[arg(long, alias="ttl", value_parser=client::duration, default_value="86400")]
        ttl_seconds: i64,
    },
    /// Offline last-admin recovery. Issue a 15-minute credential with no conversation grants.
    RecoverAdmin {
        #[arg(long)]
        principal_id: String,
    },
    /// Serve authenticated HTTP on a loopback address.
    Serve {
        #[arg(long, default_value = "127.0.0.1:8390")]
        listen: std::net::SocketAddr,
    },
    /// Call a canonical route with a JSON request on stdin.
    Call { route: String },
    /// Bridge MCP stdio to a remote Comitia service.
    Mcp {
        /// Save delegated sessions in this private directory.
        #[arg(long)]
        sessions_dir: Option<PathBuf>,
    },
    /// Check direct local context permissions.
    CredentialCheck {
        #[arg(long)]
        context_id: String,
        #[arg(long, default_value="read",value_parser=client::permissions)]
        permissions: i64,
    },
    #[command(flatten)]
    Client(Box<client::Client>),
    /// Check or display the effective configuration.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Inspect a database or explicitly apply database migrations.
    #[command(subcommand)]
    Db(DbCommand),
    /// Check the configuration and verify the database without applying changes.
    Doctor,
    /// Print the pilot version as JSON.
    Version,
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Validate settings and any PostgreSQL URL file offline.
    Validate,
    /// Show effective settings. Paths and credentials are always redacted.
    Show {
        /// Accepted for clarity. Unredacted output is never supported.
        #[arg(long)]
        redacted: bool,
    },
}

#[derive(Subcommand)]
enum DbCommand {
    /// Read schema state without changing the database.
    Status,
    /// Check schema state and integrity. Requires all migrations to be applied.
    Verify,
    /// Import a verified, standalone legacy v1 SQLite snapshot into an empty Rust store.
    ImportSqlite {
        #[arg(long)]
        source: PathBuf,
    },
    /// Back up a Rust SQLite database to a new file.
    Backup {
        #[arg(long)]
        output: PathBuf,
    },
    /// Restore a Rust backup to a new configured SQLite path.
    Restore {
        #[arg(long)]
        source: PathBuf,
    },
    /// Apply pending migrations to PostgreSQL or an offline Rust SQLite store.
    Migrate,
}

async fn database(config: &Config, command: DbCommand) -> Result<Value, &'static str> {
    match &command {
        DbCommand::ImportSqlite { source } => {
            return comitia_storage::import_sqlite(source, config).await;
        }
        DbCommand::Backup { output } => {
            let Database::Sqlite { path } = &config.database else {
                return Err("use pg_dump for PostgreSQL");
            };
            comitia_sqlite::backup(path, output).await?;
            return Ok(json!({"backup":"verified"}));
        }
        DbCommand::Restore { source } => {
            let Database::Sqlite { path } = &config.database else {
                return Err("use pg_restore for PostgreSQL");
            };
            comitia_sqlite::restore(source, path).await?;
            return Ok(json!({"restore":"verified"}));
        }
        _ => {}
    }
    match &config.database {
        Database::Sqlite { path } => {
            if matches!(command, DbCommand::Migrate) {
                return comitia_sqlite::migrate(path).await;
            }
            let verify = matches!(command, DbCommand::Verify);
            if comitia_sqlite::is_native(path) {
                comitia_sqlite::native_status(path, verify).await
            } else {
                comitia_sqlite::inspect(path, verify).await
            }
        }
        Database::Postgres { url_file } => {
            let action = match command {
                DbCommand::Status => Action::Status,
                DbCommand::Verify => Action::Verify,
                DbCommand::Migrate => Action::Migrate,
                _ => unreachable!(),
            };
            comitia_postgres::run(url_file, config.production, action).await
        }
    }
}

async fn operator(cli: Cli) -> Result<Value, &'static str> {
    let version = env!("CARGO_PKG_VERSION");
    let config = Config::load(cli.config.as_deref(), cli.overrides)?;
    match cli.command {
        Command::Config(ConfigCommand::Show { .. }) => {
            let mut shown = config.redacted();
            if cli.identity_policy.is_some() {
                shown["identity_policy"] = json!("[redacted]")
            }
            Ok(shown)
        }
        Command::Config(ConfigCommand::Validate) => {
            if let Some(path) = cli.identity_policy {
                comitia_identity::Verifier::load(&path)?;
            }
            if let Database::Postgres { url_file } = &config.database {
                comitia_postgres::validate(url_file, config.production)?;
            }
            Ok(json!({"valid":true}))
        }
        Command::Db(command) => database(&config, command).await,
        Command::Doctor => {
            if let Some(path) = cli.identity_policy {
                comitia_identity::Verifier::load(&path)?;
            }
            let check = match &config.database {
                Database::Postgres { url_file } if config.production => {
                    comitia_postgres::run(url_file, true, Action::VerifyRuntime).await?
                }
                _ => database(&config, DbCommand::Verify).await?,
            };
            Ok(json!({"version":version, "config":config.redacted(), "database":check}))
        }
        _ => unreachable!(),
    }
}

#[tokio::main(flavor = "current_thread")]
pub async fn run(name: &'static str) -> ExitCode {
    let v1 = name == "comitia";
    let args = Cli::command().name(name).try_get_matches();
    let cli = match args.and_then(|m| Cli::from_arg_matches(&m)) {
        Ok(cli) => cli,
        Err(error) if !error.use_stderr() => error.exit(),
        // Malformed arguments can include credentials. Never echo them.
        Err(_) => {
            return runtime::finish(
                Err(runtime::Failure(2, "invalid arguments. Run --help")),
                v1,
            );
        }
    };
    runtime::finish(runtime::execute(cli, name).await, v1)
}
