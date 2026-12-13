use serde_json::{Value, json};
use std::io::Write;
use std::process::Command;
use tempfile::NamedTempFile;

fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_comitia-rs"));
    command.env_clear();
    command
}

fn result(command: &mut Command, expected_code: i32) -> Value {
    let output = command.output().unwrap();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("sensitive-marker"));
    }
    assert_eq!(output.status.code(), Some(expected_code));
    if expected_code == 0 {
        assert!(output.stderr.is_empty());
        serde_json::from_slice(&output.stdout).unwrap()
    } else {
        assert!(output.stdout.is_empty());
        assert!(!output.stderr.is_empty());
        Value::Null
    }
}

#[test]
fn cli_redacts_arguments_toml_and_paths() {
    result(
        cli().args(["--production", "sensitive-marker", "config", "show"]),
        2,
    );
    result(cli().args(["db", "verify", "--sensitive-marker"]), 2);
    let mut file = NamedTempFile::new().unwrap();
    writeln!(file, "password = 'sensitive-marker'").unwrap();
    result(
        cli()
            .env("COMITIA_RS_CONFIG", file.path())
            .args(["config", "validate"]),
        1,
    );
    for args in [vec!["config", "show"], vec!["config", "show", "--redacted"]] {
        assert_eq!(
            result(
                cli()
                    .env("COMITIA_RS_SQLITE_PATH", "sensitive-marker")
                    .args(args),
                0
            ),
            json!({"production":false, "database":{"backend":"sqlite", "path":"[redacted]"}})
        );
    }
}

#[test]
fn validation_is_offline_and_enforces_production_tls() {
    for (mode, code) in [("disable", 1), ("verify-full", 0)] {
        let mut file = NamedTempFile::new().unwrap();
        writeln!(
            file,
            "postgresql://test:sensitive-marker@db.invalid/db?sslmode={mode}"
        )
        .unwrap();
        result(
            cli()
                .env("COMITIA_RS_PRODUCTION", "true")
                .args(["config", "validate", "--postgres-url-file"])
                .arg(file.path()),
            code,
        );
    }
    result(
        cli()
            .env("COMITIA_RS_PRODUCTION", "true")
            .args(["config", "validate"]),
        1,
    );
}

#[test]
fn version_works_with_invalid_settings_and_default_database_is_never_created() {
    let dir = tempfile::tempdir().unwrap();
    let version = result(cli().env("COMITIA_RS_CONFIG", "missing").arg("version"), 0);
    assert_eq!(version["version"], env!("CARGO_PKG_VERSION"));
    result(cli().current_dir(&dir).args(["config", "validate"]), 0);
    for action in ["status", "migrate", "verify"] {
        result(cli().current_dir(&dir).args(["db", action]), 1);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
