//! Opt-in [`relega_inspect::ChannelsInspectBackend`] and
//! [`relega_inspect::SupportDeliveryInspectBackend`] adapters (`feature = "inspect"`),
//! keeping `relega-inspect` completely decoupled from `relega-omni`.

use std::collections::BTreeMap;
use std::sync::Arc;

use relega_inspect::wire::{
    ActionResultResponse, ActiveStreamWire, CaseDeliveryActionWire, CaseDeliveryMetricsWire,
    CaseDeliveryRetryRequestWire, CaseDeliveryRowWire, CaseDeliverySnapshotWire,
    ChannelsSnapshotWire, LinkedAccountWire, OmniChannelWire,
};
use relega_inspect::{ChannelsInspectBackend, InspectFuture, SupportDeliveryInspectBackend};
use relega_storage::{DurableEffectId, DurableHost as _, EffectStatus, KeyValueStore};

use crate::channel::{BindingVisibility, OmniKey, ParticipantRole};
use crate::runtime::{OmniActor, OmniRuntime};
use crate::support::{
    DeliveryJob, ReconcileDeliveryAction, SupportCaseHost, SupportDeliveryWorker,
};

/// Adapter exposing a live [`OmniRuntime`] to [`relega_inspect::InspectHost::with_channels`].
pub struct OmniChannelsInspectAdapter<A, S> {
    runtime: Arc<OmniRuntime<A, S>>,
}

impl<A, S> OmniChannelsInspectAdapter<A, S> {
    /// Wrap an [`OmniRuntime`] as a type-erased [`ChannelsInspectBackend`].
    #[must_use]
    pub const fn new(runtime: Arc<OmniRuntime<A, S>>) -> Self {
        Self { runtime }
    }
}

impl<A, S> ChannelsInspectBackend for OmniChannelsInspectAdapter<A, S>
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    fn snapshot(&self) -> InspectFuture<'_, ChannelsSnapshotWire> {
        let snap = self.runtime.channels_snapshot();
        let channels = snap
            .channels
            .into_iter()
            .map(|ch| {
                let status = if ch.errors_total > 0 {
                    "degraded"
                } else if ch.turns_total > 0 || ch.pushes_total > 0 {
                    "healthy"
                } else {
                    "idle"
                };
                OmniChannelWire {
                    channel: ch.channel,
                    status: status.to_owned(),
                    turns_total: ch.turns_total,
                    errors_total: ch.errors_total,
                    pushes_total: ch.pushes_total,
                    stream_frames_total: ch.stream_frames_total,
                    lag_ms: 0,
                    rate_limit_hits: 0,
                    last_activity_ms: ch.last_activity_ms,
                }
            })
            .collect();
        let streams = snap
            .streams
            .into_iter()
            .map(|st| ActiveStreamWire {
                stream_id: st.stream_id,
                key: st.key,
                channel: st.channel,
                last_chunk_seq: st.last_chunk_seq,
                finalized: st.finalized,
                cancelled: st.cancelled,
            })
            .collect();
        let linked_accounts = snap
            .linked_accounts
            .into_iter()
            .map(|link| LinkedAccountWire {
                account_id: link.account_id,
                identities: link.identities,
            })
            .collect();
        Box::pin(async move {
            ChannelsSnapshotWire {
                channels,
                streams,
                linked_accounts,
                durable_enabled: snap.durable_enabled,
                cluster_enabled: snap.cluster_enabled,
            }
        })
    }
}

/// Restart-safe [`SupportDeliveryInspectBackend`] reading directly from [`SupportCaseHost`] and
/// [`SupportDeliveryWorker`] (`DynDurableHost`) so Observer inspects per-case delivery status,
/// hides content disallowed for the viewer's role, exposes strictly PII-free/text-free metrics,
/// and triggers role-scoped retries/reconciliations (`M11`).
#[derive(Clone)]
pub struct OmniSupportInspectAdapter {
    case_host: SupportCaseHost,
    worker: SupportDeliveryWorker,
}

impl OmniSupportInspectAdapter {
    /// Construct a support delivery inspector over `case_host` and `worker`.
    #[must_use]
    pub const fn new(case_host: SupportCaseHost, worker: SupportDeliveryWorker) -> Self {
        Self { case_host, worker }
    }
}

fn parse_viewer_role(raw: &str) -> ParticipantRole {
    match raw.trim().to_ascii_lowercase().as_str() {
        "operator" => ParticipantRole::Operator,
        "engineer" => ParticipantRole::Engineer,
        "system" => ParticipantRole::System,
        _ => ParticipantRole::Client,
    }
}

const fn effect_status_str(status: EffectStatus) -> &'static str {
    match status {
        EffectStatus::Pending => "pending",
        EffectStatus::Claimed => "claimed",
        EffectStatus::Delivered => "delivered",
        EffectStatus::Failed => "failed",
        EffectStatus::Unknown => "unknown",
    }
}

