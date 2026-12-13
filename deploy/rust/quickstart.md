# Kubernetes with bundled PostgreSQL

Use this path to try a private Comitia installation on an existing Kubernetes cluster. The chart adds one PostgreSQL 17 StatefulSet, a persistent volume claim, a headless Service and its own NetworkPolicy. The helper creates credentials, provisions the roles, migrates the database, verifies runtime permissions and issues the initial administrator credential before starting Comitia.

**This is a single-node pilot.** You own backups, certificate renewal and database recovery. For managed failover or point-in-time recovery, use [your own PostgreSQL](helm/README.md#prepare-a-release). For a local trial without Kubernetes, use the [SQLite demo](../../docs/USING-COMITIA.md#isolated-demo).

| Component | Pilot default | Other choices |
| --- | --- | --- |
| Database | PostgreSQL 17 on a retained 10 GiB claim | External PostgreSQL is the chart default. Use separate deployments for different databases. |
| HTTPS | Bundled NGINX and private test certificates | Supply an existing service certificate with `--tls-secret NAME`. |
| Authentication | Comitia sessions and conversation roles | Add a [verification policy](../../crates/comitia-identity/README.md) with `--identity-policy /secure/identity.toml`. |
| Observability | Structured logs on stderr | Configure an [external OpenTelemetry collector](helm/README.md#traffic-and-telemetry) in the values files. |
| Registry | Cluster image access | Repeat `--pull-secret NAME` for pre-provisioned pull Secrets. |

## Install with Helm

Use Python 3.11+, OpenSSL 3, Helm 3, kubectl, a [verified Comitia image](README.md#docker) and the matching local `comitia-rs` executable. The default executable path is `target/release/comitia-rs`. Use `--binary /absolute/path/to/comitia-rs` for another location. Use a protected operator machine with an explicit kubeconfig context. The operator requires release management, Secret creation, pod exec and port forwarding. Restrict these privileges and protect the private directory below.

The [cluster requirements](helm/README.md#prepare-a-release) apply. Use an existing dedicated namespace with encrypted Secrets and a NetworkPolicy-enforcing CNI. If needed, create the namespace once with `kubectl --context "$context" create namespace coordination`. Use a default storage class or supply `--storage-class NAME` and optionally `--storage 20Gi`. Choose storage before installation.

From the repository root, replace the context and image. Use a new private directory outside the checkout.

```sh
context='your-reviewed-context'
image='registry.example.org/platform/comitia@sha256:REPLACE_WITH_VERIFIED_DIGEST'
private="$HOME/.local/share/comitia/pilot"

python3 deploy/rust/quickstart.py install --context "$context" --directory "$private" --image "$image"
```

The defaults are release `pilot` and namespace `coordination`. If you change them, pass the same `--release` and `--namespace` on every helper invocation. The three default Secrets are `pilot-pg` for the database server, `pilot-runtime` for the daemon and `pilot-tls` for the proxy. The helper creates the Secrets outside Helm and saves two nonsecret values files. It installs PostgreSQL with the application stopped, initializes through a loopback port forward using verified database TLS, then upgrades the release to start the application.

- Protect the entire directory. It contains database passwords, private keys and the one-time output `owner.json`. Read `credential.Token` privately and provision the required sessions before the initial 24-hour session expires. Never paste credentials into chat or logs.
- Follow [access verification](helm/README.md#verify-access). The generated service CA is `$private/service/ca.crt`. The inspector is at `https://pilot-comitia.coordination.svc/ui/` from an authorized client. A browser needs a route to that name and trust in the service CA.
- Pilot leaf certificates expire after 89 days. Rotate them earlier with new Secret names, updating both values files. For the database, replace the server certificate and the runtime trust bundle together during maintenance. Retain the database identity and passwords. The helper does not run a certificate renewal controller.

## Install with Terraform

Use this **instead of the Helm install command** when Terraform will own the release. Set the same shell variables as above and use the same kubeconfig for kubectl and Terraform. The helper's `prepare` action needs no Helm CLI. Review the [state and backend guidance](terraform/README.md#prepare-once) before initialization.

```sh
umask 077
python3 deploy/rust/quickstart.py prepare --context "$context" --directory "$private" --image "$image"

export TF_VAR_context="$context"
export TF_VAR_values_file="$private/paused.yaml"
terraform -chdir=deploy/rust/terraform init -lockfile=readonly
terraform -chdir=deploy/rust/terraform apply

python3 deploy/rust/quickstart.py initialize --context "$context" --directory "$private"
export TF_VAR_values_file="$private/values.yaml"
terraform -chdir=deploy/rust/terraform apply
```

Review each plan. Keep `TF_VAR_values_file` set to the active file for subsequent plans. Terraform manages the workload. Credentials, keys and the owner response stay outside its inputs and state.

## How the database is isolated

The application connects to `pilot-pg.coordination.svc:5432` with verified TLS and the restricted runtime role. The database policy allows ingress from the matching application pods and denies egress. PostgreSQL accepts the migrator only via loopback over TLS. Administration uses local peer authentication inside the database pod. Treat permission to execute commands in that pod as database administrator access.

The chart uses the PostgreSQL 17 Alpine image with UID 70. Keep the same data layout and user when mirroring the image. A custom `postgresql.serverSecret` must provide `password`, `tls.crt` and `tls.key`. Preserve the database certificate names for the Service and IP `127.0.0.1` for the operator tunnel.

## Upgrade and recover

1. Stop other writers. Apply the current values with `maintenance: true`. The helper creates `paused.yaml` for this step. Keep it synchronized with later changes to `values.yaml`. Only the application scales down. Wait for its pods to exit.
2. Take a protected PostgreSQL backup and [verify a restore](../../docs/backup-restore.md) in isolation. For the default release a logical backup can be taken from the database pod.

   ```sh
   umask 077
   kubectl --context "$context" -n coordination exec pilot-pg-0 -- pg_dump -U postgres -d comitia -Fc > "$private/backup-$(date -u +%Y%m%dT%H%M%SZ).dump"
   ```

3. Run `python3 deploy/rust/quickstart.py migrate --context "$context" --directory "$private" --binary /secure/new/comitia-rs`. This checks the recorded target and database identifier, applies numbered migrations, refreshes grants and checks the runtime role. Keep the matching new digest in both files. Use the same release manager to apply `values.yaml` and verify authenticated access. Helm rollback cannot undo DDL. Plan PostgreSQL major upgrades as separate data migrations.
4. Uninstalling the release leaves the claim and helper-created Secrets in the namespace. Reinstall with the original release name, namespace and active values to reuse them. Deleting the namespace or claim can destroy the data. A retained claim is not a backup.

If setup stops partway through, keep the directory and inspect the release, Secrets and claim before retrying. Fresh setup refuses existing credentials or volumes. With an initialized database, reuse `values.yaml`. If only the paused deployment exists, finish `initialize` before activating. Preserve any owner response, even on failure. Never regenerate credentials against a retained database. Moving to an external server requires a verified restore and a new connection configuration. Changing the chart mode alone does not move data.
