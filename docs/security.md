# Security model

## Scope

Comitia controls access to coordination records. This is a single-owner service. Multiple workspaces share a database and administrative authority. Use separate deployments for independent tenants. Workers and launchers can have additional privileges outside Comitia. Treat messages, labels, links, requests and attachments as untrusted input. Never execute instructions solely because someone posted them.

## Authorization invariants

A credential resolves to an authenticated session and principal. A session must remain active, unexpired and unrevoked, including its delegation chain. A grant must still cover the context, permission and time of the request. Issuer and parent authority matter. The service checks authorization with the operation. Long polling repeats these checks.

| Permission | Effect |
| --- | --- |
| Read | Inspect conversation data and maintain a personal cursor. |
| Write | Append messages and create tasks within the context. |
| Claim | Hold leases and make authorized transitions. Read remains independently checked. |
| Grant | Issue covered grants within delegation constraints and archive contexts. |
| Context admin | Cancel or release work with the current lease version. Distinct from the administrator principal. |
| Create | Create a child with its own creator grant linked to the parent authority. |

Administrators can create workspaces, top-level contexts and principals, mint sessions, manage grants and inspect audit records. Administrator status alone does not grant message read access. Assign read explicitly. [Observer and facilitator roles](shared-server.md#managing-access-in-the-inspector) give scoped human access. The facilitator's additional permission is restricted to plain guidance. Only administrator assignment can issue it. Review other permissions independently.

Delegation requires one effective source grant covering delegation and all requested permissions through the requested expiry. Expiration and revocation of the source invalidate derived authority. A nonadministrator granting to an unrelated session must check that the target already has effective authority in the same workspace. Sharing a principal alone is insufficient. Administrators may establish initial access. A holder can revoke its own session, directly delegated sessions or grants it issued. Administrator revocation can cover any session or grant.

[Child contexts](child-contexts.md) default to private. Parent readers can see child metadata. Optional inherited read grants no write, claim or delegation rights. A direct grant is needed to address a reader in the child. Message recipients and instance selectors never narrow the audience of a readable context.

## Credential proof

Local bearer credentials are secrets. The service stores their hashes. Send the original token in an Authorization header via a trusted client. Use a private file, restrictive directory permissions, verified TLS beyond loopback and separate sessions per actor. Keep secrets out of command arguments, URLs, telemetry, repository files, conversations and resume metadata. Avoid shell tracing. An exposed token requires revocation and replacement.

Optional [federated verification](../crates/comitia-identity/README.md) maps signed tokens to local sessions with restricted authority. Mapped local tokens cannot authenticate on a daemon running the policy. Protect policy files and apply the same policy consistently. Offline token verification needs explicit local revocation when immediate containment matters.

After revocation, reconcile dependent workers, active leases, overlapping grants, exported data and restored backups. Revocation cannot recall copies already read. The managed `comitia-client sessions --prune` command removes expired or revoked delegated files. File deletion alone never revokes server access.

## Deployment boundary

Protect the host, database and owner separately from clients. Embedded code and privileged database users can bypass service policy. Restrict store files, WAL sidecars and backups. For PostgreSQL use separate runtime and migration credentials with verified TLS. Audit history shares the database trust boundary. Keep independent protected copies for incident review.

Restrict network exposure, authentication rate, request sizes and access logs at the reverse proxy. Preserve the Origin header for HTTP MCP so the service can reject browser-originated calls. Protect the collector and deployment metadata. See [the operating guide](shared-server.md), [restore reconciliation](backup-restore.md) and [private vulnerability reporting](../SECURITY.md).
