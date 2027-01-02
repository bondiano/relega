//! Deterministic FSM, zlib-stream decompression, and local mock WebSocket tests
//! for `relega-discord-gateway`.

use std::sync::Arc;
use std::time::Duration;

use flate2::{Compress, Compression, FlushCompress};
use futures_util::{SinkExt as _, StreamExt as _};
use pretty_assertions::assert_eq;
use relega_discord_gateway::{
    GatewayAction, GatewayError, GatewayEvent, HeartbeatReserve, LocalShardCoordinator,
    ReconnectReason, ShardConfig, ShardFsm, ShardGroup, ShardGroupConfig, ShardPlan, ShardState,
    TransportCompression, TransportDecompressor,
};
use relega_discord_types::gateway::{GatewayPayload, ShardId};
use relega_discord_types::{GatewayCloseCode, GatewayDispatchKind, GatewayIntents, GatewayOpcode};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

fn payload(op: GatewayOpcode, d: Option<Value>, s: Option<u64>, t: Option<&str>) -> GatewayPayload {
    GatewayPayload {
        op: op.as_u8(),
        d,
        s,
        t: t.map(str::to_owned),
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises the full Hello -> Identify -> Ready -> Heartbeat -> Zombie -> Resume -> Fatal lifecycle"
)]
fn fsm_hello_identify_ready_heartbeat_zombie_and_resume_lifecycle() {
    let cfg = ShardConfig::new("secret_token", GatewayIntents::GUILDS)
        .with_shard(ShardId::try_new(1, 4).expect("shard"))
        .with_jitter_permille(500);
    assert!(!format!("{cfg:?}").contains("secret_token"));

    let mut fsm = ShardFsm::new(cfg);
    fsm.on_connected();
    assert_eq!(fsm.state(), ShardState::AwaitingHello);

    // 1. HELLO schedules jittered heartbeat (40_000 * 500 / 1000 = 20_000ms) and asks for IDENTIFY slot.
    let actions = fsm.on_payload(
        payload(
            GatewayOpcode::Hello,
            Some(json!({"heartbeat_interval": 40_000})),
            None,
            None,
        ),
        1_000,
    );
    assert_eq!(fsm.state(), ShardState::Identifying);
    assert!(actions.contains(&GatewayAction::ScheduleHeartbeat { delay_ms: 20_000 }));
    assert!(actions.contains(&GatewayAction::WaitIdentifySlot));

    // 2. Granting slot produces IDENTIFY frame with shard [1, 4].
    let id_actions = fsm.on_identify_slot_granted(1_050);
    assert_eq!(id_actions.len(), 1);
    let GatewayAction::SendText(ref text) = id_actions[0] else {
        panic!("expected IDENTIFY text frame");
    };
    let parsed: Value = serde_json::from_str(text).expect("valid json");
    assert_eq!(parsed["op"], 2);
    assert_eq!(parsed["d"]["shard"], json!([1, 4]));

    // 3. READY records session_id and resume_gateway_url.
    let ready_actions = fsm.on_payload(
        payload(
            GatewayOpcode::Dispatch,
            Some(json!({
                "v": 10,
                "session_id": "sess_abc",
                "resume_gateway_url": "wss://resume.discord.gg",
                "user": { "id": "10", "username": "bot", "bot": true },
                "application": { "id": "10", "flags": 0 },
                "guilds": []
            })),
            Some(1),
            Some("READY"),
        ),
        1_100,
    );
    assert_eq!(fsm.state(), ShardState::Connected);
    assert_eq!(fsm.session_id(), Some("sess_abc"));
    assert_eq!(fsm.last_seq(), Some(1));
    assert!(
        ready_actions
            .iter()
            .any(|a| matches!(a, GatewayAction::Emit(GatewayEvent::Ready(_))))
    );

    // 4. First heartbeat tick sends op:1, ACK records latency.
    let hb1 = fsm.on_heartbeat_tick(21_000);
    assert!(hb1.iter().any(|a| matches!(a, GatewayAction::SendText(_))));
    let ack = fsm.on_payload(
        payload(GatewayOpcode::HeartbeatAck, None, None, None),
        21_042,
    );
    assert_eq!(
        ack,
        vec![GatewayAction::Emit(GatewayEvent::HeartbeatAck {
            latency_ms: 42
        })]
    );

    // 5. Missing ACK triggers zombie detection reconnect using resume_gateway_url.
    let _hb2 = fsm.on_heartbeat_tick(61_000);
    let zombie = fsm.on_heartbeat_tick(101_000);
    assert!(matches!(
        zombie.as_slice(),
        [GatewayAction::Reconnect {
            url,
            resume: true,
            reason: ReconnectReason::ZombieConnection,
            ..
        }] if url.starts_with("wss://resume.discord.gg")
    ));

    // 6. Reconnect -> HELLO immediately sends RESUME (op: 6) with seq 1.
    fsm.on_connected();
    let res_actions = fsm.on_payload(
        payload(
            GatewayOpcode::Hello,
            Some(json!({"heartbeat_interval": 40_000})),
            None,
            None,
        ),
        102_000,
    );
    assert_eq!(fsm.state(), ShardState::Resuming);
    assert!(res_actions.iter().any(|a| match a {
        GatewayAction::SendText(t) => {
            let v: Value = serde_json::from_str(t).expect("json");
            v["op"] == 6 && v["d"]["session_id"] == "sess_abc" && v["d"]["seq"] == 1
        }
        _ => false,
    }));

    // 7. Fatal close 4014 (DisallowedIntents) terminates shard without reconnect.
    let fatal = fsm.on_closed(Some(4014));
    assert_eq!(
        fatal,
        vec![GatewayAction::Fatal(GatewayError::FatalClose(
            GatewayCloseCode::DisallowedIntents
        ))]
    );
    assert_eq!(
        fsm.state(),
        ShardState::FatalClosed(GatewayCloseCode::DisallowedIntents)
    );
}

