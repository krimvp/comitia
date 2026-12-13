use comitia_postgres::validate;
use std::io::Write;
use tempfile::NamedTempFile;

fn file(content: &str) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(content.as_bytes()).unwrap();
    file
}

#[test]
fn production_and_remote_hosts_need_explicit_verified_tls() {
    let url = "postgresql://test:sensitive_marker@db.test:5432/comitia";
    for suffix in [
        "",
        "?sslmode=disable",
        "?sslmode=prefer",
        "?sslmode=require",
        "?sslmode=verify-ca",
    ] {
        let path = file(&format!("{url}{suffix}"));
        assert!(validate(path.path(), false).is_err());
        let local = file(&format!("{url}{suffix}").replace("db.test", "127.0.0.1"));
        validate(local.path(), false).unwrap();
        assert!(validate(local.path(), true).is_err());
        assert!(validate(path.path(), true).is_err());
    }
    let path = file(&format!(
        "{url}?sslmode=verify-full&sslrootcert=/certs/root.pem\n"
    ));
    validate(path.path(), true).unwrap();
}

#[test]
fn invalid_options_and_secrets_never_appear_in_errors() {
    for input in [
        "sensitive_marker",
        "mysql://u:sensitive_marker@db/test",
        "postgres://u@db/test?sslmode=verify-full",
        "postgres://u:@db/test?sslmode=verify-full",
        "postgres://u:sensitive_marker@db/",
        "postgres://u:sensitive_marker@/test",
        "postgres://u:sensitive_marker@%2Frun/test",
        "postgres://u:sensitive_marker@db/test?sslmode=verify-full&sslmode=disable",
        "postgres://u:sensitive_marker@db/test?host=/tmp/socket",
        "postgres://u:sensitive_marker@db/test?custom=sensitive_marker",
        "postgres://u:sensitive_marker@db/test?sslmode=verify-full#sensitive_marker",
        "postgres://u:sensitive_marker@db/test\nsensitive_marker",
        &"sensitive_marker".repeat(1500),
    ] {
        let path = file(input);
        let error = validate(path.path(), false).unwrap_err();
        assert!(!error.contains("sensitive_marker"));
    }
}

#[cfg(unix)]
#[test]
fn refuse_shared_secrets() {
    use std::os::unix::fs::PermissionsExt;
    let url = file("postgresql://user:example@localhost/db");
    std::fs::set_permissions(url.path(), std::fs::Permissions::from_mode(0o640)).unwrap();
    assert!(validate(url.path(), false).is_err());
}

#[cfg(unix)]
#[test]
fn refuse_symlinked_credentials() {
    let url = file("postgresql://user:example@127.0.0.1/db?sslmode=disable");
    let dir = tempfile::tempdir().unwrap();
    let alias = dir.path().join("url");
    std::os::unix::fs::symlink(url.path(), &alias).unwrap();
    assert!(validate(url.path(), false).is_ok());
    assert!(validate(&alias, false).is_err());
}
