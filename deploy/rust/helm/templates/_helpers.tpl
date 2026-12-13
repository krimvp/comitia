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
{{- range .Values.databaseCIDRs }}
{{- if not (regexMatch "^[a-fA-F0-9.:]+/[1-9][0-9]{0,2}$" .) }}
{{- fail "provide specific PostgreSQL CIDRs; the default route is forbidden" }}
{{- end }}
{{- end }}
{{- if or (lt (int .Values.databasePort) 1) (gt (int .Values.databasePort) 65535) }}
{{- fail "invalid PostgreSQL port" }}
{{- end }}
{{- if eq .Values.runtimeSecret .Values.tlsSecret }}
{{- fail "runtimeSecret and tlsSecret must be distinct" }}
{{- end }}
{{- end -}}
