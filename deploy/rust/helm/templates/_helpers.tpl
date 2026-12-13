{{- define "comitia.name" -}}
{{ printf "%s-comitia" .Release.Name }}
{{- end -}}

{{- define "comitia.labels" -}}
app.kubernetes.io/name: comitia
app.kubernetes.io/instance: {{ .Release.Name | quote }}
{{- end -}}

{{- define "comitia.security" -}}
allowPrivilegeEscalation: false
readOnlyRootFilesystem: true
capabilities:
  drop: ["ALL"]
{{- end -}}

{{- define "comitia.pgLabels" -}}
app.kubernetes.io/name: comitia-postgresql
app.kubernetes.io/instance: {{ .Release.Name | quote }}
{{- end -}}

{{- define "comitia.pgSecret" -}}
{{ default (printf "%s-pg" .Release.Name) .Values.postgresql.serverSecret }}
{{- end -}}

{{- define "comitia.validate" -}}
{{- if not (regexMatch "^[a-z][a-z0-9-]*$" .Release.Name) }}
{{- fail "use a release name beginning with a letter and without dots for the ClusterIP Service" }}
{{- end }}
{{- range $ref := list .Values.image .Values.proxyImage }}
{{- if not (regexMatch "^[a-zA-Z0-9._:/-]+@sha256:[a-f0-9]{64}$" $ref) }}
{{- fail "image and proxyImage must be immutable repository@sha256 references" }}
{{- end }}
{{- end }}
{{- if .Values.backup.enabled }}
{{- $job := .Values.backup }}
{{- if or (not $job.secret) (not $job.claim) }}
{{- fail "backup requires an existing credential Secret and dedicated PVC" }}
{{- end }}
{{- if and .Values.postgresql.enabled (or $job.host (ne $job.database "comitia")) }}
{{- fail "bundled backup uses the database Service and database comitia" }}
{{- end }}
{{- if and (not .Values.postgresql.enabled) (not $job.host) }}
{{- fail "backup.host is required for external PostgreSQL" }}
{{- end }}
{{- if has $job.secret (list .Values.runtimeSecret .Values.tlsSecret (include "comitia.pgSecret" .) .Values.ingress.tlsSecret .Values.ingress.serviceCASecret) }}
{{- fail "backup must use a separate Secret" }}
{{- end }}
{{- if eq $job.claim (printf "data-%s-pg-0" .Release.Name) }}
{{- fail "never back up to the database claim" }}
{{- end }}
{{- end }}
{{- if and .Values.identityCIDRs (not .Values.identityPolicy) }}
{{- fail "identityCIDRs requires identityPolicy=true" }}
{{- end }}
{{- if .Values.ingress.enabled }}
{{- $edge := .Values.ingress }}
{{- if or (not $edge.host) (not $edge.className) (not $edge.controllerNamespace) (not $edge.controllerPodLabels) (not $edge.tlsSecret) (not $edge.serviceCASecret) }}
{{- fail "ingress requires host, className, controllerNamespace, controllerPodLabels, tlsSecret and serviceCASecret" }}
{{- end }}
{{- $secrets := list .Values.runtimeSecret .Values.tlsSecret $edge.tlsSecret $edge.serviceCASecret }}
{{- if .Values.postgresql.enabled }}
{{- $secrets = append $secrets (include "comitia.pgSecret" .) }}
{{- end }}
{{- if ne (len $secrets) (len (uniq $secrets)) }}
{{- fail "Ingress credentials and CA must be separate from each other and all other Secrets" }}
{{- end }}
{{- end }}
{{- if .Values.postgresql.enabled }}
{{- if ne (int .Values.replicaCount) 1 }}
{{- fail "multiple application replicas require external PostgreSQL" }}
{{- end }}
{{- if or .Values.databaseCIDRs (ne (int .Values.databasePort) 5432) (not .Values.databaseCA) }}
{{- fail "bundled PostgreSQL requires databaseCA=true, databasePort=5432 and no databaseCIDRs" }}
{{- end }}
{{- if has (include "comitia.pgSecret" .) (list .Values.runtimeSecret .Values.tlsSecret) }}
{{- fail "the database server needs a separate Secret" }}
{{- end }}
{{- else if or (not .Values.databaseCIDRs) (not (kindIs "slice" .Values.databaseCIDRs)) }}
{{- fail "databaseCIDRs must list the PostgreSQL destination ranges" }}
{{- end }}
{{- if or .Values.collectorHost .Values.collectorCIDRs }}
{{- if or (not .Values.collectorCIDRs) (not (kindIs "slice" .Values.collectorCIDRs)) (not (regexMatch "^[a-zA-Z0-9]([a-zA-Z0-9.-]*[a-zA-Z0-9])?$" .Values.collectorHost)) }}
{{- fail "provide both a collector hostname without credentials or URL syntax and collectorCIDRs" }}
{{- end }}
{{- end }}
{{- range concat .Values.databaseCIDRs .Values.collectorCIDRs .Values.identityCIDRs .Values.networkPolicy.dnsCIDRs }}
{{- if not (regexMatch "^[a-fA-F0-9.:]+/[1-9][0-9]{0,2}$" .) }}
{{- fail "provide specific egress CIDRs, excluding default routes" }}
{{- end }}
{{- if contains ":" . }}
{{- /* A compressed IPv6 address must elide at least one of its eight groups. */}}
{{- $parts := splitList "::" (first (splitList "/" .)) }}
{{- $count := 0 }}
{{- range $parts }}
{{- if . }}
{{- if not (regexMatch "^[a-fA-F0-9]{1,4}(:[a-fA-F0-9]{1,4})*$" .) }}
{{- fail "invalid IPv6 egress address" }}
{{- end }}
{{- $count = add $count (len (splitList ":" .)) }}
{{- end }}
{{- end }}
{{- if not (or (and (eq (len $parts) 1) (eq $count 8)) (and (eq (len $parts) 2) (lt $count 8))) }}
{{- fail "invalid IPv6 egress compression" }}
{{- end }}
{{- end }}
{{- end }}
{{- range list .Values.databasePort .Values.collectorPort .Values.identityPort }}
{{- if or (not (regexMatch "^[1-9][0-9]{0,4}$" (toString .))) (gt (int .) 65535) }}
{{- fail "invalid destination port" }}
{{- end }}
{{- end }}
{{- if eq .Values.runtimeSecret .Values.tlsSecret }}
{{- fail "runtimeSecret and tlsSecret must be distinct" }}
{{- end }}
{{- end -}}

