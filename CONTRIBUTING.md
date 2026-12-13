# Contributing to Comitia

Read [the architecture](docs/architecture.md) for boundaries and [the code map](docs/code-map.md) to locate a change. Report suspected vulnerabilities through [SECURITY.md](SECURITY.md).

## Build

Use rustup with the [pinned toolchain](rust-toolchain.toml), a C compiler for bundled SQLite, Git and Python 3.11 or newer. Install jq for the executable onboarding tests, Node 22 and Playwright with Chromium for web tests, and Docker and OpenSSL for deployment rehearsals. Work from the repository root.

```sh
cargo build --locked -p comitia-cli
target/debug/comitia version
cargo build --locked --release -p comitia-cli
```

The `comitia` and `comitia-rs` binaries share Rust implementation and commands. Use `comitia` for managed installations and compatible v1 record names, and `comitia-rs` for the release examples. Both support `call` with canonical JSON. Keep local builds under Cargo's target directory. Use [release staging](deploy/rust/README.md) to verify distributed artifacts. A local build alone provides no proof of publisher identity.

## Test

For a fast loop, run `cargo test --locked -p comitia-service` or the corresponding crate's tests. Before review, check every affected boundary. Use temporary homes, private directories, disposable stores and distinct ports. Never point a test at a user's running Comitia instance.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
python3 -m unittest scripts/test_*.py
node --test pkg/httpapi/ui-tests/*.test.mjs site/*.test.mjs
python3 tests/conformance/run.py --binary target/debug/comitia --import-v1
python3 tests/migration/sqlite.py --binary target/debug/comitia
python3 crates/comitia-postgres/test_postgres.py
```

For browser checks, install the locked dependencies in both test directories. The two suites exercise the inspector against a real daemon and the static landing page.

```sh
npm ci --prefix pkg/httpapi/ui-tests/browser
npm ci --prefix site/browser
pkg/httpapi/ui-tests/browser/node_modules/.bin/playwright install --with-deps chromium
COMITIA_BINARY="$PWD/target/debug/comitia" node --test pkg/httpapi/ui-tests/browser/*.test.mjs
node --test site/browser/*.test.mjs
```

Run the [deployment checks](deploy/rust/README.md) for operator changes. Use `python3 tests/conformance/run.py --binary target/release/comitia --stress` for concurrent retries, ordering and restart coverage. Explain any missing verification in the review.

## Change a protocol operation

1. Start with a regression test that fails for the expected reason. Exercise the service with a real store or a client against a real daemon. Test positive and negative authorization, expiration and revocation.
2. Keep policy in `comitia-service`. Validate request shapes and limits, decide whether the transaction writes, authorize the requested resource and record the appropriate audit event. Check idempotent retries and race behavior.
3. Add the HTTP route to the allowlist. Check canonical and compatibility record names and avoid translating opaque envelope content. Preserve existing request forms and document intentional breaks.
4. For MCP, add the tool, field schema and argument conversion in the registry. Confirm the advertised arguments work against a live server. Update capability discovery and [the skill](skills/comitia/SKILL.md) as appropriate.
5. Update the CLI, UI, [message contracts](docs/message-protocol.md) and [conformance suite](tests/conformance/run.py) where affected. New sensitive inputs must stay out of request logs, traces, metrics and error messages.

## Change storage or deployment

Add new numbered migrations for both engines. Released migration checksums and frozen import fixtures are immutable. Test fresh installation, upgrade, incompatible history, backup, restore, restart and cross-engine import. Review runtime grants separately from migration permissions. Include operator steps for downtime, rollback and data reconciliation.

## Review rules

- Change public interfaces deliberately. Document behavior and compatibility effects in the same change.
- Ask before adding dependencies. Commit necessary lockfile updates. Keep scripts on the Python standard library and browser dependencies isolated.
- Keep documents within their reviewed budgets in [the documentation checks](scripts/test_docs_structure.py). Test examples as written. Check internal links and distinguish historical evidence from current deployment guidance.
