variable "context" {
  description = "Explicit Kubernetes context in the operator's kubeconfig."
  type        = string
  nullable    = false

  validation {
    condition     = length(trimspace(var.context)) > 0
    error_message = "Choose a Kubernetes context explicitly."
  }
}

variable "kubeconfig" {
  description = "Local kubeconfig path, never its contents."
  type        = string
  default     = "~/.kube/config"
  nullable    = false

  validation {
    condition     = length(trimspace(var.kubeconfig)) > 0
    error_message = "Specify the path to a kubeconfig file."
  }
}

variable "namespace" {
  description = "Existing namespace containing the runtime and TLS Secrets."
  type        = string
  default     = "coordination"
  nullable    = false

  validation {
    condition     = can(regex("^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$", var.namespace))
    error_message = "Use a valid Kubernetes namespace of at most 63 characters."
  }
}

variable "release" {
  description = "Helm release name. Also determines the Service DNS name and allowed client label."
  type        = string
  default     = "pilot"
  nullable    = false

  validation {
    condition     = can(regex("^[a-z]([a-z0-9-]{0,51}[a-z0-9])?$", var.release))
    error_message = "Use 1–53 lowercase letters, digits or hyphens, beginning with a letter and ending with a letter or digit."
  }
}

variable "values_file" {
  description = "Path to a nonsecret YAML mapping relative to this directory or absolute."
  type        = string
  default     = "pilot.yaml"
  nullable    = false
}
