//! Opt-in [`relega_inspect::ChannelsInspectBackend`] adapter over [`OmniRuntime`]
//! (`feature = "inspect"`), keeping `relega-inspect` completely decoupled from `relega-omni`.

use std::sync::Arc;

use relega_inspect::wire::{
    ActiveStreamWire, ChannelsSnapshotWire, LinkedAccountWire, OmniChannelWire,
};
use relega_inspect::{ChannelsInspectBackend, InspectFuture};
use relega_storage::KeyValueStore;

use crate::runtime::{OmniActor, OmniRuntime};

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
