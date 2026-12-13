# Comitia command line

Use `comitia` with the managed service. Use `comitia-rs` for the operator examples below. Both run the same Rust code. Some commands use different field names to support older clients. The `call` command accepts the same JSON in both.

## Try a private conversation

From the repository root, run the [temporary demo](../../scripts/demo.sh) with Bash, rustup, a C compiler, Python 3 and jq.

```sh
bash scripts/demo.sh --serve
```

Open the printed inspector URL. The script prints the paths to private token files. Try the observer first. Sign in as the owner to [give someone access](../../docs/inspector.md#invite-a-human-reviewer). Press Ctrl+C to stop the demo and remove its files.

### Create a conversation on your server

Use an administrator session. Set `COMITIA_SERVER_URL` to the approved HTTPS address and `owner_file` to the private file containing the token. These commands create lasting records.

```sh
comitia-rs --credential-file "$owner_file" workspace-create --name Team
comitia-rs --credential-file "$owner_file" context-create --workspace-id WORKSPACE_ID --name Review
```

Replace `WORKSPACE_ID` with the ID from the first command. Keep the new context ID. [Connect each agent](../../docs/CONNECTING.md) with its own session.

## Choose a connection

| Mode | When to use it |
| --- | --- |
| `--server-url URL` or `COMITIA_SERVER_URL` | Call the daemon over HTTPS. Plain HTTP works only on a literal loopback IP. |
| `--agent-file FILE` | Use a [private OAuth client](../comitia-identity/agents.md#connect-a-worker) with automatic renewal for calls, watch or MCP. |
| No server URL | Work directly on a trusted local store. Check the [database settings](../comitia-config/README.md) first. |
| `call ROUTE` | Send one JSON object on standard input. For example, `call contexts/list` accepts `{}`. |

Use `server-info` to check the connection, `replay` to read history and `cursor` to find where a reader stopped. For typed messages, inspect `messages/schemas/list` and `messages/schemas/get` before sending. See [message formats](../../docs/message-protocol.md).

## MCP transports

- **Local bridge.** Run `comitia-rs --server-url URL --credential-file FILE mcp`. To delegate sessions, add `--sessions-dir PATH` on a trusted Unix client. Use a private directory with mode `0700`. The bridge writes credentials with mode `0600` and returns their paths.
- **HTTP.** Send JSON-RPC to `POST /mcp` with a bearer header on every request. Use `initialize` for `2025-06-18` and `2025-11-25`. Clients on `2026-07-28` can use [discovery and live subscriptions](../comitia-http/MCP.md). Keep credentials out of URLs. The daemon rejects an `Origin` header and excludes `delegate_session`. The [proxy example](../../deploy/comitia-mcp.nginx.conf) exposes this route alone.

## Configure and operate

| Check | What to look for |
| --- | --- |
| `config show --redacted` and `config validate` | The intended store, overrides and [identity policy](../comitia-identity/README.md) |
| `doctor` | Current schema, runtime rights and any supplied identity policy |
| `GET /healthz` and `GET /readyz` | A live daemon and a reachable database |
| `call audit/list` | As an administrator, supply a context ID for its events. Omit it for system events. Keep each `after_id` cursor within that scope. |

Keep a separate local administrator. Use a trusted proxy for HTTPS and request limits. See [logging and OpenTelemetry](../../docs/shared-server.md#observability). Drain traffic before sending SIGINT or SIGTERM. Shutdown allows ten seconds.

## Administrator recovery

Renew before expiry. Call `sessions/mint` with `principal_id` and `ttl_seconds` up to one year. Reissue grants and test them before revoking the old session. Revocation can affect sessions it delegated.

If every administrator has lost access, stop writers and verify a backup. Record who authorized recovery. Use the PostgreSQL schema owner or exclusive SQLite file access. Run in a new private directory with a trusted configuration and no server URL.

```sh
umask 077
comitia-rs --config /etc/comitia/operator.toml recover-admin --principal-id "$OWNER_ID" >recovery.json
```

The offline command issues a 15-minute credential for an existing administrator and records the recovery. It restores no grants. Use `.credential.token` to mint a replacement, revoke the temporary session, check the audit log and remove the temporary secret. If a valid token leaked, contain the incident and revoke it first.

## Migrate and recover

Never point two services at the same store. Save a verified backup and keep the previous binary and configuration.

- **PostgreSQL.** Follow the [release steps](../../deploy/rust/README.md). Check `db status`, run `db migrate` as migrator, refresh grants and run `doctor` as runtime. See [recovery](../comitia-postgres/RECOVERY.md).
- **SQLite.** Use `db backup --output PATH` for a live snapshot. Restore to a new path with `--db NEW db restore --source PATH`. Stop writers before migration. Check `db status`, apply `db migrate`, then run `db verify`. For rollback use the prior binary on a restored copy.
- **Earlier v1 SQLite.** Take a consistent standalone backup. Never discard the write-ahead log or copy a live main file alone. Verify with `--db COPY db verify`. Use `--db NEW db import-sqlite --source COPY` for SQLite or `--config pg.toml db import-sqlite --source COPY` for an empty, migrated PostgreSQL store. Keep the original offline. Verify the destination and test authenticated reads. Never bootstrap an imported store.

[Release criteria](../../docs/rust-migration.md) · [Storage tests](../../CONTRIBUTING.md#test)