{{/* Keep the base config directly usable by the standalone proxy rehearsal. */}}
{{- define "comitia.proxyConfig" -}}
{{- $limits := .Values.proxyLimits -}}
{{- $config := .Files.Get "files/nginx.conf" -}}
{{- $config = $config | replace "limit_conn clients 16;" (printf "limit_conn clients %d;" (int $limits.concurrentRequests)) -}}
{{- $config = $config | replace "rate=30r/s;" (printf "rate=%dr/s;" (int $limits.requestsPerSecond)) -}}
{{- $config | replace "burst=60 " (printf "burst=%d " (int $limits.burst)) -}}
{{- end -}}

{{- define "comitia.storageEgress" -}}
- to:
    {{- if .Values.networkPolicy.dnsCIDRs }}
    {{- range .Values.networkPolicy.dnsCIDRs }}
    - ipBlock:
        cidr: {{ . | quote }}
    {{- end }}
    {{- else }}
    - namespaceSelector:
        matchLabels:
          kubernetes.io/metadata.name: {{ .Values.networkPolicy.dnsNamespace | quote }}
      podSelector:
        matchLabels: {{ .Values.networkPolicy.dnsPodLabels | toJson }}
    {{- end }}
  ports:
    - {protocol: UDP, port: 53}
    - {protocol: TCP, port: 53}
- to:
    {{- if .Values.postgresql.enabled }}
    - podSelector:
        matchLabels:
          {{- include "comitia.pgLabels" . | nindent 10 }}
    {{- else }}
    {{- range .Values.databaseCIDRs }}
    - ipBlock:
        cidr: {{ . | quote }}
    {{- end }}
    {{- end }}
  ports:
    - {protocol: TCP, port: {{ int .Values.databasePort }}}
{{- end -}}

{{- define "comitia.backupLabels" -}}
app.kubernetes.io/name: comitia-backup
app.kubernetes.io/instance: {{ .Release.Name | quote }}
{{- end -}}
