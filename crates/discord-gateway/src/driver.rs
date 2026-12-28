//! Async Tokio WebSocket drivers (`ShardRunner` and `ShardGroup`) executing [`ShardFsm`].

use std::collections::VecDeque;
use std::future::pending;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt as _, StreamExt as _};
use relega_discord_types::GatewayOpcode;
use relega_discord_types::gateway::{GatewayPayload, ShardId};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant as TokioInstant, sleep, sleep_until};
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, warn};

use crate::compress::{DEFAULT_MAX_FRAME_BYTES, TransportDecompressor};
use crate::fsm::{GatewayAction, GatewayError, GatewayEvent, ShardConfig, ShardFsm};
use crate::shard::{LocalShardCoordinator, ShardCoordinator, ShardPlan};

/// Outbound command submitted by application code to a running shard.
#[derive(Clone, Debug)]
pub struct OutboundCommand {
    /// Gateway opcode (e.g. `PresenceUpdate`, `VoiceStateUpdate`).
    pub opcode: GatewayOpcode,
    /// JSON payload body (`d`).
    pub data: Value,
}

/// Control handle for a running shard or shard group.
#[derive(Clone, Debug)]
pub struct GatewayHandle {
    shutdown_tx: watch::Sender<bool>,
    command_tx: mpsc::Sender<OutboundCommand>,
}

impl GatewayHandle {
    /// Request graceful shutdown of the shard runner(s).
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    /// Queue an outbound Gateway command (e.g. `PresenceUpdate` or `VoiceStateUpdate`).
    pub async fn send_command(
        &self,
        opcode: GatewayOpcode,
        data: Value,
    ) -> Result<(), GatewayError> {
        self.command_tx
            .send(OutboundCommand { opcode, data })
            .await
            .map_err(|_| GatewayError::WebSocket("gateway runner stopped".to_owned()))
    }
}

/// Single-shard Tokio WebSocket runner driving a [`ShardFsm`].
pub struct ShardRunner<C = LocalShardCoordinator> {
    fsm: ShardFsm,
    coordinator: Arc<C>,
    decompressor: TransportDecompressor,
    epoch: Instant,
    max_backoff: Duration,
}

impl<C: ShardCoordinator> ShardRunner<C> {
    /// Create a runner for `config` backed by `coordinator`.
    #[must_use]
    pub fn new(config: ShardConfig, coordinator: Arc<C>) -> Self {
        let compression = config.compression;
        Self {
            fsm: ShardFsm::new(config),
            coordinator,
            decompressor: TransportDecompressor::new(compression, DEFAULT_MAX_FRAME_BYTES),
            epoch: Instant::now(),
            max_backoff: Duration::from_secs(30),
        }
    }

