# Find the code

## Follow a message

1. The [CLI](../crates/comitia-cli/src/) or [MCP tool](../crates/comitia-http/src/mcp.rs) sends `messages/append`.
2. The [HTTP adapter](../crates/comitia-http/src/) checks the request. A direct CLI call starts at the next step.
3. The [service](../crates/comitia-service/src/lib.rs) checks access and [validates the message](../crates/comitia-service/src/ops/messages.rs).
4. The [store](../crates/comitia-storage/src/) commits the transaction.

## Find a change

| Area | Location |
| --- | --- |
| Build, pinning and dependency resolution | [Cargo workspace](../Cargo.toml), [lockfile](../Cargo.lock), [toolchain](../rust-toolchain.toml) |
| TOML and overrides | [comitia-config](../crates/comitia-config/) |
| REST routing, field aliases and request limits | [server](../crates/comitia-http/src/server.rs), [wire](../crates/comitia-http/src/wire.rs) |
| Identity verification | [comitia-identity](../crates/comitia-identity/) |
| Sessions, permissions, grants, context hierarchy | [authorization](../crates/comitia-service/src/auth.rs), [operations](../crates/comitia-service/src/auth/) |
| Tasks, messages, leases and receipts | [operations](../crates/comitia-service/src/ops/), [schema descriptors](../crates/comitia-service/builtins.json) |
| References, audit and activity | [records](../crates/comitia-service/src/records.rs), [presence](../crates/comitia-service/src/presence.rs) |
| Connections and migrations | [SQLite](../crates/comitia-sqlite/), [PostgreSQL](../crates/comitia-postgres/), [SQL](../migrations/) |
| OpenTelemetry | [comitia-telemetry](../crates/comitia-telemetry/) |
| Embedded web assets | [inspector](../pkg/httpapi/ui/), [tests](../pkg/httpapi/ui-tests/) |
| Installers and deployment | [scripts](../scripts/README.md), [release staging](../deploy/rust/README.md), [Kubernetes](../deploy/rust/helm/README.md) |
| Onboarding | [skill](../skills/comitia/), [site](../site/), [docs tests](../scripts/test_docs_onboarding.py) |
| Integration tests | [conformance](../tests/conformance/), [migration](../tests/migration/) |

[Choose the tests to run](../CONTRIBUTING.md#test).
