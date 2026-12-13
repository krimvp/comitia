# Comitia Rust operator pilot

Use this alpha for rehearsals with disposable databases. Keep running the Go daemon and installer. The [migration plan](../../docs/rust-migration.md) tracks the remaining work.

## Build and inspect

Run from the repository root with rustup and a C compiler for bundled SQLite. The repository pins Rust and tracks Cargo.lock. Keep each release in a separate directory so you can still inspect an older snapshot with its matching tool.

```sh
cargo build --locked --release -p comitia-cli
pilot=target/release/comitia-rs
"$pilot" version
"$pilot" --config local.toml config show --redacted
"$pilot" --config local.toml config validate
"$pilot" --config local.toml db status
"$pilot" --config local.toml doctor
```

See [configuration examples and precedence](../comitia-config/README.md) for `local.toml`. Settings validation runs offline. It checks PostgreSQL URL file contents when configured. SQLite file checks occur during database inspection. Commands return JSON on success. Exit 1 indicates an operational or configuration error and exit 2 indicates incorrect usage. Diagnostics omit paths and database contents. `doctor` combines the version, redacted settings and `db verify`.

### Go SQLite

Use an offline, consistent single-file backup of the current Go database. Stop all writes to that copy and keep it in a trusted directory with mode 0600 or 0400 on the file. Never copy a live main file alone or discard WAL files. A live database may change during inspection. Sidecars, symlinks, missing files and group or world file permissions on Unix cause rejection.

`db status` checks version 1, the [reviewed schema and generation markers](../comitia-sqlite/go-v1.json), and empty repair queues. The match is conservative. A valid older or customized database can fail these checks. Review the Go schema and use the matching Go release on a separate copy for repairs. `db verify` adds SQLite integrity and foreign key checks. Rust cannot write or migrate SQLite. These checks do not prove application-level consistency.

### PostgreSQL

Use a dedicated database and restrict schema creation to trusted operators. Keep each connection URL in a separate private, single-line UTF-8 file of at most 8192 bytes. Use mode 0600 or 0400 on Unix. Supply user, password, TCP host and database, with URL escaping for reserved characters. The only supported query parameters are `sslmode` and `sslrootcert`. Unset libpq connection environment overrides. Remote connections and all production connections require `sslmode=verify-full`. Unverified local tests require a literal loopback IP and production disabled.

1. Provision an empty test database. Give the migrator database CREATE permission and ownership of the dedicated `comitia` schema it creates. Keep the migration ledger writable only by that identity. Back up before any upgrade.
2. Run `comitia-rs --config migrator.toml db status` with the migrator URL file. A fresh database reports version 0 with two migrations pending. Status makes no writes.
3. Run `comitia-rs --config migrator.toml db migrate` once. The command serializes migrations with a transaction advisory lock. It records checksums, rejects unknown or failed history and rolls back failed DDL. If the commit outcome is uncertain, reconnect and inspect status before retrying.
4. Give the verification identity USAGE on the schema and SELECT on its tables, including the ledger. Refresh privileges after adding tables. Run `comitia-rs --config reader.toml db verify`. Verification requires current history and readable expected columns. It does not compare every constraint, index or row. No runtime database user is needed yet.
5. Version 1 introduces principals, sessions, workspaces, contexts and grants. Version 2 adds context archives and creator grants. Keep applied SQL files immutable and add numbered migrations for changes. Older tools reject future history. Revert to a verified pre-upgrade snapshot in isolation if recovery is needed. There are no automatic down migrations.

## Reproduce the checks

The PostgreSQL script needs Docker and the OpenSSL command. It launches a temporary PostgreSQL 17 container on loopback. All test databases and credentials are disposable. Run the following in a clean environment without PostgreSQL connection overrides.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --locked -p comitia-cli
work=$(mktemp -d)
go build -o "$work/comitia" ./cmd/comitia
python3 tests/conformance/run.py --binary "$work/comitia"
python3 tests/migration/sqlite.py --go "$work/comitia" --rust target/debug/comitia-rs
python3 crates/comitia-postgres/test_postgres.py
```

To test against the actual predecessor, build `comitia-rs` from commit `fa47383` in a separate checkout and supply `--previous /path/to/that/comitia-rs` to the PostgreSQL script. The default test reconstructs the version 1 schema in the container.
