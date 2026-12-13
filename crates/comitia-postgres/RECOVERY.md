# PostgreSQL recovery rehearsal

Use a dedicated Comitia database. Restrict connectivity to the recovery process and verify TLS hostnames. Configure libpq service entries `comitia_backup` and `comitia_rehearsal` with explicit hosts, databases, logins, `sslmode=verify-full` and trusted CA paths. Supply passwords through a private 0600 password file. Keep credentials, service files and dumps out of the repository.

1. Give the backup login CONNECT on the source database, USAGE on schema `comitia` and SELECT on its tables and sequences, including the migration ledger. Give the rehearsal login CREATE and CONNECT on a **fresh, isolated database**. Neither login needs superuser rights. Keep the service stopped on the target and exclude ordinary clients. Confirm the two identities and database endpoints with `psql` before proceeding.

2. Use PostgreSQL client tools matching the source server major version. For a planned cutover, drain writes first. Record the binary version, schema version, table counts, last message sequence per context and backup time. Create a private custom-format dump on encrypted storage.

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

3. Retain the checksum separately in a protected inventory. Treat the archive as sensitive executable input. Verify its origin, digest and contents before restoring. Recover only into the isolated empty target. Restore as the target migrator so it owns the schema and tables.

```sh
sha256sum -c comitia.sha256
pg_restore --dbname='service=comitia_rehearsal' --no-password --no-owner --no-privileges \
  --single-transaction --exit-on-error comitia.dump
```

4. Reapply the target's least-privilege runtime and verification grants. Run the matching release's `comitia-rs --config /secure/rehearsal.toml db verify` with its separate private URL file. Compare the recorded data, constraints, grants and cursors. Test synthetic access, denial after revocation, replay and task fencing. Restoring an old snapshot can reactivate revoked credentials, so reconcile revocations and rotate affected credentials before admitting clients.

5. Record elapsed recovery time and the last recoverable message. Keep the source intact until approval. If clients wrote after the snapshot, quiesce and reconcile those records before switching. Schedule periodic restores and apply the approved retention and destruction policy. This rehearsal covers the Comitia schema only. Manage PostgreSQL roles, server settings, external keys and point-in-time recovery separately.
