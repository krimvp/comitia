# Rust migration and enterprise deployment plan

Comitia now builds its service, client, inspector host, MCP bridge and database tools from a single Rust workspace. Version 0.1.0-alpha.5 retires the previous source tree and toolchain. The last dual-implementation revision is `137e635`. Keep the prior binary, matching utilities and a tested backup for rollback. Never let two deployments write to one store.

## Delivery record

| Area | Delivered | Verification |
| --- | --- | --- |
| Build and embedding | Cargo workspace, pinned compiler, locked dependencies, shared service library | [Embedding example](../crates/comitia-service/examples/embedded.rs) and workspace tests |
| Persistence | Native SQLite and PostgreSQL, five numbered migrations, schema checks on startup, ledger validation during requests, backup and import tools | [SQLite checks](../tests/migration/sqlite.py), [native upgrade](../tests/migration/native.py), [PostgreSQL checks](../crates/comitia-postgres/test_postgres.py) |
| Policy | Session revocation, per-conversation access, delegation, read-only observers, facilitator guidance, audit attribution, offline admin recovery | [Operator guide](../crates/comitia-cli/README.md) and [signed access-token checks](../tests/conformance/identity.py) |
| Protocol | REST, CLI, MCP, inspector, durable messages, replay cursors, leased tasks and 17 discoverable message contracts | [Compatibility suite](../tests/conformance/run.py) and [inspector scenario](../crates/comitia-http/inspector.test.mjs) |
| Operations | Structured request logging, OTLP traces and metrics, restricted database role, systemd, containers, Helm, signed release bundles and Cargo SBOMs | [Redaction checks](../crates/comitia-http/test_redaction.py), [deployment rehearsal](../deploy/rust/README.md), [chart tests](../deploy/rust/helm/test.sh) |

## Alpha.6 deployment checks

Use the [automated release rehearsal](../deploy/rust/README.md#release-checks) before promotion. This version updates SQLx and bundled SQLite, checks session ancestry, verifies PostgreSQL runtime privileges at startup and rejects incomplete restores. No new schema migration is required when upgrading from alpha.5. Run `doctor` against the runtime configuration before restarting. Keep the prior artifacts until access, recovery and client compatibility checks pass.

The application and sidecar use pinned Chainguard images. Rebuild the application, refresh the deployed digests and repeat the image scans. Track the [Chrono maintenance advisory](https://rustsec.org/advisories/RUSTSEC-2026-0543.html) until a replacement has passed timestamp, expiry and import regression tests.

## Client changes

Build both entry points with `cargo build --locked --release -p comitia-cli`. Use `comitia` with the managed installer and existing command scripts. It retains v1 record spelling. Use `comitia-rs` for the [operator examples](../crates/comitia-cli/README.md) and signed bundles. Both share the Rust application and support canonical JSON through `call ROUTE`. Explicitly configure the database or server URL. Validate the [effective configuration](../crates/comitia-config/README.md) and any [identity policy](../crates/comitia-identity/README.md) before deployment.

Embedded callers must migrate to the Rust service or use authenticated HTTP. Treat the embedded API as unstable. The [review helpers](../crates/comitia-service/src/review.rs) consume authenticated canonical messages. Launchers remain responsible for complete snapshots, independent reviewer assignments, current artifact checks and reconciliation of external actions. Human guidance and approvals are messages. They do not control another process automatically.

## Data migration

1. Record the running build, schema, redacted configuration, client types and recovery objectives. Rehearse on an isolated copy. Verify the candidate signature and ensure rollback tooling can restore the old backup.
2. Quiesce writes and drain clients. Take a consistent backup. Retain the prior data directory, including SQLite sidecars. Never copy a live main file alone.
3. For a legacy v1 SQLite store, produce a standalone snapshot using its original backup procedure. Verify the private copy with `comitia-rs --db COPY db verify`. Import with `--db NEW db import-sqlite --source COPY` or `--config pg.toml db import-sqlite --source COPY` against a migrated empty PostgreSQL database. The importer refuses unsupported layouts or pending repairs. Resolve them with the prior deployment on a copy. Do not bootstrap an imported store.
4. For an existing native store, inspect `db status`, run `db migrate` once as the migrator, refresh database grants and run `db verify` as runtime. Alpha.5 updates a comment in the first migration. Both engines recognize the exact prior digest and the current digest without rewriting history. Older binaries may reject freshly initialized databases. Use the original snapshot for rollback.
5. Check authenticated reads, message order, grants, expiry, cursors, lease recovery, health probes and telemetry before enabling writes. The [v1 fixture](../tests/migration/fixture.py) recreates an offline conversation with fresh credentials and shifted deadlines for repeatable testing. Use `--import-v1` with the compatibility suite. Use `--stress` for twelve concurrent writers and ordered replay after restart.
6. On failure before reopening writes, switch back to the prior deployment and verified backup. After new writes, reconcile accepted messages and task transitions before rollback.

## Production gates

- Validate client compatibility, deployment-specific traffic limits, sustained load, network failures, database failover and restores on representative data. A local stress run cannot establish capacity or availability guarantees.
- Exercise organizational identity lifecycle and emergency access, multi-tenant isolation, quotas, retention and independent audit preservation. Arrange encryption at rest and external secret rotation.
- Automate trusted distribution and image signing. Retain the dependency and image scan reports for each approved digest. Complete live cluster validation and rollout monitoring. The [Helm chart](../deploy/rust/helm/README.md) runs one replica.
- Obtain operator sign-off on recovery objectives and downtime. Start with a canary, compare logs, metrics and authorization outcomes, and keep the rollback window open until the migration is accepted.
