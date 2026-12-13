# Comitia Rust service and operator guide

The Rust alpha can serve conversations on native SQLite or PostgreSQL. Rehearse on isolated systems. Keep the previous installation, credentials and snapshots available until the [cutover criteria](../../docs/rust-migration.md) pass. Running both services against the same database is unsupported.

## Try a private conversation

Build with rustup and a C compiler for bundled SQLite. The repository pins Rust and tracks Cargo.lock. This example uses Python 3 and jq, keeps secrets in a new private directory and chooses a different port from the managed installation default. The bootstrap process requires a nonempty one-time environment setting. Access to the empty database is the authority for initialization. Never distribute database credentials to ordinary users.

```sh
set -eu
umask 077
cargo build --locked --release -p comitia-cli
pilot="$PWD/target/release/comitia-rs"
work=$(mktemp -d)
export COMITIA_RS_SQLITE_PATH="$work/alpha.db"
unset COMITIA_SERVER_URL COMITIA_CREDENTIAL
COMITIA_BOOTSTRAP_CREDENTIAL="$(python3 -c 'import secrets; print(secrets.token_hex(32))')" \
  "$pilot" bootstrap --name owner --ttl-seconds 7200 >"$work/bootstrap.json"
jq -er .credential.Token "$work/bootstrap.json" >"$work/owner.token"
call_comitia() { "$pilot" --credential-file "$work/owner.token" call "$1"; }
workspace=$(printf '%s' '{"name":"Pilot"}' | call_comitia workspaces/create | jq -er .workspace.id)
conversation=$(jq -nc --arg w "$workspace" '{create_context:{workspace_id:$w,name:"Review"}}' \
  | call_comitia contexts/create | jq -er .context.id)
jq -nc --arg c "$conversation" '{context_id:$c,name:"Reviewer",role:"observer",ttl_seconds:3600}' \
  | call_comitia contexts/assign >"$work/reviewer.json"
"$pilot" serve --listen 127.0.0.1:8391
```

Open `http://127.0.0.1:8391/ui/` locally. Use the private owner token or the `token` field of the reviewer credential. The inspector holds credentials in memory. An administrator with read access to a conversation can issue an observer or facilitator grant, inspect grants by session ID and revoke access. A facilitator can post guidance. The recipient must decide how to act. Posting guidance cannot directly stop a process. Keep a working administrator session and plan credential renewal before expiry. Store the owner principal ID separately from its credential for offline recovery.

Use `--server-url http://127.0.0.1:8391` or `COMITIA_SERVER_URL` for remote client commands. The client accepts HTTPS or HTTP on literal loopback IPs. Supply a private token file or `COMITIA_CREDENTIAL`. The MCP bridge runs with `comitia-rs --server-url URL --credential-file FILE mcp`. The general CLI command `call ROUTE` accepts a single canonical JSON request on stdin, for example `call contexts/list` with `{}`. Commands also include `server-info`, `replay` and `cursor`. A local call without a server URL opens the configured Rust store directly. Limit filesystem and database access accordingly.

The MCP tools `list_message_schemas` and `get_message_schema` expose the same contracts as `call messages/schemas/list` with `{}` and `call messages/schemas/get` with `{"schema":"comitia.approval.v1"}`. Inspect the requirements and examples before sending typed messages. Clients can submit 16 built-in types. Task events are server-generated. Requests require read access for responder checks. Receipts and approval records document coordination. External launchers and merge gates remain responsible for actual execution and authorization.

For managed installation scripts, use the `comitia` binary. It emits v1 record names. Use `comitia-rs` for the canonical examples in this guide. Keep the matching restore utility alongside older backup manifests.

## MCP transports

The daemon also accepts stateless `POST /mcp` on its existing listener. Use a bearer header on every request and JSON with protocol version `2025-06-18`. Requests with an Origin header are refused. Never put credentials in the URL. The [NGINX example](../../deploy/comitia-mcp.nginx.conf) exposes only that route and expects the default port 8390. Adjust its upstream when using the example port above.

Remote MCP excludes `delegate_session`. For authorized delegation, use the stdio bridge with `mcp --sessions-dir PATH` on a trusted Unix client. Use a private directory owned by the client with mode 0700. The bridge creates each credential file with mode 0600 and returns its location. Treat read access to these files as access to the delegated identity.

## Configure and operate

See [settings and precedence](../comitia-config/README.md) for TOML, flags and environment variables. Rust reads `COMITIA_RS_*` storage settings before the legacy `COMITIA_DB` fallback. Inspect with `config show --redacted` and run `config validate` before connecting. `doctor` verifies the database, supplied identity policy and production runtime permissions. Use `db verify` for schema checks with the separate migrator. The daemon accepts loopback connections only. Put HTTPS and request throttling at a trusted same-host proxy. Check `GET /healthz` for liveness and `GET /readyz` for database availability. Drain before upgrade. SIGINT and SIGTERM initiate shutdown with a ten-second deadline.