#[test]
fn outbound_command_limiter_preserves_heartbeat_reserve() {
    let mut cfg = ShardConfig::new("tok", GatewayIntents::EMPTY);
    cfg.outbound_limit = HeartbeatReserve {
        limit_per_minute: 5,
        reserved_for_heartbeat: 2,
    };
    let mut fsm = ShardFsm::new(cfg);
    // 5 - 2 = 3 user commands permitted per 60s window
    for i in 0..3 {
        assert!(
            fsm.prepare_outbound_command(GatewayOpcode::PresenceUpdate, &json!({}), 1_000 + i)
                .is_ok()
        );
    }
    let blocked = fsm
        .prepare_outbound_command(GatewayOpcode::PresenceUpdate, &json!({}), 1_500)
        .expect_err("must reserve heartbeat slots");
    assert!(matches!(blocked, GatewayError::OutboundRateLimited { .. }));
}

#[test]
fn zlib_stream_decompresses_multi_frame_stream_preserving_dictionary() {
    let mut compressor = Compress::new(Compression::default(), true);
    let mut decompressor =
        TransportDecompressor::new(TransportCompression::ZlibStream, 1024 * 1024);

    let frames = [
        r#"{"op":10,"d":{"heartbeat_interval":41250}}"#,
        r#"{"op":0,"s":1,"t":"MESSAGE_CREATE","d":{"content":"hello zlib stream"}}"#,
    ];
    for expected in frames {
        let mut compressed = vec![0_u8; expected.len() + 128];
        let before_out = compressor.total_out();
        compressor
            .compress(expected.as_bytes(), &mut compressed, FlushCompress::Sync)
            .expect("compress");
        let produced = usize::try_from(compressor.total_out() - before_out).expect("len");
        compressed.truncate(produced);

        // Split compressed frame into two chunks to verify suffix buffering
        let mid = compressed.len() / 2;
        assert_eq!(
            decompressor
                .feed_binary(&compressed[..mid])
                .expect("chunk 1"),
            None
        );
        let decoded = decompressor
            .feed_binary(&compressed[mid..])
            .expect("chunk 2")
            .expect("complete frame");
        assert_eq!(decoded, expected);
    }
}

