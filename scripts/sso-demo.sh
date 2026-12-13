#!/usr/bin/env bash
# Keep generated account details off redirected output and out of build logs.
set +x
set -euo pipefail
cd "$(dirname "$0")/.."
compose=(docker compose -f compose.sso.yaml -p comitia-sso)
case "${1:-up}" in
  up) "${compose[@]}" up --build --wait --wait-timeout 180 ;;
  down) exec "${compose[@]}" down ;;
  accounts) ;;
  *) echo "Usage: bash scripts/sso-demo.sh [up|accounts|down]" >&2; exit 2 ;;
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
