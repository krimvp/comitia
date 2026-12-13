# Run a Kubernetes pilot with PostgreSQL

Use this path to try Comitia on an existing cluster. The [setup helper](quickstart.py)
creates credentials and certificates, starts PostgreSQL, applies migrations
and checks access before it starts Comitia.

**One database pod holds all data.** You handle backups, recovery and certificate
renewal. For managed failover, use [external PostgreSQL](helm/README.md#prepare-a-release).
For a local trial, use [SQLite](../../docs/USING-COMITIA.md#isolated-demo).

## Prepare the operator machine

- Install Python 3.11+, OpenSSL 3 and kubectl. Use Helm 3 **or**
  [Terraform](terraform/README.md#prepare-once) for this release.
- Get the [verified image](README.md#docker) and matching local binary.
  The helper uses `target/release/comitia-rs` unless you pass `--binary PATH`.
- Check the [cluster requirements](helm/README.md#prepare-a-release). Use a
  dedicated namespace with encrypted Secrets and enforced network policies.
  The operator needs release management, Secret creation, pod exec and port
  forwarding rights.

From the repository root, choose the context and image. Use a new private
directory outside the checkout. Keep these settings for either install path.

```sh
umask 077
context='your-reviewed-context'
image='registry.example.org/platform/comitia@sha256:REPLACE_WITH_VERIFIED_DIGEST'
private="$HOME/.local/share/comitia/pilot"
```

Create the namespace if needed with
`kubectl --context "$context" create namespace coordination`.
The defaults are release `pilot` and namespace `coordination`. If you change
them, use the same names in every command and plan.

| Choose before installation | Option |
| --- | --- |
| Storage | The default claim is 10 GiB. Set `--storage-class NAME` and `--storage 20Gi` to change it. |
| Registry | Repeat `--pull-secret NAME` for existing pull Secrets. |
| HTTPS | Use the generated test certificate or pass `--tls-secret NAME`. |
| Identity | Use Comitia sessions or supply `--identity-policy PATH` for [federation](../../crates/comitia-identity/README.md). For browser sign-in, repeat `--identity-cidr CIDR` for provider addresses. Set `--identity-port` if the provider uses a port other than 443. |
| Telemetry | Read structured logs on stderr. Add a [collector](helm/README.md#traffic-and-telemetry) to both values files for traces and metrics. |

## Install with Helm

```sh
python3 deploy/rust/quickstart.py install --context "$context" --directory "$private" --image "$image"
```

This command installs PostgreSQL, initializes the database and starts the
service. Continue to [verify access](#verify-access).

## Install with Terraform

Use this path when Terraform owns the release. Review the [state requirements](terraform/README.md#prepare-once)
first. Use the same kubeconfig for kubectl and Terraform. The Helm CLI is optional.

**First, install the database.** The helper creates the Secrets outside
Terraform. The first plan keeps Comitia stopped. Review it before applying.

```sh
python3 deploy/rust/quickstart.py prepare --context "$context" --directory "$private" --image "$image"
export TF_VAR_context="$context"
export TF_VAR_values_file="$private/paused.yaml"
terraform -chdir=deploy/rust/terraform init -lockfile=readonly
terraform -chdir=deploy/rust/terraform apply
```

**Next, initialize the database and start Comitia.** Review the second plan.
Keep the active values file selected for future plans.

```sh
python3 deploy/rust/quickstart.py initialize --context "$context" --directory "$private"
export TF_VAR_values_file="$private/values.yaml"
terraform -chdir=deploy/rust/terraform apply
```

## Verify access

1. Protect the entire private directory. It contains keys, passwords and
   `owner.json`. Read `credential.Token` privately. Issue the sessions you
   need before the initial administrator session expires in 24 hours.
2. [Check HTTPS and permissions](helm/README.md#verify-access). The generated
   service CA is `$private/service/ca.crt`. Open
   `https://pilot-comitia.coordination.svc/ui/` from an authorized client
   with a route to the Service and trust in that CA.
3. Replace test certificates before day 89. Use new Secret names in both
   values files. During maintenance, replace the database certificate and
   runtime trust bundle together. Preserve database identity and passwords.

## How the database is isolated

The daemon uses `pilot-runtime` to reach `pilot-pg.coordination.svc:5432`
over verified TLS. Network policy admits matching application pods and denies
outbound database traffic. PostgreSQL accepts migrations only through a TLS
loopback connection. The helper uses a temporary port forward. Anyone who
can run commands in the database pod can act as database administrator.

NGINX uses `pilot-tls`. PostgreSQL uses `pilot-pg`. A custom
`postgresql.serverSecret` needs `password`, `tls.crt` and `tls.key`. Cover
the database Service name and `127.0.0.1` in the certificate. If you mirror
the PostgreSQL 17 Alpine image, preserve UID 70 and its data layout.

## Upgrade and recover

**Stop writes.** Keep `paused.yaml` in sync with `values.yaml` except for
`maintenance: true`. Apply the paused file. Wait for all application pods
to exit. Leave PostgreSQL running.

**Back up the database.** For the default pilot, run this from your operator machine.

```sh
umask 077
kubectl --context "$context" -n coordination exec pilot-pg-0 -- pg_dump -U postgres -d comitia -Fc \
  > "$private/backup-$(date -u +%Y%m%dT%H%M%SZ).dump"
```

[Test a restore](../../crates/comitia-postgres/RECOVERY.md) in isolation.

**Apply migrations.** The helper checks the database ID, applies changes,
refreshes grants and tests runtime rights.

```sh
python3 deploy/rust/quickstart.py migrate --context "$context" --directory "$private" \
  --binary /secure/new/comitia-rs
```

**Restart Comitia.** Set the new image digest in both files. Apply
`values.yaml` with the same release manager and verify access.

Helm cannot undo schema changes. Treat a PostgreSQL major upgrade or a move
to an external database as a separate data migration. Changing the chart
mode does not copy data.

**After an interruption**, keep the private directory and any owner response.
Inspect the release, Secrets and claim. Finish `initialize` if setup stopped
before that step. For an initialized database, reuse `values.yaml`.

**After removal**, the claim and helper-created Secrets remain. Reinstall
with the same release name, namespace and active values. Never generate new
credentials over retained data. Deleting the namespace or claim can destroy
the database. Keep an independent backup.
