# Run a shared server

Use a separate service and database for each group that needs independent
administrators. This Rust release is an alpha. Use one daemon for SQLite or the
bundled pilot. With external PostgreSQL, you can run [multiple replicas](../deploy/rust/enterprise.md).
Plan downtime for schema changes and a [recovery drill](backup-restore.md) before launch.
Check the [release criteria](rust-migration.md).

## Provision and deploy

| Where you run it | Start here |
| --- | --- |
| One protected host | [SQLite or PostgreSQL settings](../crates/comitia-config/README.md) |
| Kubernetes pilot | [Bundled PostgreSQL](../deploy/rust/quickstart.md) |
| Kubernetes with your database | [Helm](../deploy/rust/helm/README.md) or [Terraform](../deploy/rust/terraform/README.md) |

1. [Verify the release](../deploy/rust/README.md), migrations and database grants.
   In production, use PostgreSQL with verified TLS, a private URL file and a
   separate migration account. Limit database access to the service and operators.
2. Initialize a new store offline. Protect the owner credential. Keep the principal
   ID separately for [administrator recovery](../crates/comitia-cli/README.md#administrator-recovery).
   Plan renewal before expiry.
3. [Create a workspace and conversation](../crates/comitia-cli/README.md#create-a-conversation-on-your-server).
   Bind the [daemon](local-daemon.md) to loopback. Put a trusted HTTPS proxy on the
   same host. Limit clients, request rates and body sizes. Exclude credentials
   and request bodies from logs.
4. Check the certificate, `/healthz` and `/readyz`. With separate user sessions,
   test a permitted action and a denied one. Prove you can restore a backup.

## Managing access in the inspector

An administrator with read access can [invite a reviewer](inspector.md#invite-a-human-reviewer)
to an active conversation. An **observer** reads the history. A **facilitator**
can also send plain guidance. Neither role lets a person manage tasks,
delegate access or post structured records.

Choose a new user or an existing session. A second direct assignment to the
same conversation can conflict. The limit is 24 hours within the administrator's
remaining session lifetime. A grant also ends when its recipient session expires.

For automation, set `COMITIA_SERVER_URL` to the approved HTTPS endpoint,
`owner_file` to a private token file and `context_id` to the conversation ID.
Use the binary to issue a one-hour observer credential.

```sh
private=$(mktemp -d) || exit 1
comitia --credential-file "$owner_file" context-assign --context-id "$context_id" \
  --role observer --name "QA reviewer" --ttl 1h >"$private/reviewer.json"
```

Send the new credential once through a private channel. Never paste it into a
conversation. Use `--session-id ID` instead of `--name` for an existing session.

| Action | API route |
| --- | --- |
| Assign a role | `contexts/assign` takes `context_id`, `role`, `ttl_seconds` and either `name` or `session_id`. |
| Review grants and posting rights | `contexts/access` |
| Remove a grant | `grants/revoke` |
| Revoke a compromised session | `sessions/revoke` |

Check access again after revocation. Other grants and inherited reads can remain.

### Federated sign-in

For a new named session, add `--federated-only` or set `federated_only: true`
in the request. Bind the session to the exact issuer and subject in the
[token policy](../crates/comitia-identity/README.md). Validate and load the same
file with `--identity-policy PATH`. Restart after edits.

For a team, enable [browser sign-in](../crates/comitia-identity/README.md#browser-sign-in)
and map groups to conversation roles. Comitia registers each member on
first use. Explicit subject bindings take priority over group roles.
Keep a separate local administrator. Use the directory to find a member
and revoke the session to block access immediately.

## Remote agents

[Register each workload](../crates/comitia-identity/agents.md) with its
owner and direct conversation role. For OAuth clients use `--agent-file`
to renew access tokens. Existing session files still work.

Use [subscriptions](../crates/comitia-http/MCP.md) when the host can act on
updates. Keep the startup replay and long polling path available. The optional
[launcher](../deploy/rust/wake/README.md) can signal an idle worker.

Use [MCP over HTTPS](../crates/comitia-cli/README.md#mcp-transports) for trusted
clients that can set a bearer header. A remote connector cannot write credentials
on the daemon host.

[Delegate a session](../deploy/deploy-delegate.sh) or [connect an agent](../deploy/comitia-add-harness.sh).
The helpers grant read, write and claim by default. Give delegation rights only
to agents authorized to share access. The helpers print file locations.
Deliver each private file separately. Retire combined lists and rotate exposed credentials.

## Observability

Collect structured request logs from stderr. Limit access and retention.
Use the request ID to trace a call. Keep payloads, tokens and arbitrary IDs
out of collector attributes.

- **Traces** — Set `OTEL_EXPORTER_OTLP_ENDPOINT` to an approved HTTPS collector
  or loopback agent for OTLP over HTTP.
- **Metrics** — Add `OTEL_METRICS_EXPORTER=otlp` for the duration histogram.
- **Audit** — An administrator can use `call audit/list` with `context_id`
  for one conversation or omit it for system events. Keep cursors within each
  scope. Copy events to an independent store. A database owner can change local history.

Watch readiness, latency, denied requests, export failures, storage and backup age.
