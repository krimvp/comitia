//! Strict operator configuration. The backend owns secret loading and validation.

use std::{
    env,
    ffi::OsString,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use clap::Args;
use serde::Deserialize;
use serde_json::{Value, json};

pub struct Config {
    pub production: bool,
    pub database: Database,
}

#[derive(PartialEq, Eq)]
pub enum Database {
    Sqlite { path: PathBuf },
    Postgres { url_file: PathBuf },
}

#[derive(Default, Args)]
pub struct Overrides {
    /// Require PostgreSQL with verified TLS (true or false).
    #[arg(long, global = true)]
    pub production: Option<bool>,
    /// Inspect a local SQLite database.
    #[arg(
        long,
        alias = "db",
        global = true,
        conflicts_with = "postgres_url_file"
    )]
    pub sqlite_path: Option<PathBuf>,
    /// File containing the PostgreSQL URL.
    #[arg(long, global = true)]
    pub postgres_url_file: Option<PathBuf>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    production: Option<bool>,
    database: Option<DatabaseSettings>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DatabaseSettings {
    path: Option<PathBuf>,
    url_file: Option<PathBuf>,
}

impl Config {
    /// No implicit configuration file or connection to a database.
    pub fn load(path: Option<&Path>, overrides: Overrides) -> Result<Self, &'static str> {
        Self::load_with_env(path, overrides, env::vars_os())
    }

    fn load_with_env(
        path: Option<&Path>,
        flags: Overrides,
        vars: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Result<Self, &'static str> {
        let (config_file, env, fallback) = environment(vars)?;
        let path = path.or(config_file.as_deref());
        let file = path.map(read_settings).transpose()?.unwrap_or_default();
        let production = flags
            .production
            .or(env.production)
            .or(file.production)
            .unwrap_or(false);
        let file_base = path.and_then(Path::parent).filter(|_| !production);
        let file_database = match file.database {
            None => None,
            Some(DatabaseSettings {
                path: None,
                url_file: None,
            }) => {
                return Err("database requires path or url_file");
            }
            Some(db) => database(db.path, db.url_file, file_base)?,
        };
        let selected = database(flags.sqlite_path, flags.postgres_url_file, None)?
            .or(database(env.sqlite_path, env.postgres_url_file, None)?)
            .or(file_database);
        let database = if let Some(selected) = selected {
            selected
        } else {
            database(fallback, None, None)?.unwrap_or_else(|| Database::Sqlite {
                path: "comitia.db".into(),
            })
        };
        if production
            && !matches!(&database, Database::Postgres { url_file } if url_file.is_absolute())
        {
            return Err("production requires an absolute PostgreSQL URL file path");
        }
        Ok(Self {
            production,
            database,
        })
    }

    /// Use an allowlist so new settings and raw values are never logged by default.
    pub fn redacted(&self) -> Value {
        let database = match self.database {
            Database::Sqlite { .. } => json!({"backend": "sqlite", "path": "[redacted]"}),
            Database::Postgres { .. } => json!({"backend": "postgres", "url_file": "[redacted]"}),
        };
        json!({"production": self.production, "database": database})
    }
}

fn environment(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<(Option<PathBuf>, Overrides, Option<PathBuf>), &'static str> {
    let mut env = Overrides::default();
    let mut config_file = None;
    let mut fallback = None;
    for (key, value) in vars {
        if key == "COMITIA_DB" && !value.is_empty() {
            fallback = Some(PathBuf::from(value));
            continue;
        }
        let Some(name) = key.as_encoded_bytes().strip_prefix(b"COMITIA_RS_") else {
            continue;
        };
        match name {
            b"CONFIG" => config_file = Some(PathBuf::from(value)),
            b"PRODUCTION" => {
                env.production = Some(match value.to_str() {
                    Some("true") => true,
                    Some("false") => false,
                    _ => return Err("COMITIA_RS_PRODUCTION must be true or false"),
                })
            }
            b"SQLITE_PATH" => env.sqlite_path = Some(value.into()),
            b"POSTGRES_URL_FILE" => env.postgres_url_file = Some(value.into()),
            _ => return Err("unknown COMITIA_RS_ setting"),
        }
    }

    Ok((config_file, env, fallback))
}

fn database(
    path: Option<PathBuf>,
    url_file: Option<PathBuf>,
    base: Option<&Path>,
) -> Result<Option<Database>, &'static str> {
    let resolve = |p: PathBuf| {
        let s = p.to_string_lossy();
        if s.trim().is_empty() || s.contains("://") || s.chars().any(char::is_control) {
            return Err("expected a nonempty file path");
        }
        Ok(match base {
            Some(dir) => dir.join(p),
            None => p,
        })
    };
    Ok(match (path, url_file) {
        (None, None) => None,
        (Some(path), None) => Some(Database::Sqlite {
            path: resolve(path)?,
        }),
        (None, Some(url_file)) => Some(Database::Postgres {
            url_file: resolve(url_file)?,
        }),
        (Some(_), Some(_)) => return Err("choose one database per configuration source"),
    })
}

fn read_settings(path: &Path) -> Result<Settings, &'static str> {
    const MAX_SIZE: u64 = 64 * 1024;
    const UNREADABLE: &str =
        "configuration must be a readable regular UTF-8 file of at most 64 KiB";
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(UNREADABLE);
    }
    let file = File::open(path).map_err(|_| UNREADABLE)?;
    let metadata = file.metadata().map_err(|_| UNREADABLE)?;
    if !metadata.is_file() {
        return Err(UNREADABLE);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o022 != 0 {
            return Err("configuration must not be writable by group or others");
        }
    }
    let mut contents = String::new();
    file.take(MAX_SIZE + 1)
        .read_to_string(&mut contents)
        .map_err(|_| UNREADABLE)?;
    if contents.len() as u64 > MAX_SIZE {
        return Err(UNREADABLE);
    }
    // A TOML error includes source snippets that may contain credentials.
    toml::from_str(&contents).map_err(|_| "invalid configuration TOML or unknown setting")
}

#[cfg(test)]
mod tests;
