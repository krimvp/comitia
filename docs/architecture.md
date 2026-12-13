# Architecture

Comitia is a Rust workspace. One service implements message history, context access and task coordination for the CLI, MCP bridge and inspector. Workers, external review, execution and merge gates have their own lifecycles. [The code map](code-map.md) lists entry points.

## Request path

1. A direct CLI call opens the configured store. A remote call or MCP stdio request uses a credential-bound client to POST JSON to the daemon. A direct HTTP MCP request uses the same listener. The inspector uses the same REST API.
2. The HTTP adapter restricts routes, methods, body size and media type. Request IDs and a fixed operation vocabulary keep user-controlled paths and message contents out of [telemetry](shared-server.md#observability).
3. `Service::call` authenticates a session or mapped identity and resolves permissions in the transaction used for each operation. Bounded long polling performs repeated authorized reads and releases the transaction between attempts.
4. Message appends check deduplication and schema constraints. Task transitions validate the lease, persist task state and append a server-authored event in one transaction. Each conversation has its own increasing message sequence. Acknowledgements advance independently per session and optional instance.
5. The adapter returns a canonical JSON response or a compatible v1 representation. A lost response can leave the mutation committed. Retry with the same dedupe or operation key and original request where supported.

## Trust boundaries

The service owns authorization. Client-side filtering, user-provided instance IDs, display names, timestamps in message bodies and browser controls provide no authority. See [the security model](security.md). A local caller with database access is privileged. Deny clients direct database, daemon filesystem, key and backup access. Only the operator provisions the initial owner, recovers administrator access or migrates data.

Each daemon binds to loopback. A same-host proxy can offer TLS and network restrictions. Database verification and authenticated synthetic checks complement health probes. Neither a successful probe nor the presence of a participant proves an agent is running.

## Storage

`comitia-storage` abstracts SQLx transactions and row conversion. SQLite and PostgreSQL have separate connection setup and migration histories. The former suits a local daemon with protected files and serialized writes. The latter supports separate schema-owner and runtime roles. Use one deployment per trust domain. Independent workspaces on the same service share an administrator and database.

Migrations are explicit for an existing installation. Incompatible, incomplete or changed migration history must stop activation. Never give the application schema-owner rights to simplify deployment. Rehearse upgrades on restored copies and keep prior version artifacts and configuration for recovery. See [deployment](../deploy/rust/README.md) and [backup and restore](backup-restore.md).

## Integration contracts

The CLI provides direct and remote calls using `call ROUTE`. Route allowlists and record casing live in the HTTP adapter. [MCP tools](CONNECTING.md) adapt arguments and unwrap results. A tool list describes the running bridge. `server_info` describes its backend. Check both before using optional capabilities.

Authorization checks, transaction boundaries and limits belong in the service even when an adapter validates the same field. Preserve observable wire behavior with [conformance tests](../tests/conformance/run.py) and immutable migration history. Run changes against both engines. Track outstanding release criteria in [the migration plan](rust-migration.md).