    fn now_ms(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Run this shard until graceful shutdown or a fatal Discord close code.
    #[expect(
        clippy::too_many_lines,
        reason = "main select loop coordinating WebSocket frames, heartbeat timer, outbound commands, and shutdown"
    )]
    pub async fn run(
        mut self,
        events_tx: mpsc::Sender<(ShardId, GatewayEvent)>,
        mut command_rx: mpsc::Receiver<OutboundCommand>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<(), GatewayError> {
        let mut reconnect_backoff = Duration::from_millis(500);
        let mut next_url = self.fsm.connect_url();

        loop {
            if *shutdown_rx.borrow() {
                return Ok(());
            }

            self.decompressor.reset();
            let ws_stream = match connect_async(&next_url).await {
                Ok((stream, _)) => {
                    reconnect_backoff = Duration::from_millis(500);
                    stream
                }
                Err(err) => {
                    warn!(shard = self.fsm.shard_id().id, error = %err, "Discord gateway connect failed");
                    tokio::select! {
                        () = sleep(reconnect_backoff) => {}
                        _ = shutdown_rx.changed() => return Ok(()),
                    }
                    reconnect_backoff = (reconnect_backoff * 2).min(self.max_backoff);
                    next_url = self.fsm.connect_url();
                    continue;
                }
            };

            self.fsm.on_connected();
            let (mut sink, mut stream) = ws_stream.split();
            let mut heartbeat_deadline: Option<TokioInstant> = None;

            let mut session_reconnect: Option<(String, Duration)> = None;

            loop {
                if *shutdown_rx.borrow() {
                    let _ = sink.send(Message::Close(None)).await;
                    return Ok(());
                }
                let maybe_actions = tokio::select! {
                    _ = shutdown_rx.changed() => {
                        let _ = sink.send(Message::Close(None)).await;
                        return Ok(());
                    }
                    () = async {
                        if let Some(deadline) = heartbeat_deadline {
                            sleep_until(deadline).await;
                        } else {
                            pending::<()>().await;
                        }
                    } => {
                        heartbeat_deadline = None;
                        let now = self.now_ms();
                        Some(self.fsm.on_heartbeat_tick(now))
                    }
                    cmd = command_rx.recv() => {
                        if let Some(cmd) = cmd {
                            let now = self.now_ms();
                            match self.fsm.prepare_outbound_command(cmd.opcode, &cmd.data, now) {
                                Ok(act) => Some(vec![act]),
                                Err(err) => {
                                    warn!(shard = self.fsm.shard_id().id, error = %err, "outbound command dropped");
                                    None
                                }
                            }
                        } else {
                            let _ = sink.send(Message::Close(None)).await;
                            return Ok(());
                        }
                    }
                    incoming = stream.next() => {
                        match incoming {
                            Some(Ok(Message::Text(text))) => {
                                match serde_json::from_str::<GatewayPayload>(text.as_str()) {
                                    Ok(payload) => {
                                        let now = self.now_ms();
                                        Some(self.fsm.on_payload(payload, now))
                                    }
                                    Err(err) => {
                                        warn!(shard = self.fsm.shard_id().id, error = %err, "invalid gateway JSON frame");
                                        None
                                    }
                                }
                            }
                            Some(Ok(Message::Binary(bytes))) => {
                                match self.decompressor.feed_binary(&bytes) {
                                    Ok(Some(text)) => match serde_json::from_str::<GatewayPayload>(&text) {
                                        Ok(payload) => {
                                            let now = self.now_ms();
                                            Some(self.fsm.on_payload(payload, now))
                                        }
                                        Err(err) => {
                                            warn!(shard = self.fsm.shard_id().id, error = %err, "invalid decompressed gateway JSON");
                                            None
                                        }
                                    },
                                    Ok(None) => None,
                                    Err(err) => {
                                        warn!(shard = self.fsm.shard_id().id, error = %err, "gateway decompression error");
                                        Some(self.fsm.on_closed(None))
                                    }
                                }
                            }
                            Some(Ok(Message::Close(frame))) => {
                                let code = frame.map(|f| u16::from(f.code));
                                debug!(shard = self.fsm.shard_id().id, ?code, "gateway socket closed");
                                Some(self.fsm.on_closed(code))
                            }
                            Some(Ok(Message::Ping(p))) => {
                                let _ = sink.send(Message::Pong(p)).await;
                                None
                            }
                            Some(Ok(_)) => None,
                            Some(Err(err)) => {
                                warn!(shard = self.fsm.shard_id().id, error = %err, "gateway stream error");
                                Some(self.fsm.on_closed(None))
                            }
                            None => Some(self.fsm.on_closed(None)),
                        }
                    }
                };

                let Some(actions) = maybe_actions else {
                    continue;
                };

                let mut queue = VecDeque::from(actions);
                while let Some(action) = queue.pop_front() {
                    match action {
                        GatewayAction::SendText(text) => {
                            if let Err(err) = sink.send(Message::Text(text.into())).await {
                                warn!(shard = self.fsm.shard_id().id, error = %err, "gateway send failed");
                                queue.extend(self.fsm.on_closed(None));
                            }
                        }
                        GatewayAction::WaitIdentifySlot => {
                            self.coordinator
                                .acquire_identify_slot(self.fsm.shard_id())
                                .await;
                            let now = self.now_ms();
                            queue.extend(self.fsm.on_identify_slot_granted(now));
                        }
                        GatewayAction::ScheduleHeartbeat { delay_ms } => {
                            heartbeat_deadline =
                                Some(TokioInstant::now() + Duration::from_millis(delay_ms));
                        }
                        GatewayAction::Emit(event) => {
                            if events_tx.send((self.fsm.shard_id(), event)).await.is_err() {
                                let _ = sink.send(Message::Close(None)).await;
                                return Ok(());
                            }
                        }
                        GatewayAction::Reconnect { url, delay_ms, .. } => {
                            let _ = sink.send(Message::Close(None)).await;
                            session_reconnect = Some((url, Duration::from_millis(delay_ms)));
                            break;
                        }
                        GatewayAction::Fatal(err) => {
                            let _ = sink.send(Message::Close(None)).await;
                            return Err(err);
                        }
                    }
                }

                if let Some((url, delay)) = session_reconnect.take() {
                    next_url = url;
                    tokio::select! {
                        () = sleep(delay) => {}
                        _ = shutdown_rx.changed() => return Ok(()),
                    }
                    break;
                }
            }
        }
    }
}

