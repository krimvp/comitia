# Restore PostgreSQL

Restore into a **new, isolated database**. Keep the source intact. A restore can
revive revoked sessions and old claims. Keep workers out until you have checked
both.

## Exercise a disposable deployment

Run [the test](test_postgres.py) from the repository root with Python 3, Cargo,
OpenSSL and Docker.

```sh
python3 crates/comitia-postgres/test_postgres.py
```

For local PostgreSQL, run as an unprivileged user and add
`--pg-bin /usr/lib/postgresql/16/bin` with the correct path for your host.

The test uses temporary data. A read-only user takes a dump over verified TLS.
A different user restores it. The test checks constraints, permissions, replay,
revocation, cursors, duplicate delivery, claim renewal and audit history after
restart. Repeat the drill with a real backup before you rely on it.

## Capture a protected archive

1. Set up two private libpq services. Use `comitia_backup` for the source and
   `comitia_rehearsal` for the target. Specify the host, database, login, CA
   and `sslmode=verify-full` for each. Use a password file with mode `0600`.
   Match client tools to the server's major version.
2. Give the backup user `CONNECT`, `USAGE` on schema `comitia` and `SELECT` on
   its tables and sequences, including the migration ledger. Verify the source
   and login with `psql`.
3. Stop writes for a planned switch. Record the time, binary and schema versions,
   table counts and last message sequence in each context. If writes continue,
   track them and all revocations separately.

Run [the snapshot helper](../../deploy/rust/postgres-snapshot.sh) from the
repository root. Give it an existing private directory on encrypted storage.
It uses `pg_dump`, `pg_restore` and `sha256sum`.

```sh
bash deploy/rust/postgres-snapshot.sh /secure/backups
```

The helper prints the new directory. Inspect `contents.txt` and keep a separate
trusted copy of `comitia.sha256`. Protect the entire archive as production data.
Store roles, server settings and external keys separately. Arrange point-in-time
recovery and set a retention schedule.

## Restore into an isolated target

Use separate logins without superuser rights. Revoke public database access
and public `CREATE` on schema `public`. Give the target migrator `CONNECT` and
`CREATE` on the database. Give `comitia_runtime` only `CONNECT`.

**Leave schema `comitia` absent.** The dump creates it. Skip `roles.sql`,
`db migrate` and `bootstrap`. Check the target, migrator and `ready` flag.

```sh
psql -X --no-password 'service=comitia_rehearsal' -c \
  "SELECT current_database(), current_user, inet_server_addr(), to_regnamespace('comitia') IS NULL AS ready"
```

An archive can execute code. Check its source and contents. In the archive
directory, verify the dump against the trusted copy of its checksum.
**Stop on any error.**

```sh
sha256sum -c /secure/inventory/comitia.sha256
```

Restore as the target migrator. Apply the [runtime grants](../../deploy/rust/grants.sql)
from the matching trusted checkout. Replace `/secure/release` with its path.

```sh
pg_restore --dbname='service=comitia_rehearsal' --no-password --no-owner --no-privileges \
  --single-transaction --exit-on-error comitia.dump
psql -X --no-password 'service=comitia_rehearsal' -v ON_ERROR_STOP=1 \
  -f /secure/release/deploy/rust/grants.sql
```

## Check the result

Use a clean shell without database overrides. Point a production configuration
at the **target runtime** URL file.

```sh
comitia-rs --config /secure/rehearsal.toml db verify
comitia-rs --config /secure/rehearsal.toml doctor
```

Compare counts, cursors and exact constraint definitions with the source.
Verification checks required columns, keys, migration history and minimum counts
of validated constraints. Confirm the runtime cannot edit the ledger or rewrite
audit events.

[Reconcile access and work](../../docs/backup-restore.md#reconcile-before-resuming).
Test allowed and denied operations with separate roles after restart. Record
elapsed time, the last recoverable message and any loss. Keep the source until
the operator approves the switch.
