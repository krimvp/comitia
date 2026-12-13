#!/usr/bin/env bash
# No cluster connection. Set TEST_PROXY=1 to run the pinned image with Docker.
set -euo pipefail
cd "$(dirname "$0")"
umask 077
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
image="registry.example.org/comitia@sha256:$(printf 'a%.0s' {1..64})"
flags=(--set "image=$image" --set 'databaseCIDRs[0]=192.0.2.17/32')
# Keep the operator example executable after replacing its digest placeholder.
sed "s|^image: .*|image: $image|" ../pilot.example.yaml >"$scratch/pilot.yaml"
helm lint . --strict -f "$scratch/pilot.yaml"
helm template pilot . "${flags[@]}" >"$scratch/default"
helm template pilot . "${flags[@]}" --set identityPolicy=true --set databaseCA=true \
  --set 'databaseCIDRs[1]=2001:db8::17/128' \
  --set collectorHost=otel.example.org --set 'collectorCIDRs[0]=192.0.2.21/32' >"$scratch/full"
assert_render() {
    grep -Fq -- "$2" "$scratch/$1" || { echo "Missing template output $2" >&2; exit 1; }
}
helm template pilot . "${flags[@]}" --is-upgrade --set maintenance=true \
  --set 'imagePullSecrets[0]=registry-read' >"$scratch/paused"
assert_render paused 'replicas: 0'
assert_render paused 'name: "registry-read"'
assert_render default 'replicas: 1'
assert_render default 'type: Recreate'
helm template pilot . "${flags[@]}" --set networkPolicy.dnsNamespace=cluster-dns \
  --set networkPolicy.dnsPodLabels.k8s-app=null --set networkPolicy.dnsPodLabels.component=resolver >"$scratch/dns"
assert_render dns 'kubernetes.io/metadata.name: "cluster-dns"'
assert_render dns 'matchLabels: {"component":"resolver"}'
enterprise=(-n coordination -f ../terraform/tests/enterprise.yaml)
helm lint . --strict "${enterprise[@]}"
helm template pilot . "${enterprise[@]}" >"$scratch/enterprise"
assert_render enterprise 'replicas: 3'
assert_render enterprise 'type: RollingUpdate'
assert_render enterprise 'maxSurge: 1'
assert_render enterprise 'maxUnavailable: 0'
assert_render enterprise 'kind: PodDisruptionBudget'
assert_render enterprise 'podAntiAffinity:'
assert_render enterprise 'cpu: 300m'
assert_render enterprise 'memory: 2Gi'
assert_render enterprise 'cpu: 500m'
assert_render enterprise 'comitia.io/secret-revision: "rotation-2"'
assert_render enterprise 'secret.reloader.stakater.com/reload: "api-runtime,comitia-tls"'
assert_render enterprise 'rate=100r/s;'
assert_render enterprise 'limit_conn clients 64;'
assert_render enterprise 'limit_req zone=requests burst=200 nodelay;'
assert_render enterprise 'kind: Ingress'
assert_render enterprise 'ingressClassName: "traefik-internal"'
assert_render enterprise 'cert-manager.io/cluster-issuer: "internal-issuer"'
assert_render enterprise 'secretName: "comitia-edge"'
assert_render enterprise 'router.tls: "true"'
assert_render enterprise 'service.serversscheme: https'
assert_render enterprise 'service.serverstransport: "coordination-pilot-comitia@kubernetescrd"'
assert_render enterprise 'kind: ServersTransport'
assert_render enterprise 'insecureSkipVerify: false'
assert_render enterprise 'serverName: "pilot-comitia.coordination.svc"'
assert_render enterprise 'secret: "comitia-service-ca"'
assert_render enterprise 'kubernetes.io/metadata.name: "gateways"'
assert_render enterprise 'kubernetes.io/metadata.name: "agents"'
assert_render enterprise 'matchLabels: {"app":"auditor"}'
assert_render enterprise 'cidr: "192.0.2.25/32"'
assert_render enterprise 'protocol: TCP, port: 443'
assert_render enterprise 'cidr: "192.0.2.53/32"'
if grep -Eq 'kube-dns|kube-system' "$scratch/enterprise"; then
    echo "DNS CIDRs should replace the pod rule" >&2
    exit 1
fi
helm template pilot . "${enterprise[@]}" --set maintenance=true >"$scratch/drained"
assert_render drained 'replicas: 0'
assert_render drained 'suspend: true'
assert_render enterprise 'kind: CronJob'
assert_render enterprise 'suspend: false'
assert_render enterprise 'concurrencyPolicy: Forbid'
assert_render enterprise 'activeDeadlineSeconds: 3600'
assert_render enterprise 'secretName: "comitia-backup"'
assert_render enterprise 'claimName: "encrypted-backups"'
assert_render enterprise 'value: "pg.example.org"'
assert_render enterprise 'name: PGSSLMODE, value: verify-full'
assert_render enterprise 'pg_restore --exit-on-error --file=/dev/null'
assert_render enterprise 'sha256sum -c comitia.sha256'
test "$(grep -c '192.0.2.25/32' "$scratch/enterprise")" = 1
test "$(grep -c '192.0.2.17/32' "$scratch/enterprise")" = 2
test "$(grep -c '192.0.2.53/32' "$scratch/enterprise")" = 2
sh -n files/backup.sh
if grep -Fq 'kind: PodDisruptionBudget' "$scratch/drained"; then exit 1; fi
if grep -Eq 'kind: (Ingress|ServersTransport|PodDisruptionBudget|CronJob)|secret-revision|stakater' "$scratch/default"; then
    echo "Unexpected opt-in resources" >&2
    exit 1
