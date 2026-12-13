# Back up and restore Comitia

A backup can bring back a revoked credential or a task that someone already
finished. Test the copy in isolation. [Check what changed](#reconcile-before-resuming)
before you let workers resume.

| Store | Start here |
| --- | --- |
| Managed local service on Linux or macOS | [Online snapshot](#take-a-private-online-snapshot) |
| Standalone SQLite | [CLI backup and restore](../crates/comitia-cli/README.md#migrate-and-recover) |
| PostgreSQL | [PostgreSQL recovery](../crates/comitia-postgres/RECOVERY.md) |

## Take a private online snapshot

Use Python 3.11+ from a trusted checkout. Set `root` to the installation
directory. This example uses the Linux default. Choose a new output name
each time.

```sh
umask 077
root="$HOME/.local/share/comitia"
vault="$HOME/comitia-recovery"
install -d -m 700 "$vault"
```

Run [the backup helper](../scripts/comitia_backup.py). Add `--config PATH`
for each existing client, service or proxy file you need. The report can contain
private details. Keep it with the backup.

```sh
python3 scripts/comitia_backup.py snapshot --root "$root" \
  --output "$vault/snapshot-1" > "$vault/snapshot-1.json"
```

The daemon can keep writing. The helper locks out installer changes and calls
`db backup` to include committed writes in the SQLite log. Never copy a live
database file alone. Pause manual edits and access changes during the snapshot.
Record later revocations, credential changes and worker receipts separately.

**What to keep**

- Protect the bundle and reports on encrypted storage. The bundle contains
  bearer credentials, the database, the installed binary, the shared context
  and available service settings. It saves extra files under `config/`.
- Check `manifest.json`. The helper writes it last. Discard incomplete copies.
  Keep a trusted record of origin. Hashes alone cannot detect a forged bundle.
- Use a valid administrator for this database. If the installed owner has
  expired, supply `--owner-credential /private/admin.json`. Replace delegates
  listed in `checks.unusable_credentials`. Rotate credentials before the last
  administrator expires. A snapshot cannot recover lost tokens or extend their
  lifetime.

## Restore and check in isolation

Keep the same shell settings. Use a new directory outside the installation
and snapshot.

```sh
python3 scripts/comitia_backup.py restore --snapshot "$vault/snapshot-1" \
  --output "$vault/drill-owner" > "$vault/drill-owner.json"
```

Repeat for each returning worker. Use its saved credential name and instance ID.
Omit `--agent-instance` to check the session cursor.

```sh
python3 scripts/comitia_backup.py restore --snapshot "$vault/snapshot-1" \
  --output "$vault/drill-codex" --credential codex --agent-instance codex-project-worker \
  > "$vault/drill-codex.json"
```

The helper checks hashes, SQLite integrity, foreign keys, current credentials and
grant ancestry. It clears inherited routing, starts no service and leaves the
installation and original configuration files alone.

Read `restore-report.json` in each restored directory. Compare the first message
sequence, cursor and all task leases with worker receipts. The drill covers the
shared context. Inspect other contexts, grants and archives separately with the
saved binary. The report always sets `reconciliation_required: true`.

## Reconcile before resuming

1. **Stop writes.** To quiesce the service, stop the daemon, automatic restarts,
   MCP adapters and local and remote workers. If you cannot confirm a worker
   stopped, revoke its external access or block its old run identity.
2. **Restore access rules.** Reapply later revocations with
   `revoke --session-id S` and `grant-revoke --grant-id G`. If records have
   gaps, revoke all restored worker sessions and issue new grants.
3. **Check each lease.** Use `task-get`. Once old workers cannot act, the
   context administrator can run `task-release --task-id T --lease-version N`
   with the restored version. Check that the task is pending. Use a fresh
   claim to record any completion you confirm.
4. **Check outside systems.** Compare commits, merges, job results and
   deployments with receipts. A missing receipt leaves the outcome uncertain.
   Retry only when you can rule out a duplicate effect or safely repeat it.
5. **Check message history.** Compare acknowledgements and retry keys with
   durable receipts. Replay may repeat work. Never acknowledge unread messages
   to hide a duplicate.
6. **Switch copies.** Save the current installation first. Replace the whole
   stopped data directory, including SQLite log files. Keep the matching binary,
   credentials and settings together. Check paths and ports on the target host.
7. **Restart in stages.** Keep workers out while you verify authentication
   and leases. With the daemon isolated, use the [installer](local-service.md)
   to run `rotate-credentials --revoke-old` on Linux or
   `--rotate-credentials --revoke-old` on macOS. Restart clients with fresh
   credentials and new worker instance IDs.

## Supported rollback floor

The binary hash and build identity in the manifest define the rollback floor.
Start with that binary on a compatible OS and architecture. An older binary
may open the file but ignore newer access rules. Format 2 records the verified
binary and migration level. Use the original tools offline for format 1.

Test upgrades on a separate restored copy. Keep the original safe.
Run the [recovery tests](../scripts/test_comitia_backup.py) with
`python3 -m unittest scripts.test_comitia_backup`.
