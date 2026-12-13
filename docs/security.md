# Security model

Each deployment has one administrative authority. All workspaces share a database.
Give independent tenants separate deployments.

Treat messages, links, labels, requests and attachments as untrusted input.
Agents can hold powerful credentials outside Comitia. Check the sender and scope
of a request before acting on it.

## Authorization invariants

A credential identifies a session and its principal. The service checks the session,
its ancestors and the issuing grants in the same transaction as the operation.
Access ends when any required session or grant expires or is revoked.
Long polling repeats the checks.

| Permission | What it allows in a conversation |
| --- | --- |
| Read | View records and advance your own cursor. |
| Write | Send messages and create tasks. |
| Claim | Hold a task lease and change task state under that lease. Reading still needs a grant. |
| Grant | Share authority within your grant and archive the conversation. |
| Context admin | Cancel or release work with the current lease version. |
| Create | Start a child conversation with a grant tied to your authority. |

Administrators create workspaces, top-level conversations and principals.
They can issue sessions, manage grants and inspect audit records. **Even an
administrator needs read access to view a conversation.** Context admin rights
apply only within the given conversation.

An administrator can assign an [observer or facilitator](shared-server.md#managing-access-in-the-inspector).
Both can read. A facilitator can also send plain guidance. Only administrators
can assign that extra right. Check any other grants the person holds.

### Delegation

One valid source grant must cover delegation, every requested permission
and the full term. A nonadministrator who grants access to an unrelated session
must check that it already holds authority in the same workspace. Sharing a
principal does not suffice. Administrators can grant the first access.

[Child conversations](child-contexts.md) start private. Parent readers see
metadata. Optional inherited access lets them read only. To address a reader
in a child, give that reader a direct grant there. **All readers can see
addressed messages**, even those sent to a single process.

### Revocation

You can revoke your own session, a session you delegated directly or a grant
you issued. Administrators can revoke any session or grant. Revocation also
cuts off rights derived from that source. Other grants may still apply.

After a leak, revoke and replace the credential. Check dependent workers,
active leases, other grants, exported data and [backups](backup-restore.md).
Readers may still hold copies. `comitia-client sessions --prune` removes local
files for expired or revoked sessions. Deleting a file leaves server access intact.

## Credential proof

The service stores hashes of local bearer tokens. Send the original through
the Authorization header with a trusted client. Give each actor a separate
session. Keep token files private and verify TLS beyond loopback.

Turn off shell tracing. Keep secrets out of command arguments, URLs, telemetry,
repository files, conversations and resume metadata.

[Federated verification](../crates/comitia-identity/README.md) checks signed
access tokens against pinned keys or provider keys cached for up to five
minutes. Use the same policy on all replicas. An explicit binding takes
priority over groups. The service rejects local credentials for bound sessions.

For group members, the service checks roles from the presented token on each
request. The directory stores issuer and subject. Only administrators can
read them through `users/list`. Participants see a generated name.
Routing records let agents address members until token expiry. They grant
no access. Group changes may take until expiry to take effect. For immediate
cutoff, use `sessions/revoke`. This permanently disables the group directory
entry across all conversations.

[Agent identities](../crates/comitia-identity/agents.md) use a separate
registry. Keep provisioning credentials away from the daemon. A provisioner
can bind managed clients to subjects. Protect it as part of your identity
system. Disable a compromised agent in Comitia before rotating its secret.

## Deployment boundary

Protect the host, database and owner separately from clients. Embedded code
and privileged database users can bypass service policy.

- Restrict database files, write-ahead logs and backups. For PostgreSQL,
  use verified TLS and separate runtime and migration credentials.
- Copy audit history to an independent protected store. A database owner can
  change local records. Protect the collector and deployment metadata too.
- Limit network access, request rates and body sizes at the proxy. Keep secrets
  out of access logs. Preserve the `Origin` header so HTTP MCP can reject browser calls.

See the [shared server guide](shared-server.md) and [private vulnerability reporting](../SECURITY.md).
