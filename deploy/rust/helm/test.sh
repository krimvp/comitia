#!/usr/bin/env bash
# No cluster connection. Set TEST_PROXY=1 to run the pinned image with Docker.
set -euo pipefail
cd "$(dirname "$0")"
umask 077
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
image="registry.example.org/comitia@sha256:$(printf 'a%.0s' {1..64})"
flags=(--set "image=$image" --set 'databaseCIDRs[0]=192.0.2.17/32')
helm lint . --strict "${flags[@]}"
helm template pilot . "${flags[@]}" >"$scratch/default"
helm template pilot . "${flags[@]}" --set identityPolicy=true --set databaseCA=true \
  --set collectorHost=otel.example.org --set 'collectorCIDRs[0]=192.0.2.21/32' >"$scratch/full"
assert_render() {
    grep -Fq -- "$2" "$scratch/$1" || { echo "Missing template output $2" >&2; exit 1; }
}
assert_render default 'comitia-access: "pilot"'
assert_render default 'install -m 0400 /source/url /runtime/url'
assert_render default '127.0.0.1:8390'
assert_render default 'listen 8443 ssl;'
assert_render default 'scheme: HTTPS, port: 8443, path: /readyz'
assert_render full 'install -m 0400 /source/ca.crt /runtime/ca.crt'
assert_render full 'install -m 0400 /source/identity.toml /runtime/identity.toml'
assert_render full '--identity-policy'
assert_render full 'https://otel.example.org:4318'
assert_render full 'OTEL_METRICS_EXPORTER'
assert_render full 'cidr: "192.0.2.21/32"'
assert_render full 'protocol: TCP, port: 4318'
assert_render default 'limit_req_status 429;'
assert_render default 'limit_conn clients 16;'
test "$(grep -c 'readOnlyRootFilesystem: true' "$scratch/default")" = 3
test "$(grep -c 'automountServiceAccountToken: false' "$scratch/default")" = 2
if grep -Eq 'OTEL_|4318|identity.toml|ca.crt|kind: (Secret|Job)|containerPort: 8390|hostNetwork:|hostPort:' "$scratch/default"; then
    echo "Unexpected mount, credentials, migration or public listener" >&2
    exit 1
fi
reject() {
    if helm template pilot . "$@" >/dev/null 2>&1; then
        echo 'Unsafe configuration unexpectedly rendered' >&2
        exit 1
    fi
}
reject
reject --set "image=$image"
reject "${flags[@]}" --set image=comitia:latest
reject "${flags[@]}" --set proxyImage=nginx:stable
reject "${flags[@]}" --set 'databaseCIDRs[0]=0.0.0.0/0'
reject "${flags[@]}" --set databasePort=65536
reject "${flags[@]}" --set runtimeSecret=comitia-tls
reject "${flags[@]}" --set collectorHost=otel.example.org
reject "${flags[@]}" --set 'collectorCIDRs[0]=192.0.2.21/32'
reject "${flags[@]}" --set collectorHost=otel.example.org --set 'collectorCIDRs[0]=0.0.0.0/0'
reject "${flags[@]}" --set collectorHost=token@otel.example.org --set 'collectorCIDRs[0]=192.0.2.21/32'
reject "${flags[@]}" --set collectorPort=65536
echo 'Helm rendering and negative checks passed'
if [[ "${TEST_PROXY:-0}" == 1 ]]; then
    proxy=$(awk '/^proxyImage: /{print $2}' values.yaml)
    mkdir "$scratch/tls"
    openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=localhost' \
        -keyout "$scratch/tls/tls.key" -out "$scratch/tls/tls.crt" 2>/dev/null
    chmod 0750 "$scratch/tls"
    chmod 0440 "$scratch/tls/"*
    docker run --rm --network none --read-only --user 101:101 --group-add "$(id -g)" \
        --tmpfs /tmp:uid=101,gid=101,mode=700 --security-opt=no-new-privileges --cap-drop=ALL \
        -v "$scratch/tls:/tls:ro" -v "$PWD/files:/config:ro" --entrypoint /usr/sbin/nginx \
        "$proxy" -t -c /config/nginx.conf
fi
