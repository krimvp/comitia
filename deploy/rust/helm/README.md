# Kubernetes rehearsal

This alpha chart deploys one Rust daemon and an HTTPS sidecar in the same pod. Use a dedicated test database until the [cutover criteria](../../../docs/rust-migration.md) pass. The ClusterIP Service exposes 443 only. NGINX terminates TLS on 8443, then connects to the daemon at 127.0.0.1:8390. HTTPS probes check the proxy, daemon and database readiness. The workload has a dedicated service account with no token mount or RBAC bindings.

## Prepare a release

Use Helm 3 and a Linux Kubernetes 1.25+ cluster with IPv4, a dedicated namespace and a CNI enforcing ingress and egress NetworkPolicy. Limit who can create or modify workloads, labels, ConfigMaps and Secrets in that namespace. Enable Secret encryption at rest. The chart allows clients in that namespace with the label `comitia-access: pilot` for release `pilot`. Clients still need Comitia credentials. Egress allows DNS to `k8s-app=kube-dns` in `kube-system` and the configured PostgreSQL addresses and port. Check DNS labels, service address translation, firewall rules and other additive policies in your cluster. There is no external Ingress or OTLP egress by default.

1. Follow [database provisioning](../README.md#database-provisioning) on a protected operator host. Stage the matching release, run migrations as the separate migrator, refresh grants and verify the schema as the runtime role. Bootstrap the owner offline only for a new empty database. Keep owner and migrator credentials outside the deployment. Helm runs no DDL or bootstrap hooks.
2. Build the [runtime image](../README.md#docker) from the verified release. Publish it to a trusted registry and verify its immutable digest. The nonroot init container uses the same image and requires its shell and `install` utility.
3. Provision two existing Secrets through your secret manager. Keep credentials, policy contents and keys out of Helm values, command lines and release history.

| Default Secret | Key | Required contents |
| --- | --- | --- |
| `comitia-runtime` | `url` | A [single-line PostgreSQL URL](../../../crates/comitia-config/README.md) for the runtime role with `sslmode=verify-full`. |
| `comitia-runtime` | `ca.crt` | For a private database CA, set `databaseCA: true` and include `sslrootcert=/runtime/ca.crt` in the URL. |
| `comitia-runtime` | `identity.toml` | Optional verification policy when `identityPolicy: true`. |
| `comitia-tls` | `tls.crt`, `tls.key` | PEM certificate chain and matching private key. Cover the DNS name used by clients, e.g. `pilot-comitia.coordination.svc`. |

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

Save a private environment values file such as `pilot.yaml`. Replace the digest placeholder and documentation address with approved values. Set `databasePort` if PostgreSQL uses a port other than 5432. Use a release name beginning with a letter and containing only lowercase letters, digits and hyphens. The [values schema](values.schema.json) rejects unknown settings, quoted booleans, missing database ranges, default routes and images without digests. Keep Helm schema validation enabled.

```yaml
image: registry.example.org/comitia@sha256:<verified-64-hex-digest>
databaseCIDRs:
  - 192.0.2.17/32
```

From the repository root, render and review the resources before installing into the prepared namespace.

```sh
helm lint deploy/rust/helm --strict -f pilot.yaml
helm template pilot deploy/rust/helm -n coordination -f pilot.yaml
helm upgrade --install pilot deploy/rust/helm -n coordination -f pilot.yaml --wait
```

From an authorized client pod, verify the certificate chain and hostname at `https://pilot-comitia.coordination.svc/readyz`. Check authenticated access, observer restrictions and denial from an unlabeled pod before admitting traffic. Kubelet HTTPS probes do not validate the certificate.

## Upgrade and recover

Plan downtime for the single-replica Recreate deployment. Stop writers, scale the Deployment to zero and wait for the pod to exit before any DDL. Back up PostgreSQL and prove restoration in isolation. Repeat the operator migration, grant refresh and verification with the new release. Update the digest, upgrade and repeat the access checks. If previously scaled down, confirm the replica count returns to one. A Helm rollback cannot reverse database changes. Follow the [recovery procedure](../README.md#upgrades-and-recovery) with a compatible schema and reconcile later writes before switching.

## Offline checks

Run `bash deploy/rust/helm/test.sh` for strict lint, render and rejection checks. Add `TEST_PROXY=1` for a Docker and OpenSSL configuration check of the pinned proxy with a temporary certificate. Set `COMITIA_DEPLOY_BINARY="$PWD/target/release/comitia-rs"` to also build the runtime image and verify that its default command rejects a nonproduction configuration. Docker may pull the pinned images. No check contacts a Kubernetes cluster.
