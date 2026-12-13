//! Operator pilot only. The Go binary remains the daemon and agent client.
use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};
use comitia_config::{Config, Database, Overrides};
use comitia_postgres::Action;
use serde_json::{Value, json};

#[derive(Parser)]
#[command(
    name = "comitia-rs",
    version,
    about = "Comitia migration pilot for offline snapshots and PostgreSQL test databases"
)]
struct Cli {
    /// Explicit TOML configuration file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(flatten)]
    overrides: Overrides,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check or display the effective configuration.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Inspect a database or explicitly apply PostgreSQL migrations.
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

#[derive(Subcommand, Clone, Copy)]
enum DbCommand {
    /// Read schema state without changing the database.
    Status,
    /// Check schema state and integrity. Requires all migrations to be applied.
    Verify,
    /// Apply pending migrations to a PostgreSQL test database.
    Migrate,
}

async fn database(config: &Config, command: DbCommand) -> Result<Value, &'static str> {
    match &config.database {
        Database::Sqlite { path } => {
            if matches!(command, DbCommand::Migrate) {
                return Err("SQLite migration is disabled. Use the supported Go release");
            }
            comitia_sqlite::inspect(path, matches!(command, DbCommand::Verify)).await
        }
        Database::Postgres { url_file } => {
            let action = match command {
                DbCommand::Status => Action::Status,
                DbCommand::Verify => Action::Verify,
                DbCommand::Migrate => Action::Migrate,
            };
            comitia_postgres::run(url_file, config.production, action).await
        }
    }
}

async fn run(cli: Cli) -> Result<Value, &'static str> {
    let version = env!("CARGO_PKG_VERSION");
    if matches!(cli.command, Command::Version) {
        return Ok(json!({"name":"comitia-rs","version":version}));
    }
    let config = Config::load(cli.config.as_deref(), cli.overrides)?;
    match cli.command {
        Command::Config(ConfigCommand::Show { .. }) => Ok(config.redacted()),
        Command::Config(ConfigCommand::Validate) => {
            if let Database::Postgres { url_file } = &config.database {
                comitia_postgres::validate(url_file, config.production)?;
            }
            Ok(json!({"valid":true}))
        }
        Command::Db(command) => database(&config, command).await,
        Command::Doctor => {
            let check = database(&config, DbCommand::Verify).await?;
            Ok(json!({"version":version, "config":config.redacted(), "database":check}))
        }
        Command::Version => unreachable!(),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) if !error.use_stderr() => error.exit(),
        // Clap's standard diagnostics may echo malformed arguments verbatim.
        Err(_) => {
            eprintln!("invalid arguments. Run comitia-rs --help");
            return ExitCode::from(2);
        }
    };
    match run(cli).await {
        Ok(value) => {
            println!("{value}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}