const fn visibility_str(vis: BindingVisibility) -> &'static str {
    match vis {
        BindingVisibility::ExternalClient => "external_client",
        BindingVisibility::InternalStaff => "internal_staff",
    }
}

fn available_actions_for(
    role: ParticipantRole,
    status: EffectStatus,
) -> Vec<CaseDeliveryActionWire> {
    if !matches!(role, ParticipantRole::Operator | ParticipantRole::System) {
        return Vec::new();
    }
    match status {
        EffectStatus::Pending | EffectStatus::Failed => {
            vec![CaseDeliveryActionWire::RetryFailed]
        }
        EffectStatus::Unknown => vec![
            CaseDeliveryActionWire::ReconcileConfirmDelivered,
            CaseDeliveryActionWire::ReconcileRequeue,
            CaseDeliveryActionWire::ReconcileMarkFailed,
        ],
        EffectStatus::Claimed | EffectStatus::Delivered => Vec::new(),
    }
}

fn redact_preview(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= 48 {
        trimmed.to_owned()
    } else {
        let mut s: String = trimmed.chars().take(45).collect();
        s.push_str("...");
        s
    }
}

impl SupportDeliveryInspectBackend for OmniSupportInspectAdapter {
    fn case_snapshot<'a>(
        &'a self,
        org_id: &'a str,
        case_id: &'a str,
        viewer_role: &'a str,
    ) -> InspectFuture<'a, Result<CaseDeliverySnapshotWire, String>> {
        Box::pin(async move {
            let role = parse_viewer_role(viewer_role);
            let case_key = OmniKey::shared_case(org_id, case_id);
            let case = self
                .case_host
                .load_case(&case_key)
                .await
                .map_err(|e| e.to_string())?;
            if !case.is_initialized() {
                return Err(format!("case `{org_id}:{case_id}` not found"));
            }
            let jobs = self
                .case_host
                .outbox_jobs(&case_key)
                .await
                .map_err(|e| e.to_string())?;

            let mut lag_by_binding: BTreeMap<String, u64> = BTreeMap::new();
            let mut metrics = CaseDeliveryMetricsWire {
                total_cases: 1,
                ..CaseDeliveryMetricsWire::default()
            };
            for (rec, job) in &jobs {
                match rec.status {
                    EffectStatus::Pending | EffectStatus::Claimed => {
                        metrics.pending_deliveries += 1;
                        *lag_by_binding.entry(job.binding_id.clone()).or_insert(0) += 1;
                    }
                    EffectStatus::Delivered => metrics.delivered_total += 1,
                    EffectStatus::Failed => {
                        metrics.failed_total += 1;
                        *metrics
                            .per_channel_failed
                            .entry(job.channel.as_str().to_owned())
                            .or_insert(0) += 1;
                    }
                    EffectStatus::Unknown => {
                        metrics.unknown_total += 1;
                        *lag_by_binding.entry(job.binding_id.clone()).or_insert(0) += 1;
                        *metrics
                            .per_channel_failed
                            .entry(job.channel.as_str().to_owned())
                            .or_insert(0) += 1;
                    }
                }
            }
            metrics.max_lag_events = lag_by_binding.values().copied().max().unwrap_or(0);

            let mut rows = Vec::new();
            for (rec, job) in jobs {
                if job.visibility == BindingVisibility::InternalStaff
                    && !role.can_view_internal_notes()
                {
                    // Strictly hide internal-staff deliveries and content from non-staff roles.
                    continue;
                }
                let receipt_id = case
                    .copies
                    .get(&(job.message_id.clone(), job.binding_id.clone()))
                    .and_then(|c| c.remote_message_id.clone());
                let lag_events = lag_by_binding.get(&job.binding_id).copied().unwrap_or(0);
                rows.push(CaseDeliveryRowWire {
                    org_id: job.org_id.to_string(),
                    case_id: job.case_id.clone(),
                    event_seq: rec.id.seq,
                    effect_index: rec.id.index,
                    message_id: job.message_id.clone(),
                    binding_id: job.binding_id.clone(),
                    channel: job.channel.as_str().to_owned(),
                    queue_status: effect_status_str(rec.status).to_owned(),
                    receipt_id,
                    lag_events,
                    attempts: rec.attempts,
                    safe_error: rec.last_error,
                    visibility: visibility_str(job.visibility).to_owned(),
                    available_actions: available_actions_for(role, rec.status),
                    preview_redacted: Some(redact_preview(&job.text)),
                });
            }

            Ok(CaseDeliverySnapshotWire {
                org_id: org_id.to_owned(),
                case_id: case_id.to_owned(),
                viewer_role: viewer_role.to_owned(),
                rows,
                metrics,
            })
        })
    }

    fn metrics(&self) -> InspectFuture<'_, CaseDeliveryMetricsWire> {
        Box::pin(async move {
            let mut agg = CaseDeliveryMetricsWire::default();
            let durable = self.case_host.durable_host();
            let Ok(addrs) = durable.list_actor_addresses("omni:state:org:").await else {
                return agg;
            };
            agg.total_cases = addrs.len();
            for addr in addrs {
                let Ok(records) = durable.outbox_for(&addr).await else {
                    continue;
                };
                let mut lag_by_binding: BTreeMap<String, u64> = BTreeMap::new();
                for rec in records {
                    let Ok(job) = serde_json::from_slice::<DeliveryJob>(&rec.payload) else {
                        continue;
                    };
                    match rec.status {
                        EffectStatus::Pending | EffectStatus::Claimed => {
                            agg.pending_deliveries += 1;
                            *lag_by_binding.entry(job.binding_id).or_insert(0) += 1;
                        }
                        EffectStatus::Delivered => agg.delivered_total += 1,
                        EffectStatus::Failed => {
                            agg.failed_total += 1;
                            *agg.per_channel_failed
                                .entry(job.channel.as_str().to_owned())
                                .or_insert(0) += 1;
                        }
                        EffectStatus::Unknown => {
                            agg.unknown_total += 1;
                            *lag_by_binding.entry(job.binding_id).or_insert(0) += 1;
                            *agg.per_channel_failed
                                .entry(job.channel.as_str().to_owned())
                                .or_insert(0) += 1;
                        }
                    }
                }
                if let Some(max_lag) = lag_by_binding.values().copied().max() {
                    agg.max_lag_events = agg.max_lag_events.max(max_lag);
                }
            }
            agg
        })
    }

    fn retry_or_reconcile(
        &self,
        req: CaseDeliveryRetryRequestWire,
    ) -> InspectFuture<'_, Result<ActionResultResponse, String>> {
        Box::pin(async move {
            let role = parse_viewer_role(&req.viewer_role);
            if !matches!(role, ParticipantRole::Operator | ParticipantRole::System) {
                return Err(String::from(
                    "unauthorized role: operator or system role required for delivery retry/reconcile",
                ));
            }
            let case_key = OmniKey::shared_case(&req.org_id, &req.case_id);
            let effect_id = DurableEffectId {
                address: case_key.storage_key(),
                seq: req.effect_seq,
                index: req.effect_index,
            };
            let jobs = self
                .case_host
                .outbox_jobs(&case_key)
                .await
                .map_err(|e| e.to_string())?;
            let Some((rec, job)) = jobs
                .into_iter()
                .find(|(r, j)| r.id == effect_id && j.binding_id == req.binding_id)
            else {
                return Err(format!(
                    "delivery job `{}` at seq={} idx={} not found",
                    req.binding_id, req.effect_seq, req.effect_index
                ));
            };

            match req.action {
                CaseDeliveryActionWire::RetryFailed => {
                    if !matches!(rec.status, EffectStatus::Pending | EffectStatus::Failed) {
                        return Err(format!(
                            "cannot retry delivery in status `{}` (use reconcile for unknown)",
                            effect_status_str(rec.status)
                        ));
                    }
                    let _ = self
                        .case_host
                        .durable_host()
                        .manual_retry_effect(&effect_id, true)
                        .await
                        .map_err(|e| e.to_string())?;
                    let step = self
                        .worker
                        .deliver_next_for_binding(&case_key, &req.binding_id)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(ActionResultResponse {
                        ok: true,
                        detail: format!(
                            "support_retry_failed: binding={} outcome={step:?}",
                            req.binding_id
                        ),
                    })
                }
                CaseDeliveryActionWire::ReconcileConfirmDelivered
                | CaseDeliveryActionWire::ReconcileRequeue
                | CaseDeliveryActionWire::ReconcileMarkFailed => {
                    let (tag, action) = match req.action {
                        CaseDeliveryActionWire::ReconcileConfirmDelivered => (
                            "support_reconcile_confirm",
                            ReconcileDeliveryAction::ConfirmDelivered {
                                remote_message_id: req.remote_message_id,
                                remote_thread_id: job.thread_id,
                            },
                        ),
                        CaseDeliveryActionWire::ReconcileRequeue => (
                            "support_reconcile_requeue",
                            ReconcileDeliveryAction::RequeuePending,
                        ),
                        CaseDeliveryActionWire::ReconcileMarkFailed
                        | CaseDeliveryActionWire::RetryFailed => (
                            "support_reconcile_fail",
                            ReconcileDeliveryAction::MarkFailed,
                        ),
                    };
                    let status = self
                        .worker
                        .reconcile_delivery(&case_key, &effect_id, action, true)
                        .await
                        .map_err(|e| e.to_string())?;
                    Ok(ActionResultResponse {
                        ok: true,
                        detail: format!("{tag}: binding={} status={status:?}", req.binding_id),
                    })
                }
            }
        })
    }
}
