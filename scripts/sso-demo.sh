#!/usr/bin/env bash
# Keep generated account details off redirected output and out of build logs.
set +x
set -euo pipefail
cd "$(dirname "$0")/.."
export COMPOSE_PROJECT_NAME="${COMPOSE_PROJECT_NAME:-comitia-sso}"
compose=(docker compose -f compose.sso.yaml -p "$COMPOSE_PROJECT_NAME")
case "${1:-up}" in
  up) "${compose[@]}" up --build --wait --wait-timeout 180 ;;
  down) exec "${compose[@]}" down ;;
  accounts) ;;
  owner)
    if [[ ! -t 1 || ! -t 0 ]]; then
        echo 'Use a private terminal for the demo owner credential.' >&2
        exit 1
    fi
    exec "${compose[@]}" exec -T comitia cat /data/local/owner.token ;;
  agent)
    shift
    exec bash deploy/rust/compose/sso/export-agent.sh "$@" ;;
  *) echo "Usage: bash scripts/sso-demo.sh [up|accounts|owner|agent NAME NEW_DIRECTORY|down]" >&2; exit 2 ;;
esac
echo 'Open https://127.0.0.1:8443/ui/ and choose Sign in with your organization.'
echo 'Check the local certificate fingerprint against this value before signing in.'
"${compose[@]}" exec -T keycloak cat /opt/keycloak/data/import/fingerprint
if [[ -t 1 && -t 0 ]]; then
    echo 'Private demo accounts. Use a separate browser profile for each user.'
    echo 'Alice observes, Bob sends guidance and Casey has no access.'
    "${compose[@]}" exec -T keycloak cat /opt/keycloak/data/import/accounts
else
    echo 'Run bash scripts/sso-demo.sh accounts in a private terminal to see the passwords.'
fi
echo 'For an agent, use bash scripts/sso-demo.sh agent review-worker NEW_DIRECTORY or choose audit-reader.'