fi
bundle=(--set "image=$image" --set postgresql.enabled=true,databaseCA=true)
helm template pilot . "${bundle[@]}" --set postgresql.storageClass=fast >"$scratch/bundle"
assert_render bundle 'kind: StatefulSet'
if grep -Eq 'comitia_backup|kind: CronJob' "$scratch/bundle"; then exit 1; fi
helm template pilot . "${bundle[@]}" -n coordination \
  --set backup.enabled=true,backup.secret=pg-reader,backup.claim=archives >"$scratch/backups"
assert_render backups 'hostssl comitia comitia_backup all scram-sha-256'
assert_render backups 'value: "pilot-pg.coordination.svc"'
test "$(grep -c 'kind: NetworkPolicy' "$scratch/backups")" = 3
assert_render bundle 'storageClassName: "fast"'
assert_render bundle 'volumeClaimTemplates:'
assert_render bundle 'hostssl comitia comitia_runtime all scram-sha-256'
assert_render bundle 'secretName: "pilot-pg"'
assert_render bundle 'until comitia-rs --production true --postgres-url-file /runtime/url doctor'
test "$(grep -c 'kind: NetworkPolicy' "$scratch/bundle")" = 2
if grep -Eq 'ipBlock:|kind: (Secret|Job)|db migrate|bootstrap' "$scratch/bundle"; then
    echo "Unexpected external egress, credentials or automatic migration" >&2
    exit 1
