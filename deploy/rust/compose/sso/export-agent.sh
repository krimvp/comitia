#!/usr/bin/env bash
# Copy one demo identity to a new private directory on the Docker host.
set +x
set -euo pipefail
unset CDPATH
umask 077
if [[ $# != 2 || -z $2 ]]; then
    echo "Usage: $0 review-worker|audit-reader|SESSION_ID NEW_DIRECTORY" >&2
    exit 2
fi
root=$(cd "$(dirname "$0")"/../../../.. && pwd -P)
compose=(docker compose -f "$root/compose.sso.yaml" -p "${COMPOSE_PROJECT_NAME:-comitia-sso}")
case "$1" in
    review-worker|audit-reader)
        sid=$("${compose[@]}" exec -T comitia cat "/data/local/$1.id") ;;
    *) sid=$1 ;;
esac
if [[ ! $sid =~ ^[0-9a-f]{32}$ ]]; then
    echo 'Expected a demo agent name or a managed session ID.' >&2
    exit 2
fi
destination=$2
[[ $destination = /* ]] || destination=$PWD/$destination
mkdir -m 0700 -- "$destination"
cd -P -- "$destination"
cleanup() {
    [[ ! -f agent.json ]] || unlink agent.json
    [[ ! -f ca.crt ]] || unlink ca.crt
    rmdir -- "$PWD"
}
trap cleanup EXIT
"${compose[@]}" exec -T provisioner cat /issuer/ca.crt >ca.crt
"${compose[@]}" exec -T provisioner python3 -c '
import json, sys
try:
    with open("/agents/comitia-" + sys.argv[1] + ".json") as f:
        config = json.load(f)
except FileNotFoundError:
    sys.exit("No credential yet. Check agent status and wait for provisioning.")
config["ca_file"] = sys.argv[2]
json.dump(config, sys.stdout)
' "$sid" "$PWD/ca.crt" >agent.json
test -s agent.json && test -s ca.crt || exit 1
trap - EXIT
