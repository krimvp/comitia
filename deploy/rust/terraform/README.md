# Deploy Comitia with Terraform

Terraform manages one private [Helm release](../helm/README.md) on an existing
cluster. This guide uses your PostgreSQL server. To include a database, use
[the pilot instructions](../quickstart.md#install-with-terraform).

## Prepare once

- Use Terraform 1.7+ and kubectl. Terraform installs the locked Helm provider.
  You can run this path without the Helm CLI.
- [Prepare the namespace, database, image and Secrets](../helm/README.md#prepare-a-release).
  Use a dedicated test database while Comitia is in alpha.
- Give each cluster and release its own state. For shared use, configure
  an encrypted remote backend with locking and restricted access before
  initialization. Otherwise Terraform writes local state.

Keep state, plans and kubeconfig private. Values and variables may contain
Secret names. Keep credentials, keys, URLs with passwords and policy files
out of both.

From the repository root, copy [the example](../pilot.example.yaml) or use
your existing Helm values. Keep the sibling chart in place.

```sh
cd deploy/rust/terraform
umask 077
cp ../pilot.example.yaml pilot.yaml
kubectl config get-contexts
```

Set the image digest and allowed database addresses in `pilot.yaml`. For
[private ingress](../helm/README.md#private-ingress), extra replicas,
identity provider access or custom resource limits, adapt the
[enterprise example](tests/enterprise.yaml). Replace all test values.
Install the controller and CRDs before applying an ingress plan.

| Variable | Default |
| --- | --- |
| `TF_VAR_context` | Choose the cluster context explicitly |
| `TF_VAR_kubeconfig` | `~/.kube/config`. Use the same file with kubectl. |
| `TF_VAR_namespace` | `coordination` |
| `TF_VAR_release` | `pilot` |
| `TF_VAR_values_file` | `pilot.yaml` |

## Plan and install

Select the context and check both Secrets. The default Service certificate
must cover `pilot-comitia.coordination.svc`.

```sh
export TF_VAR_context='your-reviewed-context'
kubectl --context "$TF_VAR_context" -n coordination get secret comitia-runtime comitia-tls -o name
```

```sh
terraform init -lockfile=readonly
terraform validate
terraform plan -out=install.tfplan
```

Expect one new release. Check the cluster, namespace, image digest and allowed
addresses. Terraform renders the chart and tracks the manifest digest so
template changes appear in the plan.

```sh
terraform apply install.tfplan
terraform output
terraform plan -detailed-exitcode
```

The last command should exit with code 0. Use the printed client label and
URLs to [verify access](../helm/README.md#verify-access). The optional
`ingress_inspector_url` points to the gateway. `inspector_url` always points to
the internal Service.

## Upgrade or remove

Make all changes through Terraform. Review a new plan each time.

- **Rotate a Secret.** Create the replacement under a new name. Update the
  values and apply. If the Secret name stays the same, update
  `secretRevision` to trigger new pods or configure [automatic reloads](../helm/README.md#supply-credentials).
- **Change the schema.** Apply `maintenance: true` first. Wait for the
  application pods to exit. Follow [the upgrade steps](../helm/README.md#upgrade-and-recover).
  After verification, update the image digest, remove maintenance mode and
  apply again. A release rollback cannot undo a database change.
- **Remove the release.** Stop writers and keep a tested backup. Review
  `terraform plan -destroy -out=remove.tfplan` before running
  `terraform apply remove.tfplan`. The external database, namespace, Secrets
  and registry images remain.

## Check the configuration without a cluster

After initialization, run `terraform fmt -check -recursive`, `terraform validate`
and `terraform test`. The tests render the chart and simulate the release.
