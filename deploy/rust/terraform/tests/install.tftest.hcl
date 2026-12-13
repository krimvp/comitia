# Render the real chart locally. Never contact Kubernetes, even with credentials.
provider "helm" {}

override_resource {
  target = helm_release.comitia
}

variables {
  context     = "offline"
  namespace   = "coordination"
  release     = "pilot"
  values_file = "tests/valid.yaml"
}

run "default_install" {
  command = plan
  assert {
    condition     = output.inspector_url == "https://pilot-comitia.coordination.svc/ui/" && output.client_label == "comitia-access=pilot"
    error_message = "The URLs and client label must agree with the Service and NetworkPolicy."
  }
  assert {
    condition     = strcontains(data.helm_template.comitia.manifest, "replicas: 1") && strcontains(data.helm_template.comitia.manifest, "192.0.2.17/32")
    error_message = "Render the local chart with the supplied PostgreSQL allowlist."
  }
  assert {
    condition     = helm_release.comitia.atomic && helm_release.comitia.wait && !helm_release.comitia.create_namespace && helm_release.comitia.description == "Comitia manifest ${sha256(data.helm_template.comitia.manifest)}"
    error_message = "Install atomically in the prepared namespace and track template changes."
  }
}

run "invalid_target" {
  command = plan
  variables {
    context   = ""
    namespace = "wrong.namespace"
    release   = "9invalid"
  }
  expect_failures = [var.context, var.namespace, var.release]
}

run "unexpected_values" {
  command = plan
  variables {
    values_file = "../helm/Chart.yaml"
  }
  expect_failures = [data.helm_template.comitia]
}

run "maintenance" {
  command = plan
  variables {
    namespace   = "staging"
    release     = "review"
    values_file = "tests/maintenance.yaml"
  }
  assert {
    condition     = output.readiness_url == "https://review-comitia.staging.svc/readyz" && output.client_label == "comitia-access=review"
    error_message = "Use the custom namespace and release in the access instructions."
  }
  assert {
    condition = alltrue([
      for item in ["replicas: 0", "registry-read", "/runtime/ca.crt", "/runtime/identity.toml", "https://otel.example.org:4318"] :
      strcontains(data.helm_template.comitia.manifest, item)
    ])
    error_message = "The maintenance plan must stop the workload while preserving the operator settings."
  }
}

run "bundled_database" {
  command = plan
  variables {
    values_file = "tests/bundled.yaml"
  }
  assert {
    condition = alltrue([
      for item in ["kind: StatefulSet", "volumeClaimTemplates:", "pilot-pg", "hostssl comitia"] :
      strcontains(data.helm_template.comitia.manifest, item)
    ]) && !strcontains(data.helm_template.comitia.manifest, "ipBlock:")
    error_message = "The internal PostgreSQL path needs a private persistent database and pod selectors."
  }
}

run "enterprise" {
  command = plan
  variables {
    values_file = "tests/enterprise.yaml"
  }
  assert {
    condition = alltrue([
      for item in ["kind: Ingress", "kind: ServersTransport", "kind: PodDisruptionBudget",
        "kind: CronJob", "encrypted-backups", "PGSSLMODE", "pg.example.org",
        "replicas: 3", "podAntiAffinity:", "maxUnavailable: 0", "maxSurge: 1", "192.0.2.25/32",
        "192.0.2.53/32", "pilot-comitia.coordination.svc", "comitia-service-ca", "rotation-2",
        "requests burst=200", "traefik-internal", "secret.reloader.stakater.com/reload"
      ] : strcontains(data.helm_template.comitia.manifest, item)
    ])
    error_message = "The enterprise plan must preserve private ingress, upstream TLS, network controls, rotation and rolling capacity."
  }
  assert {
    condition     = output.ingress_inspector_url == "https://comitia.example.org/ui/" && output.inspector_url == "https://pilot-comitia.coordination.svc/ui/"
    error_message = "Print both the private entry point and the service URL."
  }
}
