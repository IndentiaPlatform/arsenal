{{- define "arsenal.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "arsenal.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name (include "arsenal.name" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "arsenal.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
app.kubernetes.io/name: {{ include "arsenal.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end -}}

{{- define "arsenal.selectorLabels" -}}
app.kubernetes.io/name: {{ include "arsenal.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "arsenal.backendImage" -}}
{{- printf "%s:%s" .Values.images.backend.repository (default "latest" .Values.images.backend.tag) -}}
{{- end -}}

{{- define "arsenal.webImage" -}}
{{- printf "%s:%s" .Values.images.web.repository (default "latest" .Values.images.web.tag) -}}
{{- end -}}

{{- define "arsenal.workerImage" -}}
{{- printf "%s:%s" .Values.images.worker.repository (default "latest" .Values.images.worker.tag) -}}
{{- end -}}

{{- define "arsenal.externalUrl" -}}
{{- if .Values.arsenal.externalUrl -}}
{{- .Values.arsenal.externalUrl -}}
{{- else if and .Values.ingress.enabled .Values.ingress.tls.enabled -}}
{{- printf "https://%s" .Values.ingress.host -}}
{{- end -}}
{{- end -}}

{{- define "arsenal.dbUrl" -}}
{{- if .Values.database.embedded.enabled -}}
http://127.0.0.1:7001
{{- else -}}
{{- required "database.url is required unless database.embedded.enabled is true" .Values.database.url -}}
{{- end -}}
{{- end -}}

{{- define "arsenal.databaseEnv" -}}
- name: ARSENAL_TENANT
  value: {{ .Values.database.tenant | quote }}
- name: INDENTIADB_URL
  value: {{ include "arsenal.dbUrl" . | quote }}
{{- if not .Values.database.embedded.enabled }}
- name: INDENTIADB_TOKEN
  valueFrom:
    secretKeyRef:
      name: {{ required "database.tokenSecret.name is required for an external IndentiaDB" .Values.database.tokenSecret.name | quote }}
      key: {{ .Values.database.tokenSecret.key | quote }}
{{- end }}
{{- end -}}

{{- define "arsenal.nativeEnv" -}}
- name: ARSENAL_BLOB_ROOT
  value: /data/modelhub
{{- with .Values.native.catalog }}
- name: ARSENAL_CATALOG
  value: {{ . | quote }}
{{- end }}
{{- end -}}

{{- define "arsenal.customEnv" -}}
{{- $component := .component -}}
{{- $managed := .managed -}}
{{- $secretEnv := .secretEnv -}}
{{- range $name, $value := .extraEnv }}
{{- if or (has $name $managed) (hasKey $secretEnv $name) }}
{{- fail (printf "%s.extraEnv.%s is managed by the chart or also listed under secretEnv" $component $name) }}
{{- end }}
- name: {{ $name }}
  value: {{ $value | toString | quote }}
{{- end }}
{{- range $name, $reference := $secretEnv }}
{{- if has $name $managed }}
{{- fail (printf "%s.secretEnv.%s is managed by the chart" $component $name) }}
{{- end }}
- name: {{ $name }}
  valueFrom:
    secretKeyRef:
      name: {{ required (printf "secretEnv.%s.name is required" $name) $reference.name | quote }}
      key: {{ required (printf "secretEnv.%s.key is required" $name) $reference.key | quote }}
{{- end }}
{{- end -}}

{{- define "arsenal.containerSecurityContext" -}}
runAsNonRoot: true
{{- if not .Values.openshift }}
runAsUser: 1001
{{- end }}
allowPrivilegeEscalation: false
capabilities:
  drop: ["ALL"]
{{- end -}}
