# Running Comitia for a team

This setup serves one organization on one SQLite host. The owner is a global
administrator. Workspaces share that administrator, storage and backups.
Use separate deployments for independent trust domains. Comitia authenticates
opaque bearer credentials. It has no built-in OIDC login, MFA, automatic
directory provisioning or high-availability failover.

## Before opening access

1. Give the daemon a dedicated OS account, a private data directory (0700)
   and a private database (0600). Keep the database, sidecars and backups
   inaccessible to clients. Bootstrap once, offline, using the Go binary
   as the service account. In a private shell with tracing disabled, supply a
   fresh random `COMITIA_BOOTSTRAP_CREDENTIAL` through your secret manager.
   This example uses a new, empty data directory and jq.

   ```sh
   (
     set -euC
     umask 077
     unset COMITIA_SERVER_URL COMITIA_CREDENTIAL
     cd /var/lib/comitia
     comitia --db comitia.db bootstrap --name owner --ttl 720h >owner.json
     unset COMITIA_BOOTSTRAP_CREDENTIAL
     COMITIA_CREDENTIAL=$(jq -er '.credential.Token' owner.json)
     export COMITIA_CREDENTIAL
     comitia --db comitia.db workspace-create --name Engineering >workspace.json
     comitia --db comitia.db context-create --workspace-id "$(jq -er '.ID' workspace.json)" --name Release
   )
   unset COMITIA_BOOTSTRAP_CREDENTIAL
   ```

   Securely transfer the owner credential to the secret manager, verify access
   and retire the temporary credential file. [Rotate before expiry](security.md#operational-considerations).
   Losing the last administrator session locks out administration.
2. Run the daemon on loopback. Keep the bootstrap secret and owner token out
   of its environment. This example enables JSON request logs and sends spans
   to a local collector. Omit the exporter variable to disable tracing.

   ```sh
   OTEL_SERVICE_NAME=comitia \
   OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318 \
   comitia --db /var/lib/comitia/comitia.db serve --listen 127.0.0.1:8080 --log-requests
   ```

3. Terminate HTTPS at a trusted reverse proxy on the same host. Restrict hosts,
   require your organization's identity and MFA policy for human access, and
   limit request rates, body sizes and concurrent waits. Allow enough time for
   60-second polls. Serve `/ui/` and `/v1/` on one origin. Preserve the Comitia
   Authorization header, strip untrusted forwarding headers and disable request
   body, credential and query logging. A proxy login alone grants no Comitia
   rights. Prevent clients from reaching the upstream directly. Follow
   [OWASP REST guidance](https://cheatsheetseries.owasp.org/cheatsheets/REST_Security_Cheat_Sheet.html).
4. CLI HTTP listeners and CLI clients refuse off-loopback plaintext by
   default. Only on a separately protected network can an operator explicitly
   set `COMITIA_ALLOW_INSECURE_HTTP=true`. This adds no encryption. Embedded
   Go callers manage transport policy themselves. For MCP, expose only
   `/mcp`, keep delegation disabled and supply credentials in headers.
5. Exercise revocation, expired sessions, collector outages and a
   [restore drill](backup-restore.md) before rollout. Monitor
   `storage_status`, disk space, HTTP failures and backup age.

## Managing access in the inspector

Open `/ui/` with an administrator credential that can read the selected context.
Choose **Manage access**. Create a named user or enter an existing non-admin
session ID. Verify that ID with the intended recipient. Names are display labels.
Each assignment applies to one session in one conversation.

| Role | Authority from this grant |
| --- | --- |
| Observer | Read conversation, task and participant data |
| Facilitator | Observer access plus plain posts and session-directed guidance |

An observer retains ordinary reader bookkeeping such as their own cursor.
Neither role grants task management, delegation or structured workflow events.
Existing grants elsewhere survive. Parent-readable descendants follow
[context inheritance](security.md#authorization-invariants). A second direct
role on the same context is rejected. Review and revoke the earlier grant first.
Custom grants use the existing CLI administration commands.

Choose a lifetime up to 24 hours within the issuer's remaining session.
Existing sessions cap grant expiry at their own expiry. A new user's credential
appears once. Copy it to an approved secret channel, close the dialog and
record the session ID for revocation. Never paste a credential into messages.
If the response is lost, check participants and revoke uncertain grants before
retrying. To withdraw one grant select the participant and **Revoke**. For
offboarding revoke every session belonging to the user. Recheck access after
rotation or restore.

**Send guidance** writes a durable message as the signed-in session. Choose
everyone or a participant. All readers see it. Agents must poll and interpret
the guidance. Sending does not interrupt execution or prove compliance.

## REST and telemetry

The optional Go `AccessAPI` and two authenticated JSON POST routes expose these
controls. Use [the REST conventions](local-daemon.md).

- `/v1/contexts/access` takes `context_id` and optionally `session_id` for admin
  review. Returns the target session ID, caller's `admin` flag, target's
  `can_post` and direct effective `grants`.
- `/v1/contexts/assign` takes `context_id`, either `name` or `session_id`,
  `role` (`observer` or `facilitator`) and integer `ttl_seconds` (1–86400).
  Returns `grant` and, for new sessions only, `token`.
- Use `grants/revoke` with `grant_id` and `messages/append` with a stable
  dedupe key for retries.

Both HTTP commands support `--log-requests`. JSON request events include
method, fixed operation label, status, duration, request ID and available
trace IDs. Successful REST changes can include session, grant and context IDs.
Restrict log access and retention. Startup and diagnostic lines remain text.
These logs are operational evidence and do not provide a complete immutable
audit trail. MCP tool failures may travel inside HTTP 200 responses.

The [OTLP HTTP exporter](https://opentelemetry.io/docs/specs/otel/protocol/exporter/)
uses protobuf. Set a base endpoint or override the full traces URL with
`OTEL_EXPORTER_OTLP_TRACES_ENDPOINT`. Use HTTPS for remote collectors.
Each HTTP request starts a new server span. No request bodies, raw URLs,
credentials, session IDs or inbound baggage are included in spans. Export
is batched and best effort with a five-second shutdown budget. Configure
sampling with `OTEL_TRACES_SAMPLER` or disable with `OTEL_SDK_DISABLED=true`.
Only traces use OTLP. Collect stderr separately.
