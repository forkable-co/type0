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

{{- define "type0.postgresName" -}}
{{- printf "%s-postgresql" (include "type0.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{/* TYPE0_DATABASE_URL: the bundled Postgres, else the external one. */}}
{{- define "type0.databaseUrl" -}}
{{- if .Values.postgresql.enabled -}}
{{- $pw := required "postgresql.password is required when postgresql.enabled" .Values.postgresql.password -}}
{{- printf "postgres://%s:%s@%s:5432/%s" .Values.postgresql.user $pw (include "type0.postgresName" .) .Values.postgresql.database -}}
{{- else -}}
{{- required "externalDatabase.url is required when postgresql.enabled is false" .Values.externalDatabase.url -}}
{{- end -}}
{{- end -}}
