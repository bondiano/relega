{{- define "relega.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "relega.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- $name := default .Chart.Name .Values.nameOverride -}}
{{- if contains $name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "relega.headlessServiceName" -}}
{{- printf "%s-headless" (include "relega.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "relega.inspectServiceName" -}}
{{- printf "%s-inspect" (include "relega.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "relega.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- default (include "relega.fullname" .) .Values.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.serviceAccount.name -}}
{{- end -}}
{{- end -}}

{{- define "relega.tlsServerDnsTemplate" -}}
{{- if .Values.cluster.mtls.serverDnsTemplate -}}
{{- .Values.cluster.mtls.serverDnsTemplate -}}
{{- else if eq .Values.cluster.mtls.mode "csi" -}}
{{- printf "%s-{pod_ordinal}.%s.relega" (include "relega.fullname" .) .Values.cluster.clusterId -}}
{{- else -}}
{{- printf "relega-node-{node_id}.%s.relega" .Values.cluster.clusterId -}}
{{- end -}}
{{- end -}}

{{- define "relega.labels" -}}
app.kubernetes.io/name: {{ include "relega.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end -}}

{{- define "relega.selectorLabels" -}}
app.kubernetes.io/name: {{ include "relega.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "relega.clusterSeeds" -}}
{{- $fullname := include "relega.fullname" . -}}
{{- $headless := include "relega.headlessServiceName" . -}}
{{- $ns := .Release.Namespace -}}
{{- $port := .Values.service.clusterPort -}}
{{- $count := int .Values.replicaCount -}}
{{- range $i := until $count -}}
{{- if $i }},{{ end -}}
{{ add $i 1 }}={{ $fullname }}-{{ $i }}.{{ $headless }}.{{ $ns }}.svc.cluster.local:{{ $port }}
{{- end -}}
{{- end -}}
