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
{{- if .Values.postgresql.enabled }}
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
{{- range concat .Values.databaseCIDRs .Values.collectorCIDRs }}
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
{{- range list .Values.databasePort .Values.collectorPort }}
{{- if or (not (regexMatch "^[1-9][0-9]{0,4}$" (toString .))) (gt (int .) 65535) }}
{{- fail "invalid destination port" }}
{{- end }}
{{- end }}
{{- if eq .Values.runtimeSecret .Values.tlsSecret }}
{{- fail "runtimeSecret and tlsSecret must be distinct" }}
{{- end }}
{{- end -}}
