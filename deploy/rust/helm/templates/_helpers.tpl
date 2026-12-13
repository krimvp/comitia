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

{{- define "comitia.validate" -}}
{{- range $ref := list .Values.image .Values.proxyImage }}
{{- if not (regexMatch "^[a-zA-Z0-9._:/-]+@sha256:[a-f0-9]{64}$" $ref) }}
{{- fail "image and proxyImage must be immutable repository@sha256 references" }}
{{- end }}
{{- end }}
{{- if or (not .Values.databaseCIDRs) (not (kindIs "slice" .Values.databaseCIDRs)) }}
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
