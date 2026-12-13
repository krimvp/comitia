# Choose a database

Use SQLite for a local service or PostgreSQL for a shared deployment.
`comitia-rs` defaults to `comitia.db` in the working directory. It reads a
TOML file only when you specify one.

## Local SQLite

Save `local.toml` beside the database. Outside production, Comitia resolves
relative paths in TOML from the file's directory. It resolves other relative
paths from the working directory.

```toml
[database]
path = "copy.db"
```

Check settings offline with `comitia-rs --config local.toml config validate`.
Use `config show` to see the effective settings with sensitive values hidden.

## PostgreSQL

Keep the connection URL in a separate private file. Production requires an
absolute path to that file.

```toml
production = true

[database]
url_file = "/run/secrets/comitia-postgres"
```

- Write one line of at most 8192 bytes. Use mode `0600` or `0400`.
- Include the user and password. URL-encode credentials. The only query options are `sslmode` and `sslrootcert`. Unset libpq connection variables.
- Set `sslmode=verify-full` in production and for every host except literal loopback IPs.

Replace the credentials and host in this example.

```text
postgresql://user:password@db.example.org/comitia?sslmode=verify-full
```

## Which setting wins?

Flags override the environment. The environment overrides TOML. Select one
database per source. A higher-priority choice replaces the whole database
setting. `COMITIA_DB` supplies the SQLite path only if no source selected
a database.

| Flag | Environment | TOML |
| --- | --- | --- |
| `--config` | `COMITIA_RS_CONFIG` | — |
| `--production true` or `--production false` | `COMITIA_RS_PRODUCTION` | `production` |
| `--sqlite-path` | `COMITIA_RS_SQLITE_PATH` | `database.path` |
| `--postgres-url-file` | `COMITIA_RS_POSTGRES_URL_FILE` | `database.url_file` |

## File checks

Use regular files for settings, session tokens and URLs. Comitia refuses
symlinks. Keep parent directories under operator control. The TOML file
must use UTF-8, fit within 64 KiB and deny group and public writes.
Unknown TOML keys and unknown `COMITIA_RS_` variables fail validation.
Diagnostics omit paths and raw TOML.