/// Configuration for spawning a multi-shard [`ShardGroup`].
#[derive(Clone, Debug)]
pub struct ShardGroupConfig {
    /// Base single-shard config cloned across each shard ID in `plan`.
    pub base: ShardConfig,
    /// Sharding plan (shard count, URL, and `max_concurrency`).
    pub plan: ShardPlan,
    /// Bounded event channel capacity (default: 1024).
    pub event_channel_capacity: usize,
}

impl ShardGroupConfig {
    /// Create a multi-shard group config from a base shard template and [`ShardPlan`].
    #[must_use]
    pub fn new(mut base: ShardConfig, plan: ShardPlan) -> Self {
        base.gateway_url.clone_from(&plan.url);
        Self {
            base,
            plan,
            event_channel_capacity: 1_024,
        }
    }
}

/// Managed collection of Discord Gateway shards fanning events into one bounded receiver.
pub struct ShardGroup {
    /// Bounded stream of `(ShardId, GatewayEvent)` delivered from all shards.
    pub events: mpsc::Receiver<(ShardId, GatewayEvent)>,
    handles: Vec<GatewayHandle>,
    tasks: Vec<JoinHandle<Result<(), GatewayError>>>,
}

impl ShardGroup {
    /// Spawn all shards described by `config` using an in-process [`LocalShardCoordinator`].
    #[must_use]
    pub fn spawn(config: &ShardGroupConfig) -> Self {
        let coordinator = Arc::new(LocalShardCoordinator::new(config.plan.max_concurrency));
        Self::spawn_with_coordinator(config, &coordinator)
    }

    /// Spawn all shards with a custom [`ShardCoordinator`].
    #[must_use]
    pub fn spawn_with_coordinator<C>(config: &ShardGroupConfig, coordinator: &Arc<C>) -> Self
    where
        C: ShardCoordinator + 'static,
    {
        let (events_tx, events_rx) = mpsc::channel(config.event_channel_capacity.max(1));
        let mut handles = Vec::new();
        let mut tasks = Vec::new();

        for shard_id in config.plan.shard_ids() {
            let shard_cfg = config.base.clone().with_shard(shard_id);
            let runner = ShardRunner::new(shard_cfg, Arc::clone(coordinator));
            let (shutdown_tx, shutdown_rx) = watch::channel(false);
            let (cmd_tx, cmd_rx) = mpsc::channel(64);
            let ev_tx = events_tx.clone();
            let handle = GatewayHandle {
                shutdown_tx,
                command_tx: cmd_tx,
            };
            let task = tokio::spawn(async move { runner.run(ev_tx, cmd_rx, shutdown_rx).await });
            handles.push(handle);
            tasks.push(task);
        }

        Self {
            events: events_rx,
            handles,
            tasks,
        }
    }

    /// Return control handles for every shard in index order.
    #[must_use]
    pub fn handles(&self) -> &[GatewayHandle] {
        &self.handles
    }

    /// Gracefully shut down all shards and await their task handles.
    pub async fn shutdown(self) -> Vec<Result<(), GatewayError>> {
        for h in &self.handles {
            h.shutdown();
        }
        let mut results = Vec::with_capacity(self.tasks.len());
        for task in self.tasks {
            match task.await {
                Ok(res) => results.push(res),
                Err(err) => results.push(Err(GatewayError::WebSocket(err.to_string()))),
            }
        }
        results
    }
}
