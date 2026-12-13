use super::*;
use clap::Parser;
use std::io::Write;
use tempfile::NamedTempFile;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    overrides: Overrides,
}

fn load(path: Option<&Path>, args: &[&str], vars: &[(&str, &str)]) -> Result<Config, &'static str> {
    let flags = Cli::try_parse_from(["test"].into_iter().chain(args.iter().copied()))
        .map_err(|_| "invalid flags")?
        .overrides;
    Config::load_with_env(path, flags, vars.iter().map(|&(k, v)| (k.into(), v.into())))
}

fn file(contents: &str) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(contents.as_bytes()).unwrap();
    file
}

#[test]
fn local_default_ignores_go_and_database_environment() {
    let config = load(
        None,
        &[],
        &[("COMITIA_DB", "other.db"), ("DATABASE_URL", "private")],
    )
    .unwrap();
    assert!(!config.production);
    assert!(
        matches!(config.database, Database::Sqlite { path } if path == Path::new("comitia.db"))
    );
}

#[test]
fn explicit_config_wins_and_file_paths_resolve_next_to_it() {
    let db = file("[database]\npath = 'input.db'");
    let config = load(
        Some(db.path()),
        &[],
        &[("COMITIA_RS_CONFIG", "missing.toml")],
    )
    .unwrap();
    assert!(
        matches!(config.database, Database::Sqlite { path } if path == db.path().with_file_name("input.db"))
    );
}

#[test]
fn environment_selects_configuration_and_absolute_postgres_secret_file() {
    let db = file("production = true");
    let url = db.path().with_file_name("url");
    let vars = [
        ("COMITIA_RS_CONFIG", db.path().to_str().unwrap()),
        ("COMITIA_RS_POSTGRES_URL_FILE", url.to_str().unwrap()),
    ];
    let config = load(None, &[], &vars).unwrap();
    assert!(config.production);
    assert!(matches!(config.database, Database::Postgres { url_file } if url_file == url));
}

#[test]
fn precedence_replaces_the_whole_backend_and_keeps_paths_private() {
    let db = file("production = true\n[database]\nurl_file = 'secret-name'");
    let env = [
        ("COMITIA_RS_CONFIG", db.path().to_str().unwrap()),
        ("COMITIA_RS_PRODUCTION", "false"),
        ("COMITIA_RS_SQLITE_PATH", "env.db"),
    ];
    let config = load(None, &[], &env).unwrap();
    assert!(!config.production);
    assert!(!config.redacted().to_string().contains("env.db"));
    assert!(matches!(config.database, Database::Sqlite { path } if path == Path::new("env.db")));

    let url = db.path().to_str().unwrap();
    let config = load(
        None,
        &["--production", "true", "--postgres-url-file", url],
        &env,
    )
    .unwrap();
    assert_eq!(
        config.redacted(),
        json!({
            "production": true,
            "database": {"backend": "postgres", "url_file": "[redacted]"}
        })
    );
    assert!(matches!(config.database, Database::Postgres {url_file} if url_file == db.path()));
}

#[test]
fn production_fails_closed_even_after_backend_override() {
    let db = file("production = true\n[database]\nurl_file = 'relative'");
    assert!(load(Some(db.path()), &[], &[]).is_err());
    assert!(load(Some(db.path()), &["--sqlite-path", "test.db"], &[]).is_err());
    assert!(load(None, &["--production", "true"], &[]).is_err());
    assert!(load(Some(db.path()), &["--production", "false"], &[]).is_ok());
}

#[test]
fn reject_invalid_config_without_echoing_input() {
    for input in [
        "password = 'secret'",
        "production = 'secret'",
        "[database]\nurl = 'secret'",
        "[database]",
        "[database]\npath = 'sqlite.db'\nurl_file = 'secret'",
        "[database]\nurl_file = 'postgres://secret'",
        "[database]\npath = '   '",
        "production = 1 # secret",
        &" ".repeat(65537),
    ] {
        let file = file(input);
        let error = load(Some(file.path()), &[], &[]).err().unwrap();
        assert!(!error.contains("secret"));
    }
    assert!(load(Some(Path::new("missing.toml")), &[], &[]).is_err());
}

#[test]
fn reject_unknown_invalid_or_conflicting_overrides() {
    for vars in [
        &[("COMITIA_RS_PRODCTION", "true")][..],
        &[("COMITIA_RS_PRODUCTION", "1")],
        &[
            ("COMITIA_RS_SQLITE_PATH", "x"),
            ("COMITIA_RS_POSTGRES_URL_FILE", "y"),
        ],
    ] {
        assert!(load(None, &[], vars).is_err());
    }
    assert!(
        load(
            None,
            &["--sqlite-path", "x", "--postgres-url-file", "y"],
            &[]
        )
        .is_err()
    );
}

#[cfg(unix)]
#[test]
fn rejects_symlink_and_group_writable_settings() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let config = file("");
    let dir = tempfile::tempdir().unwrap();
    let alias = dir.path().join("config");
    symlink(config.path(), &alias).unwrap();
    assert!(load(Some(&alias), &[], &[]).is_err());
    config
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o660))
        .unwrap();
    assert!(load(Some(config.path()), &[], &[]).is_err());
}
