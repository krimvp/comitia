# Deploy Comitia with Terraform

This root configuration manages one [Helm release](../helm/README.md) on an existing Kubernetes cluster. The default release is `pilot` in `coordination`. The Service is private. The Rust application is still in alpha, so use a dedicated test database until the [cutover criteria](../../../docs/rust-migration.md) pass.

This guide uses external PostgreSQL. For a database in the release, follow [the bundled setup](../quickstart.md#install-with-terraform).

## Prepare once

1. Install Terraform 1.7+ and kubectl. Terraform uses the locked HashiCorp Helm provider. The Helm CLI is optional for this path.
2. [Prepare a release](../helm/README.md#prepare-a-release). You need an existing namespace, a verified image digest, a migrated PostgreSQL database and runtime and TLS Secrets. The certificate must cover `pilot-comitia.coordination.svc` for the defaults. The chart supports private registries through `imagePullSecrets`.
3. Use a separate state per cluster and release. For shared use, configure an encrypted remote backend with locking and restricted access before initialization. With no backend configured Terraform writes local state. Keep plans, state and kubeconfig private. Never put tokens, keys, connection strings or policy files in values or Terraform variables.
4. From the repository root, copy the example and edit the image reference and database allowlist. You can reuse an existing nonsecret Helm values file. Keep the checkout intact because Terraform loads the sibling chart.

```sh
cd deploy/rust/terraform
umask 077
cp ../pilot.example.yaml pilot.yaml
kubectl config get-contexts
```

## Plan and install

Select the intended context explicitly. By default Terraform reads `~/.kube/config`. To use another file, set `TF_VAR_kubeconfig` to its absolute path and use that file with kubectl too. The optional variables `release`, `namespace` and `values_file` accept overrides through `TF_VAR_release`, `TF_VAR_namespace` and `TF_VAR_values_file`.

```sh
export TF_VAR_context='your-reviewed-context'
kubectl --context "$TF_VAR_context" -n coordination get secret comitia-runtime comitia-tls -o name
terraform init -lockfile=readonly
terraform validate
terraform plan -out=install.tfplan
```

Check the target context and namespace, release, image digest and allowed destinations. For a fresh install expect one new Helm release. Apply only the reviewed plan.

```sh
terraform apply install.tfplan
terraform output
terraform plan -detailed-exitcode
```

The second plan should exit with code 0. Use the printed client label and private URLs for [verification](../helm/README.md#verify-access). Terraform renders the chart during planning. The rendered manifest digest in the release description tracks template changes even if the image and values stay the same.

## Upgrade or remove

Use Terraform for every change to this release. Avoid a concurrent Helm CLI upgrade. To rotate a Secret, provision a new name, change the name in `pilot.yaml`, then repeat plan and apply with a fresh plan.

For database work, add `maintenance: true` to the current values and apply first. Confirm the pods have exited. Follow [upgrade and recovery](../helm/README.md#upgrade-and-recover), updating the image digest and removing the maintenance setting in a second apply after verification. Atomic rollback only covers Helm resources. It cannot undo database changes.

For removal, stop writers and retain a tested backup. Review `terraform plan -destroy -out=remove.tfplan` before applying it with `terraform apply remove.tfplan`. This removes the release. The namespace, database, Secrets and registry images are managed separately.

## Check the configuration without a cluster

After initialization, run `terraform fmt -check -recursive`, `terraform validate` and `terraform test`. The tests render the real chart and substitute the release resource during planning.
