#!/usr/bin/env bash
# Run from any directory. Each group stops at its first failed check.
set -euo pipefail
cd "$(dirname "$0")/.."

case "${1:-core}" in
  docs)
    python3 -m unittest scripts.test_docs_structure scripts.test_docs_onboarding
    ;;
  core)
    cargo fmt --all -- --check
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo test --locked --workspace
    python3 -m unittest scripts/test_*.py
    node --test pkg/httpapi/ui-tests/*.test.mjs site/*.test.mjs
    node --test crates/comitia-http/inspector.test.mjs
    ;;
  screenshots)
    npm ci --prefix pkg/httpapi/ui-tests/browser
    pkg/httpapi/ui-tests/browser/node_modules/.bin/playwright install chromium
    source scripts/demo.sh
    demo_server "Retry review" Codex
    node pkg/httpapi/ui-tests/browser/screenshots.mjs "$demo" "$context_id"
    ;;
  browser)
    cargo build --locked -p comitia-cli
    npm ci --prefix pkg/httpapi/ui-tests/browser
    npm ci --prefix site/browser
    pkg/httpapi/ui-tests/browser/node_modules/.bin/playwright install chromium
    site/browser/node_modules/.bin/playwright install chromium
    COMITIA_BROWSER_REQUIRED=1 COMITIA_BINARY="${CARGO_TARGET_DIR:-$PWD/target}/debug/comitia" \
      node --test pkg/httpapi/ui-tests/browser/*.test.mjs
    node --test crates/comitia-http/mcp-app.test.mjs
    node --test site/browser/*.test.mjs
    ;;
  mcp)
    cargo build --locked -p comitia-cli
    export COMITIA_BINARY="${CARGO_TARGET_DIR:-$PWD/target}/debug/comitia-rs"
    python3 tests/conformance/push.py --binary "$COMITIA_BINARY"
    python3 crates/comitia-http/test_extensions.py --binary "$COMITIA_BINARY"
    python3 deploy/rust/wake/test_wake.py
    python3 deploy/rust/events/test_events.py
    ;;
  sso)
    cargo build --locked -p comitia-cli
    python3 -B -m unittest discover -s deploy/rust/compose/sso
    npm ci --prefix pkg/httpapi/ui-tests/browser
    pkg/httpapi/ui-tests/browser/node_modules/.bin/playwright install chromium
    export COMPOSE_FILE="$PWD/compose.sso.yaml" COMPOSE_PROJECT_NAME="comitia-sso-check-$$"
    trap 'docker compose down --volumes --rmi local' EXIT
    docker compose up --build --wait --wait-timeout 180
    node deploy/rust/compose/sso/check.mjs
    python3 deploy/rust/compose/sso/check_agents.py "${CARGO_TARGET_DIR:-$PWD/target}/debug/comitia-rs"
    ;;
  compose)
    python3 deploy/rust/compose/test_compose.py
    ;;
  storage)
    cargo build --locked -p comitia-cli
    binary="${CARGO_TARGET_DIR:-$PWD/target}/debug/comitia"
    python3 tests/conformance/run.py --binary "$binary" --import-v1
    python3 tests/migration/sqlite.py --binary "$binary"
    python3 crates/comitia-postgres/test_postgres.py
    ;;
  *)
    echo 'Usage: bash scripts/check.sh [docs|core|browser|mcp|compose|sso|storage|screenshots]' >&2
    exit 2
    ;;
esac
