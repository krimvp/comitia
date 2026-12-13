# Rust operator configuration

These settings apply to `comitia-rs` during the [migration](../../docs/rust-migration.md). The Rust tool defaults to inspecting `comitia.db` in the working directory. It only loads TOML when you provide a filename.

For a local SQLite copy, save the following as `local.toml` next to the copy and run `comitia-rs --config local.toml config validate`.

```toml
[database]
path = "copy.db"
```

For PostgreSQL, supply the location of a separate private file containing the connection URL. The PostgreSQL adapter checks the file and URL during validation. Use a private single-line file (0600 or 0400) of at most 8192 bytes containing a URL such as `postgresql://user:password@db.example.org/comitia?sslmode=verify-full`. URL-escape credentials. Only `sslmode` and `sslrootcert` query options are accepted. Unset libpq connection variables. Production requires an absolute filename. Verified TLS is mandatory in production and for every host except literal loopback IPs. Keep the configuration and its parent directories writable only by trusted operators.

```toml
production = true

[database]
url_file = "/run/secrets/comitia-postgres"
```

Flags override environment variables, which override TOML. If no backend was selected, `COMITIA_DB` sets the local SQLite path. Selecting a database replaces the entire previous database setting. Set only one database per source. Relative paths in TOML resolve from the configuration file's directory. Other relative paths resolve from the working directory.

| Flag | Environment | TOML |
| --- | --- | --- |
| `--config` | `COMITIA_RS_CONFIG` | — |
| `--production true` or `--production false` | `COMITIA_RS_PRODUCTION` | `production` |
| `--sqlite-path` | `COMITIA_RS_SQLITE_PATH` | `database.path` |
| `--postgres-url-file` | `COMITIA_RS_POSTGRES_URL_FILE` | `database.url_file` |

Configuration files must be regular UTF-8 files of at most 64 KiB without group or public write permission. Use regular files for settings, session tokens and PostgreSQL URLs. Symlinks are refused. Unknown TOML keys and unknown `COMITIA_RS_` variables fail validation. Diagnostics hide paths and omit raw TOML.
