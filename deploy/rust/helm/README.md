# Deploy Comitia with Helm

This alpha chart deploys one Rust daemon and an HTTPS sidecar in the same pod. Use a dedicated test database until the [cutover criteria](../../../docs/rust-migration.md) pass. The ClusterIP Service exposes 443 only. NGINX terminates TLS on 8443, then connects to the daemon at 127.0.0.1:8390. HTTPS probes check the proxy, daemon and database readiness. The workload has a dedicated service account with no token mount or RBAC bindings.

This guide uses external PostgreSQL. For a database in the release, follow [the bundled setup](../quickstart.md#install-with-helm).

## Prepare a release

Use Helm 3 or [Terraform](../terraform/README.md) with a Linux Kubernetes 1.25+ cluster with IPv4, a dedicated namespace and a CNI enforcing ingress and egress NetworkPolicy. Limit who can create or modify workloads, labels, ConfigMaps and Secrets in that namespace. Enable Secret encryption at rest. The chart allows clients in that namespace with the label `comitia-access: pilot` for release `pilot`. Clients still need Comitia credentials. Egress allows DNS to `k8s-app=kube-dns` in `kube-system` and the configured PostgreSQL addresses and port. Check DNS labels, service address translation, firewall rules and other additive policies in your cluster. There is no external Ingress or OTLP egress by default.

1. Follow [database provisioning](../README.md#database-provisioning) on a protected operator host. Stage the matching release, run migrations as the separate migrator, refresh grants and verify the schema as the runtime role. Bootstrap the owner offline only for a new empty database. Keep owner and migrator credentials outside the deployment. Helm runs no DDL or bootstrap hooks.
2. Build the [runtime image](../README.md#docker) from the verified release. Publish it to a trusted registry and verify its immutable digest. The nonroot init container uses the same image and requires its shell and `install` utility.
3. Provision two existing Secrets through your secret manager. Keep credentials, policy contents and keys out of Helm values, command lines and release history.

| Default Secret | Key | Required contents |
| --- | --- | --- |
| `comitia-runtime` | `url` | A [single-line PostgreSQL URL](../../../crates/comitia-config/README.md) for the runtime role with `sslmode=verify-full`. |
| `comitia-runtime` | `ca.crt` | For a private database CA, set `databaseCA: true` and include `sslrootcert=/runtime/ca.crt` in the URL. |
| `comitia-runtime` | `identity.toml` | Optional verification policy when `identityPolicy: true`. |
| `comitia-tls` | `tls.crt`, `tls.key` | PEM certificate chain and matching private key. Cover the DNS name used by clients, e.g. `pilot-comitia.coordination.svc`. |

If your registry requires authentication, provision a separate image pull Secret in the same namespace and add `imagePullSecrets: [registry-read]` to the values. Both containers and the init container can use it.

For a new test namespace, an operator can stage the two Secrets from protected files. Check the context first. Run this only when the namespace and Secrets do not already exist. For a public database CA omit the CA file and leave `databaseCA` disabled.

```sh
context='your-reviewed-context'
kubectl --context "$context" create namespace coordination
kubectl --context "$context" -n coordination create secret generic comitia-runtime \
  --from-file=url=/secure/runtime.url --from-file=ca.crt=/secure/database-ca.crt
kubectl --context "$context" -n coordination create secret tls comitia-tls \
  --cert=/secure/tls.crt --key=/secure/tls.key
```

Only the init container mounts the runtime Secret. It reads group-readable projections via the pod's fsGroup and copies each file with mode 0400 as UID 65532 into a memory volume. The daemon mounts that copy read-only. Only the proxy mounts the TLS Secret. Rotate either Secret by updating its versioned name in values (`runtimeSecret` or `tlsSecret`) and upgrading to replace the pod. Editing a Secret in place does not restart the pod.

## Traffic and telemetry

The proxy allows 16 simultaneous requests per source IP and 30 requests per second with a burst of 60. Excess requests return HTTP 429. Long polls use an active request slot. Review these limits if a proxy or NAT shares a single source address across clients. The sidecar ignores forwarded addresses for rate limiting and removes untrusted forwarding headers. TLS 1.2 requires an ECDHE suite with AES-GCM or ChaCha20-Poly1305. TLS 1.3 uses the proxy's standard suites.

To export traces and metrics, provide a trusted OTLP/HTTP collector with an HTTPS certificate trusted by the runtime. Allow only the actual collector addresses. The daemon appends `/v1/traces` and `/v1/metrics`. Check export at the collector after a synthetic call. Service readiness does not depend on export.

```yaml
collectorHost: otel.example.org
collectorPort: 4318
collectorCIDRs:
  - 192.0.2.21/32
```

## Install and verify

From the repository root, copy [the example](../pilot.example.yaml) with `cp deploy/rust/pilot.example.yaml pilot.yaml`. Keep environment files outside the chart directory. Enable `databaseCA: true` for the private CA example above. Replace the digest placeholder and documentation address with approved values. Set `databasePort` if PostgreSQL uses a port other than 5432. Use a release name beginning with a letter and containing only lowercase letters, digits and hyphens. The [values schema](values.schema.json) rejects unknown settings, quoted booleans, missing database ranges, default routes and images without digests. Keep Helm schema validation enabled.

```yaml
image: registry.example.org/comitia@sha256:<verified-64-hex-digest>
databaseCIDRs:
  - 192.0.2.17/32
```

Set `context` to the reviewed kubeconfig context. Render and review before installing into the prepared namespace. For a Terraform-managed release, use [the Terraform commands](../terraform/README.md#plan-and-install) instead.

```sh
helm lint deploy/rust/helm --strict -f pilot.yaml
helm template pilot deploy/rust/helm -n coordination -f pilot.yaml
helm upgrade --install pilot deploy/rust/helm --kube-context "$context" -n coordination \
  -f pilot.yaml --reset-values --atomic --wait --timeout 10m
```

## Verify access

From an authorized client pod, verify the certificate chain and hostname at `https://pilot-comitia.coordination.svc/readyz`. Check authenticated access, observer restrictions and denial from an unlabeled pod before admitting traffic. Kubelet HTTPS probes do not validate the certificate.

For a local operator check, forward the Service in one terminal and verify the host and CA from another. This checks the workload and certificate. Test cluster routing and policy separately from client pods.

```sh
kubectl --context "$context" -n coordination port-forward service/pilot-comitia 8443:443 --address 127.0.0.1
```

```sh
curl --fail --cacert /secure/service-ca.crt --resolve pilot-comitia.coordination.svc:8443:127.0.0.1 \
  https://pilot-comitia.coordination.svc:8443/readyz
```

## Upgrade and recover

Plan downtime for the single-replica Recreate deployment. Stop writers. Set `maintenance: true` in the current values and repeat the install command to scale the Deployment to zero. Confirm `kubectl --context "$context" -n coordination get pods -l app.kubernetes.io/name=comitia,app.kubernetes.io/instance=pilot` shows no pods before any DDL. Back up PostgreSQL and prove restoration in isolation. Repeat the operator migration, grant refresh and verification with the new release. Update the digest, remove the maintenance setting, upgrade and repeat the access checks. If previously scaled down, confirm the replica count returns to one. A Helm rollback cannot reverse database changes. Follow the [recovery procedure](../README.md#upgrades-and-recovery) with a compatible schema and reconcile later writes before switching.

## Offline checks

Run `bash deploy/rust/helm/test.sh` for strict lint, render and rejection checks. Add `TEST_PROXY=1` for a Docker and OpenSSL configuration check of the pinned proxy with a temporary certificate. Set `COMITIA_DEPLOY_BINARY="$PWD/target/release/comitia-rs"` to also build the runtime image and verify that its default command rejects a nonproduction configuration. Docker may pull the pinned images. No check contacts a Kubernetes cluster.
