# PostgreSQL recovery rehearsal

Use a dedicated database and a matching release. Protect archives like production data. They contain private conversations and authorization state. A restored session or lease can become valid again.

## Exercise a disposable deployment

Run either command at the repository root with Python 3, Cargo and OpenSSL. The first uses Docker. The second runs as an unprivileged user with a local PostgreSQL installation.

```sh
python3 crates/comitia-postgres/test_postgres.py
python3 crates/comitia-postgres/test_postgres.py --pg-bin /usr/lib/postgresql/16/bin
```

The test creates a temporary cluster on loopback. A read-only login takes a custom dump over verified TLS. A separate schema owner restores to an empty database. The test reapplies runtime grants, starts and restarts the daemon, and checks replay, observer permissions, revocation, per-instance cursors, duplicate delivery, claim rotation and audit history. It also checks that missing unique, foreign key and check constraints block verification. This drill uses synthetic data. Rehearse your actual backup inventory and recovery procedure separately.

## Capture a protected archive

Configure private libpq services `comitia_backup` and `comitia_rehearsal` with explicit hosts, databases, logins, `sslmode=verify-full` and trusted CA paths. Use a private 0600 password file. Keep credentials and dumps outside the checkout. Use client tools matching the server major version.

1. Give the backup login CONNECT on the source database, USAGE on schema `comitia` and SELECT on its tables and sequences, including the migration ledger. Verify the endpoint and identity with `psql`.
2. For a planned cutover, drain writes first. Record the binary version, schema version, table counts, last message sequence per context and backup time. Record later writes and revocations separately if the service stays online.
3. Set `BACKUP_ROOT` to a private directory on encrypted storage. Save the checksum separately in a protected inventory.

```sh
set -eu
umask 077
work=$(mktemp -d "$BACKUP_ROOT/comitia.XXXXXXXX")
cd "$work"
pg_dump --dbname='service=comitia_backup' --no-password --format=custom \
  --schema=comitia --no-privileges --file=comitia.dump
pg_restore --list comitia.dump >contents.txt
sha256sum comitia.dump >comitia.sha256
```

## Restore into an isolated target

Provision a fresh database and separate non-superuser logins. Revoke PUBLIC database access and CREATE on schema `public`. Give the target migrator CONNECT and CREATE on the database. Give `comitia_runtime` CONNECT only. Keep the target offline to ordinary clients.

**Leave the comitia schema absent.** The archive creates it. Running `roles.sql`, `db migrate` or `bootstrap` first would cause collisions. Verify the target endpoint, login and absence of the schema before proceeding.

```sh
psql -X --no-password 'service=comitia_rehearsal' -c \
  "SELECT current_database(), current_user, inet_server_addr(), to_regnamespace('comitia') IS NULL AS ready"
```

Verify the archive's origin and contents before restoring. Treat it as executable input. In the archive directory, set `INVENTORY_CHECKSUM` to the independently retained checksum file and `RELEASE` to the trusted checkout for this version. Restore as the target migrator.

```sh
set -eu
sha256sum -c "$INVENTORY_CHECKSUM"
pg_restore --dbname='service=comitia_rehearsal' --no-password --no-owner --no-privileges \
  --single-transaction --exit-on-error comitia.dump
psql -X --no-password 'service=comitia_rehearsal' -v ON_ERROR_STOP=1 \
  -f "$RELEASE/deploy/rust/grants.sql"
```

Use a clean shell without libpq overrides and a separate production configuration pointing to the **target runtime** URL file.

```sh
comitia-rs --config /secure/rehearsal.toml db verify
```

Verification checks migration history, required columns, primary and unique keys and minimum counts of validated foreign key and check constraints. Compare exact constraint definitions, permissions, table counts and cursor positions independently. Confirm the runtime cannot change the migration ledger or rewrite audit records.

Reconcile [revocations, task leases and external effects](../../docs/backup-restore.md#reconcile-before-resuming) before admitting clients. Fence workers, rotate affected credentials, reapply revocations and verify denial after a restart. Test synthetic read and write access with distinct roles. Record elapsed recovery time, the last recoverable message and any data loss. Keep the source intact until approval. Schedule periodic drills and enforce retention and destruction policy. Manage PostgreSQL roles, server settings, external keys and point-in-time recovery separately.
