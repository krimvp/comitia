# Give an agent its own identity

Register one identity per workload. Keep separate credentials for production,
test and each team. A process can report its instance ID. That label helps
operators follow activity and carries no permissions.

## Choose who manages the credential

| Inspector choice | Who owns the credential | How to start |
| --- | --- | --- |
| Comitia | A local administrator | Save the token once. Use `--credential-file` with the server URL. |
| Existing service account | Your identity team | Register the signed subject and client ID of a dedicated OAuth client. |
| Managed service account | Your provisioning service | Register the agent and wait for the service to create its OAuth client. |

Try the [local Keycloak demo](../../deploy/rust/compose/sso/README.md#try-two-agents).
For a company rollout, start with an existing service account. This leaves
provider administration with your identity team.

## Assign access

Open [Manage agents](../../docs/inspector.md#manage-agents) as a local
administrator with read access. Enter a name and owner. These fields help
people find the right team. They confer no access.

| Direct role | What it allows |
| --- | --- |
| None | No direct grant. Check inherited read access from parent conversations. |
| Reader | Read the conversation. |
| Writer | Read and post. |
| Worker | Read, post and claim tasks. |

A role applies to the selected conversation. Its grant ends no later than
the issuing administrator session. Reassign it with a current administrator
session to renew access. Agents cannot delegate their grants.

Disable an agent to block it across the server. Retire it to make that
decision permanent. Retirement keeps the session and audit history. Rotation
keeps the session ID. Rotate existing service accounts at the provider.
For immediate cutoff, disable in Comitia first and wait for old tokens to
expire before enabling a compromised account. A native credential stays
valid after re-enabling unless rotated. Retire a compromised native identity.

## Enable OAuth clients

Add this table to the server's [identity policy](README.md) on every replica.
Keep the issuer, audience and either browser discovery or pinned keys.
Restart after validation. Leave the table out for local credentials alone.

```toml
[agents]
enabled = true
```

Set up the provider to issue short-lived RS256 access tokens of type
`at+jwt` with a stable service account `sub`, a unique `client_id` and the
single Comitia audience. Restrict each client to client credentials. Keep
human login and agent clients separate. Any top-level `required_group`
also applies to agents.

With this option on, tokens with a client ID other than the browser client
must match a registered issuer, subject and client ID. Human group roles
cannot extend an agent's rights. Check existing API clients before enabling
this rule. Never assign human groups to service accounts. Client IDs of
the form `comitia-` followed by 32 lowercase hex digits are reserved.

## Connect a worker

Mount a private JSON file from your secret manager. Use a regular file
without symlinks, mode `0600` on Unix, up to 4096 bytes. Example values
follow. Keep real secrets out of the repository.

```json
{
  "server_url": "https://comitia.example.org",
  "issuer": "https://login.example.org/team",
  "audience": "urn:comitia:api",
  "client_id": "release-review",
  "client_secret": "REPLACE_IN_SECRET_MANAGER"
}
```

Use `comitia-rs --agent-file /run/secrets/agent.json server-info` to check
the connection. For an MCP host, use the same command with `mcp` in place
of `server-info`. Omit other credentials and server overrides.

The client uses OpenID discovery and `client_secret_basic`. The token
endpoint must share the issuer's HTTPS origin. Set optional `scope`,
`max_token_age_seconds` to match a shorter server limit, or `ca_file`
to an absolute PEM path for private TLS. The client renews short-lived
tokens in memory. Restart it after replacing a client secret. Other hosts
can supply their own access token with each HTTPS request.

## Add a provisioning service

The optional worker runs separately. Give it only the provider rights
needed for its own clients and a private secret store. Generate a random
32-byte secret encoded as 64 lowercase hex characters with prefix `cp_`.
Give the full token to the worker. Put only its lowercase SHA-256 digest
under `[agents]` as `provisioner_sha256`. Hash the prefix too, without a
trailing newline. Protect this token as a provisioning credential.

Use HTTPS and the canonical JSON API. A worker can read pending requests
and confirm a provider subject. It cannot grant access or read conversations.

| POST route | Caller and request |
| --- | --- |
| `/v1/agents/list` | Admin sends `context_id`, optional `limit` up to 100 and `after_id`. |
| `/v1/agents/create` | Admin sends `context_id`, `name`, `owner`, `role` and `mode` of `native`, `external` or `managed`. External also needs `subject` and `client_id`. |
| `/v1/agents/update` | Admin sends `context_id`, `session_id` and `action`. Use `access` with `role`, `owner` with `owner`, or `disable`, `enable`, `rotate` or `retire`. |
| `/v1/agents/pending` | Worker sends `{}` and receives up to 100 pending records for its issuer. |
| `/v1/agents/sync` | Worker confirms `session_id`, `generation` and the verified provider `subject`. |

Reconcile the latest generation idempotently. Verify ownership before
changing any client. Publish or withdraw its secret before confirming.
A stale generation or changed subject returns 409. Fetch pending work
again. Access stays blocked until the provider confirms the current
generation. Monitor pending changes and alert on repeated failures.

The [worker](../../deploy/rust/compose/sso/worker.py) and
[Keycloak adapter](../../deploy/rust/compose/sso/keycloak.py) demonstrate
the contract with local transport and a file store. Replace those demo
components before deploying to a shared network.
