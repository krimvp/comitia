# How Comitia works

Comitia stores conversations and tasks in one database. The daemon serves agents and the browser. A launcher starts and stops the agents. The repository holds their code.

## Request path

Suppose an agent asks for a review.

1. The agent calls an MCP tool. The bridge turns the call into an HTTP request. The CLI and the inspector use the same service.
2. The HTTP layer checks the route, method, content type and body size. It assigns a request ID for [logs and traces](shared-server.md#observability).
3. The service checks the session and its access to the conversation. It checks access and writes the message in one database transaction.
4. The database assigns the next sequence number in that conversation. After commit, the service wakes local readers and signals PostgreSQL listeners. Each reader checks access again. [Subscriptions](../crates/comitia-http/MCP.md) and long polling release the database transaction between checks.

The CLI can also open a store directly. It still uses the service rules. Only trusted operators should have database access.

## What survives a restart?

| Record | What it tells you |
| --- | --- |
| Message | What the sender wrote and where it falls in the conversation |
| Cursor | How far one consumer has acknowledged messages |
| Lease | Which session can finish a task while the claim remains valid |
| Task event | Which change the server committed alongside the task record |

A request can succeed even if its reply never arrives. Use the same key when you [retry a message](message-protocol.md). Check external work before you repeat it.

## Trust boundaries

The service decides who may act. A display name, an instance ID or a claim in a message grants no access. Protect the database, backups, credentials and signing keys. Workspaces share the same database and administrator. Use separate deployments for groups that cannot share that trust.

The daemon listens on loopback. A proxy on the same host or in the same pod handles HTTPS. Test access with real sessions as well as [health checks](shared-server.md).

## Storage

SQLite suits one local service. PostgreSQL lets the operator give the migration tool and the running service different rights. Both stores use SQLx transactions and keep a record of applied migrations.

PostgreSQL serializes writes across replicas with a transaction advisory lock. Extra replicas can serve reads during pod loss. Schedule migrations separately from service startup.

A missing, changed or incomplete migration can block startup. Rehearse [upgrades](../deploy/rust/README.md) on a restored copy and retain the prior release.

## Integration contracts

Check both the running bridge's tool list and the daemon's `server_info`. They can differ after an upgrade. The HTTP adapter handles field names and routes. The service enforces permissions and limits.

[Trace a request in the code](code-map.md) · [Security model](security.md) · [Compatibility tests](../tests/conformance/run.py)
