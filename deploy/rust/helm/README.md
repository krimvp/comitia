# Deploy Comitia with Helm

Use this chart on an existing cluster with your own PostgreSQL database.
For a database in the same release, use [the pilot](../quickstart.md#install-with-helm).

Each pod runs Comitia and NGINX. The private Service accepts HTTPS on port 443.
NGINX handles TLS on 8443 and forwards to `127.0.0.1:8390`. The service account
has no mounted token or role bindings. Ingress is off by default.

## Prepare a release

Use Helm 3 or [Terraform](../terraform/README.md). Keep a separate test
database until you meet the [release criteria](../../../docs/rust-migration.md).

| Check | What you need |
| --- | --- |
| Cluster | Linux Kubernetes 1.25+, IPv4 and a network plugin that enforces ingress and egress policies |
| Namespace | A dedicated namespace with encrypted Secrets. Restrict changes to workloads, labels, ConfigMaps and Secrets. |
| Database | [Apply migrations and grants](../README.md#database-provisioning) offline. Keep the owner and migrator credentials outside the deployment. |
| Image | Publish the [verified image](../README.md#docker) and record its digest. The init container uses its shell and `install` utility. |

### Supply credentials

Create these Secrets through your secret manager. Keep their contents out of
command arguments, values and release history.

| Secret | Key | Contents |
| --- | --- | --- |
| `comitia-runtime` | `url` | [Runtime URL](../../../crates/comitia-config/README.md) with `sslmode=verify-full` |
| `comitia-runtime` | `ca.crt` | Private database CA. Set `databaseCA: true` and add `sslrootcert=/runtime/ca.crt` to the URL. |
| `comitia-runtime` | `identity.toml` | Optional verification policy. Set `identityPolicy: true`. |
| `comitia-tls` | `tls.crt`, `tls.key` | PEM chain and key for the Service name, such as `pilot-comitia.coordination.svc` |

For a private registry, specify existing pull Secrets with
`imagePullSecrets: [registry-read]`.

For a new test installation, select the context first. Create the
`coordination` namespace if needed. These commands read protected files.
Omit the CA argument for a public database CA.

```sh
context='your-reviewed-context'
kubectl --context "$context" -n coordination create secret generic comitia-runtime \
  --from-file=url=/secure/runtime.url --from-file=ca.crt=/secure/database-ca.crt
kubectl --context "$context" -n coordination create secret tls comitia-tls \
  --cert=/secure/tls.crt --key=/secure/tls.key
```

The init container copies runtime files to memory with mode `0400` for UID
65532. The daemon mounts that copy read-only. Only the proxy reads the TLS
Secret. To rotate either Secret, create a new name, update `runtimeSecret`
or `tlsSecret` and upgrade.

For in-place updates, bump `secretRevision` to a new nonsecret string after
your secret manager finishes. If you already run [Reloader](https://docs.stakater.com/reloader/1.4/index.html),
set `reloader: true` to restart the deployment when either Secret changes.
Verify every pod picked up the change. Allow both credentials during a
rolling rotation. For urgent revocation, block access first.

## Traffic and telemetry

- **Clients.** For release `pilot`, label allowed pods in the same namespace
  with `comitia-access: pilot`. They also need Comitia credentials. To admit a
  client from another namespace, set `networkPolicy.additionalClients`. Each
  rule requires both a namespace name and matching pod labels.
- **Network.** The policy allows DNS to `k8s-app=kube-dns` in `kube-system`
  and the specified database destinations. Change `networkPolicy.dnsNamespace`
  or `dnsPodLabels` to match your resolver. Set `k8s-app: null` to remove that
  default label when supplying another. Use `networkPolicy.dnsCIDRs` instead
  for a DNS server at a fixed IP. Check address translation and other policies.
- **Identity.** For [sign-in](../../../crates/comitia-identity/README.md), set
  `identityPolicy: true`. Allow outbound provider requests with `identityCIDRs`
  and `identityPort` (default 443). Update the ranges when provider addresses
  change. Offline verification needs no provider traffic.
- **Limits.** Per source IP, NGINX allows 16 active requests and 30 requests
  per second with a burst of 60. Excess requests return 429. Long polls use
  a slot. Clients behind one proxy share limits. NGINX strips untrusted
  forwarding headers and uses the source address. Adjust `proxyLimits` after
  measuring concurrent requests and long polls behind your gateway.
- **TLS.** The [proxy settings](files/nginx.conf) allow TLS 1.2 with ECDHE
  and AES-GCM or ChaCha20-Poly1305, plus TLS 1.3.

To export traces and metrics, allow a trusted HTTPS collector and its actual
address ranges. The daemon adds `/v1/traces` and `/v1/metrics`. Check the
collector after a test request. Readiness does not check delivery.

```yaml
collectorHost: otel.example.org
collectorPort: 4318
collectorCIDRs: [192.0.2.21/32]
```

## Private ingress

The [example](../pilot.example.yaml) uses an existing internal Traefik 3.5+
controller. Enable its [Ingress](https://doc.traefik.io/traefik/reference/routing-configuration/kubernetes/ingress/)
and CRD providers. Install the matching [ServersTransport](https://doc.traefik.io/traefik/reference/routing-configuration/kubernetes/crd/http/serverstransport/)
CRD. For other controllers, leave `ingress.enabled` off and route to the private
Service through your own gateway.

1. Choose a private ingress class and HTTPS entry point. Check its load balancer,
   DNS and firewall. A class name alone cannot keep an endpoint private.
2. Fill in the `ingress` block. Use the actual controller namespace and pod
   labels. Give the private hostname its own TLS Secret or set
   `ingress.clusterIssuer` for [cert-manager](https://cert-manager.io/docs/usage/ingress/).
3. Store the Service CA under `ca.crt` in a separate `ingress.serviceCASecret`.
   The controller checks the backend certificate against the Service name.
   Keep the private keys in the two separate TLS Secrets.
4. Check HTTPS at `/readyz` and `/ui/` through the gateway. Confirm that
   private clients can connect, outsiders cannot, and a mismatched backend
   certificate fails in a test deployment. Exclude credentials and callback
   query strings from gateway logs and traces.

## More than one replica

The default is one replica. With external PostgreSQL, set `replicaCount: 3`
to run three pods. The scheduler prefers different nodes. A disruption
budget permits one voluntary disruption at a time. During a compatible
upgrade, the deployment can start one extra pod and waits for readiness
before removing an old pod.

Size `resources` and `proxyResources` per pod. Allow room for the extra pod
and database connections. The [example with three replicas](../terraform/tests/enterprise.yaml)
includes request limits, DNS, access rules and a private ingress. Replace
its test addresses and image digest. Test traffic during pod loss and
database failover before relying on redundancy.

## Install and verify

Copy [the example](../pilot.example.yaml) to `pilot.yaml` at the repository
root. Set the verified image digest, database address ranges and any custom
port. Keep environment files outside the chart. Leave [schema checks](values.schema.json)
enabled. Use a release name that starts with a lowercase letter and contains
only lowercase letters, digits and hyphens.

Set `context` to the intended cluster context. Review the rendered resources
first. If Terraform owns this release, use
[its plan](../terraform/README.md#plan-and-install) instead.

```sh
helm lint deploy/rust/helm --strict -f pilot.yaml
helm template pilot deploy/rust/helm -n coordination -f pilot.yaml
```

```sh
helm upgrade --install pilot deploy/rust/helm --kube-context "$context" -n coordination \
  -f pilot.yaml --reset-values --atomic --wait --timeout 10m
```

## Verify access

From an allowed pod, check the certificate chain and hostname at
`https://pilot-comitia.coordination.svc/readyz`. Test a valid login, a denied
observer write and a connection from an unlabeled pod. Kubelet probes do not
validate the certificate.

To check the Service locally, forward it on loopback.

```sh
kubectl --context "$context" -n coordination port-forward service/pilot-comitia 8443:443 --address 127.0.0.1
```

In another terminal, use your service CA. This check bypasses client routing
and policy.

```sh
curl --fail --cacert /secure/service-ca.crt --resolve pilot-comitia.coordination.svc:8443:127.0.0.1 \
  https://pilot-comitia.coordination.svc:8443/readyz
```

## Scheduled backups

The optional [CronJob](templates/backup.yaml) uses the PostgreSQL 17 tools
in `postgresql.image`. Use a matching client image for your server. It must
support UID 70, a shell and the [archive tools](files/backup.sh).

1. Provision a separate `comitia_backup` login with the
   [read-only backup grants](../../../crates/comitia-postgres/RECOVERY.md#capture-a-protected-archive).
   Refresh its rights after migrations.
2. Create a dedicated encrypted PVC writable by group 70. Keep a separate
   copy outside the cluster. Set retention and monitor free space. The job
   never deletes an archive.
3. Create a separate Secret with `ca.crt` and a private [pgpass](https://www.postgresql.org/docs/17/libpq-pgpass.html)
   file under key `pgpass`. Match the exact host, port, database and login.
4. Add these values and apply the release. For the bundled pilot, omit
   `host`. Use the Service name in pgpass, such as `pilot-pg.coordination.svc`.
   Enabling or disabling backup on the pilot restarts PostgreSQL to update
   client access rules. Plan downtime.

```yaml
backup:
  enabled: true
  host: pg.example.org
  database: comitia
  secret: comitia-backup
  claim: encrypted-backups
  schedule: "15 2 * * *"
```

The scheduler uses the cluster controller's time zone. Alert on failed Jobs
and a stale CronJob `status.lastSuccessfulTime`. Check the first run. A
successful archive contains a schema dump, inventory and checksum. The job
reads the whole dump and checks the migration ledger. Ignore `.partial.*`
directories and investigate the failed run. Rehearse a
[restore](../../../crates/comitia-postgres/RECOVERY.md#restore-into-an-isolated-target)
before relying on the backup.

## Upgrade and recover

Plan downtime for a single replica. Use maintenance mode for schema changes,
incompatible releases and identity changes that must take effect together,
even with multiple replicas. Maintenance suspends scheduled backups.
Wait for running backup Jobs to finish.

1. Stop writers. Apply `maintenance: true` with the current values. Wait until
   no pods match `app.kubernetes.io/name=comitia,app.kubernetes.io/instance=pilot`.
2. Back up PostgreSQL and [test a restore](../../../crates/comitia-postgres/RECOVERY.md).
   Apply migrations, refresh grants and verify the runtime login.
3. Update the digest, remove maintenance mode and upgrade. Check that every
   replica is ready and repeat the access tests.

Helm cannot undo database changes. Follow [the recovery procedure](../README.md#upgrades-and-recovery)
and reconcile later writes before switching.

## Offline checks

Run `bash deploy/rust/helm/test.sh` for lint, rendering and invalid inputs.
Set `TEST_PROXY=1` for the Docker and OpenSSL proxy check. Set
`COMITIA_DEPLOY_BINARY="$PWD/target/release/comitia-rs"` to test the runtime
image's production checks. Run `bash deploy/rust/helm/test-backup.sh` for
a disposable TLS backup, restore and permission check. Docker may pull images.
The tests use no cluster.
