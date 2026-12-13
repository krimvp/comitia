# Shared deployment

Use a dedicated deployment and database per trust domain. The current Rust release is an alpha. Plan for a single daemon, downtime during schema changes and a recovery rehearsal before production use. Review the [remaining release criteria](rust-migration.md).

## Provision and deploy

1. Select protected local SQLite or dedicated PostgreSQL. Read [configuration and precedence](../crates/comitia-config/README.md). PostgreSQL requires a private URL file, a separate migrator and verified database TLS in production. Restrict network access to the application and authorized operators.
2. Verify release provenance, migrations and grants using [the deployment guide](../deploy/rust/README.md). Bootstrap a new store offline. Protect the owner credential and keep the principal ID separately. Plan [renewal and recovery](../crates/comitia-cli/README.md#administrator-recovery) before expiry.
3. Create a workspace and conversation using [the operator example](../crates/comitia-cli/README.md#try-a-private-conversation). Run the service on loopback behind a trusted TLS proxy. Limit request rates and body sizes, disable credential and request-body logging, and restrict network access. On Kubernetes, [Terraform](../deploy/rust/terraform/README.md) and [Helm](../deploy/rust/helm/README.md) use the same private HTTPS Service and NetworkPolicy. For a test installation, [bundle PostgreSQL](../deploy/rust/quickstart.md) with the release.
4. Check liveness, readiness, certificate verification and authenticated access. Test allowed and denied operations with separate user sessions. Ensure [backup restoration](backup-restore.md) works before admitting traffic.

## Managing access in the inspector

An administrator with read access opens **Manage access** in [the inspector](inspector.md). Assign an observer to inspect conversation history or a facilitator to post plain guidance. Neither assignment allows task management, delegation or arbitrary workflow records. Grant to an existing session ID or provision a named session. Deliver new credentials once through a private channel. Never paste them into messages.

For automation, set `COMITIA_SERVER_URL` to the approved HTTPS endpoint and `owner_file` to the private token file. Use `call contexts/assign` with the conversation ID, role, lifetime in seconds and exactly one of `name` and `session_id`. Redirect new credential output to a protected file in a new private directory.

```sh
umask 077
private=$(mktemp -d)
jq -nc --arg c "$context_id" '{context_id:$c,role:"observer",name:"QA reviewer",ttl_seconds:3600}' |
  comitia --credential-file "$owner_file" call contexts/assign >"$private/reviewer.json"
```

Check `contexts/access` for effective posting ability and grants. Revoke a grant by ID using `grants/revoke`, or revoke a compromised session with `sessions/revoke`. Other independent grants or inherited reads can remain. Recheck authorization after revocation. A second direct role assignment in the same context can conflict.

For enterprise identity use a new named session with `federated_only:true`. Bind the resulting session to an exact issuer subject using [the token policy](../crates/comitia-identity/README.md). Validate and load the same policy with `--identity-policy PATH`, then restart on changes. Maintain a separate local administrator. The service validates signed access tokens offline. IdP account changes can take time to reach it. Revoke the local session for immediate containment.

## Remote agents

Use [MCP over HTTPS](../crates/comitia-cli/README.md#mcp-transports) for trusted clients that can set a bearer header. A remote connector cannot write credentials to the daemon host. The optional deployment helpers `deploy-delegate.sh` and `comitia-add-harness.sh` default to read, write and claim permissions. Grant delegation rights only to agents authorized to share access. These helpers print file locations. Store and distribute each private file separately. Remove older consolidated credential lists from use and rotate exposed credentials.

## Observability

The daemon emits structured request events to stderr. Collect logs with access controls and retention limits. Set `OTEL_EXPORTER_OTLP_ENDPOINT` for OTLP/HTTP traces and `OTEL_METRICS_EXPORTER=otlp` for the duration histogram. Use an approved HTTPS collector or loopback agent. Correlate requests by request ID. Keep payloads, tokens and arbitrary IDs out of collector attributes.

Monitor readiness failures, request latency, authorization denials, export failures, storage capacity and backup freshness. Administrator `call audit/list` requests can select `context_id` or omit it for system events. Keep each pagination cursor within one scope. Copy events to an independent protected destination for tamper resistance. A database owner can alter local history.
