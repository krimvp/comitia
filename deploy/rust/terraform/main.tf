provider "helm" {
  kubernetes = {
    config_path    = pathexpand(var.kubeconfig)
    config_context = var.context
  }
}

locals {
  chart   = "${path.module}/../helm"
  version = yamldecode(file("${local.chart}/Chart.yaml")).version
  # Parse once so comments and formatting never enter the release or state.
  allowed_keys = keys(jsondecode(file("${local.chart}/values.schema.json")).properties)
  config       = yamldecode(file(pathexpand(var.values_file)))
  values       = [jsonencode(local.config)]
  url          = "https://${var.release}-comitia.${var.namespace}.svc"
}

# Render at plan time. Share the chart's schema and template validation with
# Helm CLI installs, and include local template changes in the upgrade diff.
data "helm_template" "comitia" {
  # Offline template defaults to Kubernetes 1.20. Exercise our minimum here.
  kube_version = "1.25.0"
  name         = var.release
  namespace    = var.namespace
  chart        = local.chart
  version      = local.version
  values       = local.values

  lifecycle {
    precondition {
      condition = try(
        length(setsubtract(keys(local.config), local.allowed_keys)) == 0,
        false
      )
      error_message = "Use a mapping of documented chart settings. Supply existing Secret names only."
    }
  }
}

resource "helm_release" "comitia" {
  name             = var.release
  namespace        = var.namespace
  chart            = local.chart
  version          = local.version
  description      = "Comitia manifest ${sha256(data.helm_template.comitia.manifest)}"
  values           = local.values
  create_namespace = false
  atomic           = true
  cleanup_on_fail  = true
  wait             = true
  timeout          = 600
  max_history      = 10
  reset_values     = true
}

output "inspector_url" {
  value = "${local.url}/ui/"
}

output "readiness_url" {
  value = "${local.url}/readyz"
}

output "client_label" {
  value = "comitia-access=${var.release}"
}

output "deployment" {
  value = "${var.release}-comitia"
}

output "ingress_inspector_url" {
  description = "Private entry point when the chart configures the ingress."
  value       = try(local.config.ingress.enabled, false) ? "https://${local.config.ingress.host}/ui/" : null
}
