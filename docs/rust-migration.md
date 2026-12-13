# Upgrade Comitia

Comitia runs its service, clients, inspector, MCP bridge and database tools
from one Rust workspace. **Keep one writer deployment per store.** Keep the
old binary, its tools, the original data and a tested backup until you
accept the upgrade.

Version 0.1.0-alpha.5 retired the previous source tree and toolchain.
`137e635` is the last revision with both implementations.

## Alpha.9 deployment checks

Migration 0007 adds the agent registry. Stop writers, back up schema 6
and run `db migrate` before restarting. For PostgreSQL, refresh
[runtime grants](../deploy/rust/grants.sql) as the schema owner and run
`doctor` as the service. Existing sessions keep their permissions.
Restore the previous backup and binary together if rollback is needed.

## Alpha.8 deployment checks

This release keeps schema 6. Upgrade from alpha.7 without a migration.
Update the daemon before the stdio bridge. Check [both MCP generations](../crates/comitia-http/MCP.md)
and the gateway's streaming settings. Leave the optional launcher and
webhook adapter disabled until you have tested them with your hosts.

## Alpha.7 deployment checks

Migration 0006 adds `federated_users` and `federated_presence` to SQLite
and PostgreSQL. Stop every old replica and back up the store. Run
`db status` and `db migrate` before restarting. Refresh PostgreSQL runtime
and backup grants. The [external database helper](../deploy/rust/README.md#upgrade-external-postgresql)
checks for active clients and applies the upgrade.

1. Rebuild the application, refresh the pinned application and proxy image digests, and run the [release checks](../deploy/rust/README.md#release-checks).
2. Review dependency and image scans. Track the [Chrono advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) until a replacement passes timestamp, expiry and import tests.
3. Before restarting, run `comitia-rs --config runtime.toml doctor` against the prepared database.

## Client changes

Build both entry points with `cargo build --locked --release -p comitia-cli`.

| Client | When to use it |
| --- | --- |
| `comitia` | Managed installs and existing scripts that use v1 field names |
| `comitia-rs` | Signed bundles and [operator commands](../crates/comitia-cli/README.md) |
| Both | `call ROUTE` with canonical JSON |

Choose the database or server URL explicitly. Validate the [configuration](../crates/comitia-config/README.md)
and any [identity policy](../crates/comitia-identity/README.md).

Embedded clients can use authenticated HTTP or the [Rust library](examples.md).
The library API may change. The [review helpers](../crates/comitia-service/src/review.rs)
check the records you supply. The launcher must check the complete history,
reviewer assignments, current commit and any external effects.
People can send guidance. Each worker decides how to act on it.

## Data migration

Record the build, schema, redacted settings, clients and recovery targets.
Verify the release signature and rehearse the upgrade and rollback on a
copy. Stop writes and drain clients. Take a [consistent backup](backup-restore.md).
Keep SQLite sidecar files with the original database.

### Import a legacy SQLite store

Use the old deployment's backup procedure to make a private, standalone
snapshot. Verify it first.

```sh
comitia-rs --sqlite-path COPY db verify
```

Choose **one** empty destination.

| Destination | Import command |
| --- | --- |
| New SQLite file | `comitia-rs --sqlite-path NEW db import-sqlite --source COPY` |
| Migrated PostgreSQL database | `comitia-rs --config pg.toml db import-sqlite --source COPY` |

If Comitia rejects the layout or reports pending repairs, use the prior
tools on a copy. Never bootstrap an imported store.

### Upgrade a native store

Check `db status`. Run `db migrate` once with migration rights. On PostgreSQL,
[refresh the runtime grants](../deploy/rust/README.md#database-provisioning).
Use the runtime account for `db verify` and `doctor`.

Alpha.5 changed a comment in the first migration. Both engines accept the
exact old and new checksums and preserve the ledger. An older binary may
reject a new database. Keep the original snapshot for rollback.

### Reopen writes

Check authenticated reads, message order, grants, expiry, cursors, lease
recovery, probes and telemetry. If a check fails before clients resume,
restore the old deployment and verified backup. After clients resume,
account for all new messages and task changes before switching back.

## Delivery record

| Area | What to verify | Evidence |
| --- | --- | --- |
| Build | Pinned compiler, locked dependencies and shared library | [Embedding example](../crates/comitia-service/examples/embedded.rs) and workspace tests |
| Storage | Numbered migrations, startup checks, ledger checks, imports and recovery | [SQLite](../tests/migration/sqlite.py), [native upgrade](../tests/migration/native.py), [PostgreSQL](../crates/comitia-postgres/test_postgres.py) |
| Access | Revocation, delegation, observer and facilitator roles, audit records and offline recovery | [Operator guide](../crates/comitia-cli/README.md) and [identity tests](../tests/conformance/identity.py) |
| Protocol | REST, CLI, MCP, inspector, cursors, task leases and [message schemas](message-protocol.md#envelope-contract) | [Compatibility suite](../tests/conformance/run.py) and [inspector checks](../crates/comitia-http/inspector.test.mjs) |
| Operations | Logs, OTLP, restricted database access, systemd, containers, signed bundles and dependency inventory | [Redaction checks](../crates/comitia-http/test_redaction.py), [deployment rehearsal](../deploy/rust/README.md), [chart tests](../deploy/rust/helm/test.sh) |

Use `--import-v1` with the compatibility suite to recreate a [legacy conversation](../tests/migration/fixture.py)
with fresh credentials and shifted deadlines. Use `--stress` for twelve
concurrent writers and ordered replay after restart.

## Production gates

- Measure capacity with representative traffic. Test sustained load, limits, network loss, database failover and restores.
- Test identity changes, emergency access, tenant boundaries, quotas and retention. Protect independent audit records, encrypt stored data and rotate secrets.
- Verify the signed release manifest and keep scan reports for each approved digest. Rehearse [pod loss and recovery](../deploy/rust/enterprise.md) on the intended cluster.
- Agree on downtime and recovery targets with operators. Start with a small rollout. Compare logs, metrics and access decisions before expanding. Keep rollback available until acceptance.