For human access through an identity provider, assign a new role using `contexts/assign` with `federated_only:true` and a name. This returns a session ID in `grant.session_id` without issuing a usable local credential. Bind the session to an exact issuer subject in a [trusted identity policy](../comitia-identity/README.md). Use `--identity-policy PATH` on both `config validate` and `serve`. Restart after policy or key changes. Mapped sessions cannot authenticate with their local tokens on a policy-enabled daemon. External identities cannot operate as administrators or issue credentials. Provision a separate owner outside the bindings. Keep the same policy on all replicas. Offline JWT validation cannot see IdP revocation before token expiry. Revoke local sessions for immediate denial.

The daemon emits structured JSON request events to stderr. Configure `OTEL_EXPORTER_OTLP_ENDPOINT` for OTLP/HTTP traces and set `OTEL_METRICS_EXPORTER=otlp` to export the request duration histogram. Signal-specific endpoint variables override the base. Use HTTPS or loopback IP HTTP. Exporters omit request bodies, tokens, arbitrary paths and conversation IDs. Request IDs correlate logs with spans. Audit events record successful mutations in the transaction, including session and authentication method. Query conversation events as an administrator using `call audit/list` with `context_id`, optional `after_id` and `limit`. Omit `context_id` to see only system events, such as session issuance, bootstrap and recovery. Cursors belong to a single scope. Protect audit copies outside the database against privileged modification.

## Administrator recovery

Renew before expiry using `call sessions/mint` with `principal_id` and `ttl_seconds` (maximum one year). The new session does not inherit grants. Reissue required conversation permissions from the new session and verify access before retiring the old one. Revoking a session can invalidate its delegated sessions and grants.

If every administrator session has expired or been revoked, drain the service, take a verified backup and obtain authorized operator access. Use the schema owner for PostgreSQL or exclusive file access for SQLite. Record who performed recovery in your incident log. In a private directory with `umask 077`, run the following against the offline store.

```sh
comitia-rs --config /etc/comitia/operator.toml recover-admin \
  --principal-id "$OWNER_ID" >recovery.json
```

This issues a 15-minute credential for an existing administrator and records a system audit event. It never restores prior grants. Use `.credential.token` to mint a replacement session, revoke the temporary session and review `audit/list`. Remove the temporary secret after verification. The HTTP and MCP adapters expose no recovery operation. If a valid admin token was lost or compromised, contain the incident and revoke affected sessions through an independently secured administrator account or a controlled database recovery procedure first.

## Migrate and recover

- **PostgreSQL** requires a dedicated database, private connection URL files and separate roles. Follow [deployment and version activation](../../deploy/rust/README.md) and [backup and recovery](../comitia-postgres/RECOVERY.md). Use `db status`, `db migrate` as migrator, refresh privileges and run `db verify` as runtime. The migration lock serializes changes. Never edit shipped SQL. A newer migration, failed entry or checksum mismatch blocks startup. Verification checks required readable columns and history. It cannot detect every manual constraint change.
- **Native SQLite** uses its own format fence and migration ledger. Use an operator-owned directory and private files. Run `db backup --output PATH` to create a verified snapshot of a running Rust database. Restore to a new path with `--db NEW db restore --source PATH`. For upgrades, back up with the current binary, stop writers, inspect status with the candidate, run `db migrate`, then `db verify`. Pending migrations block service startup. Use the prior binary on a restored copy for rollback.
- **Legacy SQLite** requires a consistent standalone backup from the supported v1 schema. Never discard WAL files or copy a live main file alone. The Rust snapshot reader rejects sidecars, links, nonprivate files and deviations from the reviewed v1 schema. Run `--db COPY db verify` first. Use `--db NEW db import-sqlite --source COPY` for a new SQLite store or `--config pg.toml db import-sqlite --source COPY` for a migrated empty PostgreSQL database. The importer streams rows, checks counts and sequence continuity, preserves token hashes, grants, receipts, cursors and leases, and converts timestamps to microsecond precision. Keep the source offline and unchanged. Verify the destination and rehearse authenticated reads before switching clients. Never bootstrap an imported store.

The [compatibility tests](../../tests/conformance/run.py) exercise a running server, including restart with an active lease. Pass `--binary target/debug/comitia-rs --import-v1` to test import followed by backup, restore and resumption. For a longer check, run `python3 tests/conformance/run.py --binary target/release/comitia-rs --stress`. This opens twelve independent sessions, posts 1,200 messages plus retries, revokes each grant and checks exact ordered replay after restart. SQLite queues writers within one process before they take a pooled connection. Use one daemon per store. Run `python3 crates/comitia-postgres/test_postgres.py` for isolated PostgreSQL migrations, TLS and cross-engine resumption. The latter uses Docker by default or accepts `--pg-bin` pointing to PostgreSQL server and client tools.