fi
assert_render default 'comitia-access: "pilot"'
assert_render default 'install -m 0400 /source/url /runtime/url'
assert_render default '127.0.0.1:8390'
assert_render default 'listen 8443 ssl;'
assert_render default 'scheme: HTTPS, port: 8443, path: /readyz'
assert_render full 'install -m 0400 /source/ca.crt /runtime/ca.crt'
assert_render full 'install -m 0400 /source/identity.toml /runtime/identity.toml'
assert_render full '--identity-policy'
assert_render full 'cidr: "2001:db8::17/128"'
assert_render full 'https://otel.example.org:4318'
assert_render full 'OTEL_METRICS_EXPORTER'
assert_render full 'cidr: "192.0.2.21/32"'
assert_render full 'protocol: TCP, port: 4318'
assert_render default 'limit_req_status 429;'
assert_render default 'limit_conn clients 16;'
assert_render default 'ssl_protocols TLSv1.2 TLSv1.3;'
assert_render default 'ssl_ciphers ECDHE-'
assert_render default 'proxy_set_header X-Forwarded-Proto https;'
assert_render default 'proxy_set_header X-Forwarded-For "";'
assert_render default 'proxy_set_header Forwarded "";'
test "$(grep -c 'readOnlyRootFilesystem: true' "$scratch/default")" = 3
test "$(grep -c 'automountServiceAccountToken: false' "$scratch/default")" = 2
if grep -Eq 'OTEL_|4318|identity.toml|ca.crt|kind: (Secret|Job|StatefulSet)|containerPort: 8390|hostNetwork:|hostPort:' "$scratch/default"; then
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
reject "${enterprise[@]}" --set backup.host=
reject "${enterprise[@]}" --set backup.secret=api-runtime
reject "${enterprise[@]}" --set backup.claim=data-pilot-pg-0
reject "${enterprise[@]}" --set backup.claim=
reject "${enterprise[@]}" --set backup.schedule=invalid
reject "${enterprise[@]}" --set backup.database=postgresql://unsafe
reject "${bundle[@]}" --set backup.enabled=true,backup.secret=pilot-pg,backup.claim=archives
reject "${bundle[@]}" --set replicaCount=2
reject "${flags[@]}" --set replicaCount=0
reject "${flags[@]}" --set proxyLimits.concurrentRequests=0
reject "${flags[@]}" --set resources.limits.cpu=0
reject "${flags[@]}" --set resources.requests.memory=0Mi
reject "${flags[@]}" --set 'identityCIDRs[0]=192.0.2.25/32'
reject "${flags[@]}" --set 'networkPolicy.additionalClients[0].namespace=agents'
reject "${flags[@]}" --set networkPolicy.dnsPodLabels=null
reject "${flags[@]}" --set ingress.enabled=true
reject "${enterprise[@]}" --set ingress.host=ftp://invalid
reject "${enterprise[@]}" --set ingress.serviceCASecret=comitia-tls
reject "${enterprise[@]}" --set ingress.tlsSecret=api-runtime
reject "${enterprise[@]}" --set ingress.controllerPodLabels=null
reject "${enterprise[@]}" --set ingress.controllerNamespace=
reject "${enterprise[@]}" --set 'networkPolicy.dnsCIDRs[0]=0.0.0.0/0'
reject "${enterprise[@]}" --set 'identityCIDRs[0]=::/0'
reject "${bundle[@]}" --set databaseCA=false
reject "${bundle[@]}" --set 'databaseCIDRs[0]=192.0.2.17/32'
reject "${bundle[@]}" --set databasePort=5433
reject "${bundle[@]}" --set postgresql.image=postgres:latest
reject "${bundle[@]}" --set postgresql.storage=0Gi
reject "${bundle[@]}" --set postgresql.serverSecret=comitia-runtime
reject "${bundle[@]}" --set postgresql.password=oops
reject "${flags[@]}" --set-string maintenance=false
reject "${flags[@]}" --set 'imagePullSecrets[0]=bad/name'
reject "${flags[@]}" --set 'imagePullSecrets[0]=duplicate' --set 'imagePullSecrets[1]=duplicate'
reject "${flags[@]}" --set image=comitia:latest
reject "${flags[@]}" --set proxyImage=nginx:stable
reject "${flags[@]}" --set 'databaseCIDRs[0]=0.0.0.0/0'
reject "${flags[@]}" --set 'databaseCIDRs[0]=192.0.2.300/32'
reject "${flags[@]}" --set 'databaseCIDRs[0]=192.0.2.1/33'
reject "${flags[@]}" --set 'databaseCIDRs[0]=2001:db8::17/129'
reject "${flags[@]}" --set 'databaseCIDRs[0]=2001::db8::17/128'
reject "${flags[@]}" --set 'databaseCIDRs[0]=2001:db8:17/128'
reject "${flags[@]}" --set 'databaseCIDRs[0]=::/0'
reject "${flags[@]}" --set databasePort=65536
reject "${flags[@]}" --set runtimeSecret=comitia-tls
reject "${flags[@]}" --set runtimeSecret=invalid/name
reject "${flags[@]}" --set-string identityPolicy=false
reject "${flags[@]}" --set identityPolcy=true
reject "${flags[@]}" --set databaseCA=1
reject "${flags[@]}" --set collectorHost=otel.example.org
reject "${flags[@]}" --set 'collectorCIDRs[0]=192.0.2.21/32'
reject "${flags[@]}" --set collectorHost=otel.example.org --set 'collectorCIDRs[0]=0.0.0.0/0'
reject "${flags[@]}" --set collectorHost=token@otel.example.org --set 'collectorCIDRs[0]=192.0.2.21/32'
reject "${flags[@]}" --set collectorHost=otel..example.org --set 'collectorCIDRs[0]=192.0.2.21/32'
reject "${flags[@]}" --set collectorPort=65536
echo 'Helm rendering and negative checks passed'
if [[ -n "${COMITIA_DEPLOY_BINARY:-}" ]]; then
    mkdir "$scratch/image"
    install -m 0555 "$COMITIA_DEPLOY_BINARY" "$scratch/image/comitia-rs"
    runtime=$(docker build --quiet --network none -f ../Dockerfile "$scratch/image")
    # Check the image's default command, including flag precedence. No server
    # should start and no database or network should be required.
    printf 'production = false\n[database]\npath = "/tmp/local.db"\n' >"$scratch/config.toml"
    chmod 0644 "$scratch/config.toml"
    if docker run --rm --network none --read-only --security-opt=no-new-privileges \
        --cap-drop=ALL -e COMITIA_RS_PRODUCTION=false -v "$scratch/config.toml:/etc/comitia/config.toml:ro" \
        "$runtime" >"$scratch/startup.log" 2>&1; then
        echo 'Default image accepted a nonproduction database' >&2
        exit 1
    fi
    grep -Fq 'production requires an absolute PostgreSQL URL file path' "$scratch/startup.log"
    echo 'Default image rejected nonproduction settings'
fi
if [[ "${TEST_PROXY:-0}" == 1 ]]; then
    proxy=$(awk '/^proxyImage: /{print $2}' values.yaml)
    mkdir "$scratch/tls"
    openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj '/CN=localhost' \
        -keyout "$scratch/tls/tls.key" -out "$scratch/tls/tls.crt" 2>/dev/null
    chmod 0750 "$scratch/tls"
    chmod 0440 "$scratch/tls/"*
    mkdir -m 755 "$scratch/config"
    for manifest in default enterprise; do
        # Exercise the actual generated ConfigMap for both sets of rate limits.
        sed -n '/^  nginx.conf: |$/,/^---$/s/^    //p' "$scratch/$manifest" >"$scratch/config/nginx.conf"
        chmod 0644 "$scratch/config/nginx.conf"
        docker run --rm --network none --read-only --user 101:101 --group-add "$(id -g)" \
            --tmpfs /tmp:uid=101,gid=101,mode=700 --security-opt=no-new-privileges --cap-drop=ALL \
            -v "$scratch/tls:/tls:ro" -v "$scratch/config:/config:ro" --entrypoint /usr/sbin/nginx \
            "$proxy" -e stderr -t -c /config/nginx.conf
    done
fi
