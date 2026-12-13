#!/usr/bin/env bash
# Run from the repository root as an unprivileged user on an isolated Linux test host.
# Creates temporary services, signing keys and image layers. Never publishes a release.
set -euo pipefail
umask 077
for tool in cargo cargo-audit docker grype helm openssl python3 systemd-analyze; do
    command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; exit 1; }
done
if [[ $(id -u) == 0 ]]; then
    echo "Use an unprivileged test account" >&2
    exit 1
fi

cargo audit
cargo build --locked --release -p comitia-cli
binary="$PWD/target/release/comitia-rs"
version=$("$binary" version | python3 -c 'import json,sys; print(json.load(sys.stdin)["version"])')
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
openssl genrsa -out "$work/test.key" 3072
openssl rsa -in "$work/test.key" -pubout -out "$work/test.pub"
python3 deploy/rust/bundle.py --binary "$binary" --signing-key "$work/test.key" --output "$work/bundle"
python3 deploy/rust/release.py --root "$work" --version "$version" stage \
    --bundle "$work/bundle" --trusted-key "$work/test.pub"
stage="$work/$version"
sed "s|/opt/comitia/current|$stage|g" deploy/rust/comitia-rs.service >"$work/comitia-rs.service"
systemd-analyze verify "$work/comitia-rs.service"

runtime=$(docker build --quiet --network none -f deploy/rust/Dockerfile "$stage")
proxy=$(awk '/^proxyImage: /{print $2}' deploy/rust/helm/values.yaml)
docker pull "$proxy"
for image in "$runtime" "$proxy"; do
    grype "docker:$image" --fail-on high
done

export COMITIA_DEPLOY_BINARY="$stage/comitia-rs"
TEST_PROXY=1 bash deploy/rust/helm/test.sh
python3 deploy/rust/test_deploy.py -v
python3 crates/comitia-postgres/test_postgres.py
python3 tests/migration/native.py --binary "$COMITIA_DEPLOY_BINARY"
python3 tests/migration/sqlite.py --binary "$COMITIA_DEPLOY_BINARY"
python3 tests/conformance/run.py --binary "$COMITIA_DEPLOY_BINARY" --import-v1
python3 tests/conformance/identity.py --binary "$COMITIA_DEPLOY_BINARY"
python3 crates/comitia-http/test_redaction.py --binary "$COMITIA_DEPLOY_BINARY"
python3 tests/conformance/push.py --binary "$COMITIA_DEPLOY_BINARY"
python3 crates/comitia-http/test_extensions.py --binary "$COMITIA_DEPLOY_BINARY"
COMITIA_BINARY="$COMITIA_DEPLOY_BINARY" python3 deploy/rust/wake/test_wake.py
COMITIA_BINARY="$COMITIA_DEPLOY_BINARY" python3 deploy/rust/events/test_events.py
python3 tests/conformance/run.py --binary "$COMITIA_DEPLOY_BINARY" --stress
python3 scripts/stress_agents.py --binary "$PWD/target/release/comitia" --workers 12 --messages 100
echo "Isolated deployment checks passed for $version"
