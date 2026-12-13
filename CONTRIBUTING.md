# Contribute to Comitia

Read [how a request works](docs/architecture.md) and [find the code](docs/code-map.md). Report suspected vulnerabilities [in private](SECURITY.md).

## Build

Start at the repository root. Install Git, rustup, a C compiler for SQLite and Python 3.11 or later. Rustup uses the [pinned toolchain](rust-toolchain.toml).

```sh
cargo build --locked -p comitia-cli
target/debug/comitia version
```

Cargo builds two commands from the same code. The installers use `comitia` for compatibility with earlier clients. The [operator guide](crates/comitia-cli/README.md) uses `comitia-rs`. Keep binaries in Cargo's target directory.

## Test

For a quick check, run the tests for the crate you changed. For example, run `cargo test --locked -p comitia-service` after a change to permissions.

Use the [check script](scripts/check.sh) for work that crosses a boundary. Run the groups that cover your change.

| Command | What it checks | Extra tools |
| --- | --- | --- |
| `bash scripts/check.sh docs` | Links, examples, the local demo and session handoff | jq |
| `bash scripts/check.sh core` | Formatting, Clippy, workspace, Python and JavaScript tests | jq and Node 22 |
| `bash scripts/check.sh mcp` | Legacy tools, live subscriptions, extensions, launcher and signed webhooks | OpenSSL 3 |
| `bash scripts/check.sh compose` | SQLite and PostgreSQL startup, roles, logs and persistent replay | Docker with Compose |
| `bash scripts/check.sh sso` | Keycloak login, live guidance, agent rotation and MCP token renewal | Docker Compose, port 8443, Node 22 and npm |
| `bash scripts/check.sh storage` | Protocol, import, SQLite and PostgreSQL | Docker, OpenSSL and jq |
| `bash scripts/check.sh browser` | Inspector and landing page in Chromium | Node 22 and npm. The script installs locked test packages and Chromium. |

After changing the inspector, run `bash scripts/check.sh screenshots` with the demo and browser tools. Review the [images](docs/screenshots/) and update their descriptions. The [capture script](pkg/httpapi/ui-tests/browser/screenshots.mjs) uses a temporary database. Session IDs and times change each run.

Use disposable homes, private directories, test databases and free ports. Never run tests against someone's service. For releases, follow the [deployment checks](deploy/rust/README.md) on an isolated host.

## Change a protocol operation

1. Write a failing test that uses a real store or daemon.
2. Keep policy in `comitia-service`. Check permissions and read or change the record in one transaction. Record the audit event there too.
3. Update the CLI, HTTP routes, wire formats, MCP registry, inspector and docs where needed.
4. Test who can act, what happens when access expires and how the service handles retries or a race. Check that logs and traces omit private inputs.

## Change storage or deployment

Add a numbered migration for each engine. Leave released checksums and frozen import fixtures intact. Test fresh installs, upgrades, incompatible history, backup, restore, restart and cross-engine import. Check the rights of both the migrator and the service.

Document downtime, rollback and how to reconcile later writes.

## Review rules

- Ask before adding dependencies. Commit lockfile changes with the code. Keep Python scripts on the standard library.
- Explain changes to public interfaces and update the [compatibility tests](tests/conformance/).
- Keep guides short. Put longer examples in tested helpers. Check [links and word budgets](scripts/test_docs_structure.py).
- Report the checks you ran, failures you found and anything you could not verify.
