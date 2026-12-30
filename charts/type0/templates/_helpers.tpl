{{- define "type0.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "type0.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name (include "type0.name" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "type0.labels" -}}
app.kubernetes.io/name: {{ include "type0.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{- define "type0.selectorLabels" -}}
app.kubernetes.io/name: {{ include "type0.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{/* The TYPE0_DATABASE_URL: external Postgres if set, else SQLite on the PVC. */}}
{{- define "type0.databaseUrl" -}}
{{- if .Values.externalDatabase.url -}}
{{- .Values.externalDatabase.url -}}
{{- else -}}
{{- printf "sqlite://%s/type0.db" .Values.persistence.mountPath -}}
{{- end -}}
{{- end -}}

{{/* Whether anything needs to live in the Secret. */}}
{{- define "type0.hasSecret" -}}
{{- if or .Values.auth.apiToken .Values.externalDatabase.url .Values.secretEnv -}}true{{- end -}}
{{- end -}}