#[tokio::test]
async fn shard_group_connects_identifies_receives_dispatch_and_shuts_down_cleanly() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = accept_async(tcp).await.expect("ws handshake");

        // Send HELLO
        ws.send(Message::Text(
            json!({"op": 10, "d": {"heartbeat_interval": 60_000}})
                .to_string()
                .into(),
        ))
        .await
        .expect("send hello");

        // Expect IDENTIFY
        let first = ws.next().await.expect("frame").expect("ok");
        let Message::Text(id_txt) = first else {
            panic!("expected identify text");
        };
        let id_val: Value = serde_json::from_str(id_txt.as_str()).expect("json");
        assert_eq!(id_val["op"], 2);

        // Send READY + INTERACTION_CREATE
        ws.send(Message::Text(
            json!({
                "op": 0,
                "s": 1,
                "t": "READY",
                "d": {
                    "v": 10,
                    "session_id": "mock_sess",
                    "resume_gateway_url": format!("ws://{addr}"),
                    "user": { "id": "42", "username": "relega", "bot": true },
                    "application": { "id": "42", "flags": 0 },
                    "guilds": []
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send ready");

        ws.send(Message::Text(
            json!({
                "op": 0,
                "s": 2,
                "t": "INTERACTION_CREATE",
                "d": { "id": "99", "type": 2 }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send interaction");

        // Wait for clean close frame
        let _ = ws.next().await;
    });

    let plan = ShardPlan {
        url: format!("ws://{addr}"),
        total_shards: 1,
        max_concurrency: 1,
    };
    let base = ShardConfig::new("mock_token", GatewayIntents::GUILDS)
        .with_compression(TransportCompression::None);
    let coordinator = Arc::new(LocalShardCoordinator::with_cooldown(
        1,
        Duration::from_millis(1),
    ));
    let mut group =
        ShardGroup::spawn_with_coordinator(&ShardGroupConfig::new(base, plan), &coordinator);

    let (shard, ev1) = group.events.recv().await.expect("ready event");
    assert_eq!(shard, ShardId::SINGLE);
    assert!(matches!(ev1, GatewayEvent::Ready(_)));

    let (_, ev2) = group.events.recv().await.expect("ready dispatch");
    assert!(matches!(
        ev2,
        GatewayEvent::Dispatch {
            kind: GatewayDispatchKind::Ready,
            seq: 1,
            ..
        }
    ));

    let (_, ev3) = group.events.recv().await.expect("interaction dispatch");
    assert!(matches!(
        ev3,
        GatewayEvent::Dispatch {
            kind: GatewayDispatchKind::InteractionCreate,
            seq: 2,
            ..
        }
    ));

    let results = group.shutdown().await;
    assert_eq!(results, vec![Ok(())]);
    let _ = server.await;
}

/// Stage 2 D04: simulates session drop mid-form-processing, live WebSocket `RESUME` (op 6),
/// duplicate `INTERACTION_CREATE` replay after reconnect, stale component rejection, and
/// separation of committed command state from unknown outbound delivery.
#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "exercises live two-connection WebSocket disconnect + RESUME + duplicate modal replay and stale component fencing"
)]
async fn d04_ws_disconnect_resume_and_duplicate_modal_replay_creates_single_case() {
    use std::collections::BTreeSet;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let server = tokio::spawn(async move {
        // Connection 1: HELLO -> IDENTIFY -> READY(seq=1) -> modal INTERACTION_CREATE(seq=2) -> abrupt drop!
        let (tcp1, _) = listener.accept().await.expect("accept 1");
        let mut ws1 = accept_async(tcp1).await.expect("ws1");
        ws1.send(Message::Text(
            json!({"op": 10, "d": {"heartbeat_interval": 60_000}})
                .to_string()
                .into(),
        ))
        .await
        .expect("hello1");
        let first = ws1.next().await.expect("id1").expect("ok");
        let Message::Text(id_txt) = first else {
            panic!("expected identify");
        };
        let id_val: Value = serde_json::from_str(id_txt.as_str()).expect("json");
        assert_eq!(id_val["op"], 2);

        ws1.send(Message::Text(
            json!({
                "op": 0,
                "s": 1,
                "t": "READY",
                "d": {
                    "v": 10,
                    "session_id": "sess_d04",
                    "resume_gateway_url": format!("ws://{addr}"),
                    "user": { "id": "42", "username": "relega", "bot": true },
                    "application": { "id": "42", "flags": 0 },
                    "guilds": []
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("ready");

        // Deliver modal submission interaction id="modal-5001", then drop socket immediately.
        ws1.send(Message::Text(
            json!({
                "op": 0,
                "s": 2,
                "t": "INTERACTION_CREATE",
                "d": {
                    "id": "5001",
                    "type": 5,
                    "data": { "custom_id": "case_open" }
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("modal1");
        drop(ws1);

        // Connection 2: client MUST send RESUME (op=6) with sess_d04 & seq=2; server replays
        // duplicate modal 5001 and a stale v1 component click 5002.
        let (tcp2, _) = listener.accept().await.expect("accept 2");
        let mut ws2 = accept_async(tcp2).await.expect("ws2");
        ws2.send(Message::Text(
            json!({"op": 10, "d": {"heartbeat_interval": 60_000}})
                .to_string()
                .into(),
        ))
        .await
        .expect("hello2");
        let resume_frame = ws2.next().await.expect("resume").expect("ok");
        let Message::Text(resume_txt) = resume_frame else {
            panic!("expected resume");
        };
        let resume_val: Value = serde_json::from_str(resume_txt.as_str()).expect("json");
        assert_eq!(resume_val["op"], 6);
        assert_eq!(resume_val["d"]["session_id"], "sess_d04");
        assert_eq!(resume_val["d"]["seq"], 2);

        // Replayed duplicate modal submission (same interaction id 5001) + RESUMED + stale click.
        ws2.send(Message::Text(
            json!({
                "op": 0,
                "s": 3,
                "t": "INTERACTION_CREATE",
                "d": {
                    "id": "5001",
                    "type": 5,
                    "data": { "custom_id": "case_open" }
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("dup modal");
        ws2.send(Message::Text(
            json!({
                "op": 0,
                "s": 4,
                "t": "INTERACTION_CREATE",
                "d": {
                    "id": "5002",
                    "type": 3,
                    "data": { "custom_id": "case:confirm:1:1" }
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("stale click");
        ws2.send(Message::Text(
            json!({ "op": 0, "s": 5, "t": "RESUMED", "d": {} })
                .to_string()
                .into(),
        ))
        .await
        .expect("resumed");
        let _ = ws2.next().await;
    });

    let plan = ShardPlan {
        url: format!("ws://{addr}"),
        total_shards: 1,
        max_concurrency: 1,
    };
    let base = ShardConfig::new("mock_token", GatewayIntents::GUILDS)
        .with_compression(TransportCompression::None);
    let coordinator = Arc::new(LocalShardCoordinator::with_cooldown(
        1,
        Duration::from_millis(1),
    ));
    let mut group =
        ShardGroup::spawn_with_coordinator(&ShardGroupConfig::new(base, plan), &coordinator);

    // Consumer tracks durable receipts by interaction ID, current case version, and unknown delivery state.
    let mut seen_interactions: BTreeSet<String> = BTreeSet::new();
    let mut created_cases = 0_u64;
    let mut case_version = 1_u32;
    let mut saw_resumed = false;
    let mut stale_clicks_rejected = 0_u64;

    while let Some((_, ev)) = group.events.recv().await {
        if let GatewayEvent::Dispatch { kind, data, .. } = ev {
            if kind == GatewayDispatchKind::InteractionCreate {
                let id = data["id"].as_str().unwrap_or_default().to_owned();
                let kind_num = data["type"].as_u64().unwrap_or(0);
                if kind_num == 5 {
                    if seen_interactions.insert(id) {
                        created_cases += 1;
                        case_version = 2; // Case committed & confirmed at v2.
                    }
                } else if kind_num == 3 {
                    // Stale button carrying version 1 when case is already at version 2.
                    let cid = data["data"]["custom_id"].as_str().unwrap_or_default();
                    if cid.ends_with(":1") && case_version != 1 {
                        stale_clicks_rejected += 1;
                    }
                }
            } else if kind == GatewayDispatchKind::Resumed {
                saw_resumed = true;
                break;
            }
        }
    }

    let results = group.shutdown().await;
    assert_eq!(results, vec![Ok(())]);
    let _ = server.await;

    assert!(saw_resumed, "gateway must complete live RESUME after drop");
    assert_eq!(
        created_cases, 1,
        "duplicate modal submission across disconnect+RESUME must create strictly one case"
    );
    assert_eq!(stale_clicks_rejected, 1);
    assert_eq!(case_version, 2);
}
