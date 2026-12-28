//! End-to-end tests for Discord Voice Gateway v8 FSM, UDP IP discovery, AEAD RTP encryption,
//! DAVE E2EE media framing & MLS opcodes 21..=31, and pure-Rust Lavalink v4 REST + WebSocket.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use pretty_assertions::assert_eq;
use relega_discord_types::{ChannelId, GuildId, UserId};
use relega_discord_voice::{
    DAVE_PROTOCOL_VERSION_1, DaveBinaryFrame, DaveMediaCipher, OPUS_SILENCE_FRAME, SpeakingFlags,
    StaticKeyDaveSession, UdpTransportCipher, VoiceCloseAction, VoiceCommand, VoiceEvent,
    VoiceGatewayConfig, VoiceGatewayFsm, VoicePhase, VoiceTransportMode,
    decode_ip_discovery_response, encode_ip_discovery_request,
};
use serde_json::{Value, json};

#[test]
fn ip_discovery_and_both_aead_rtp_modes_round_trip() {
    let req = encode_ip_discovery_request(0x1122_3344);
    assert_eq!(req.len(), 74);
    assert_eq!(&req[0..4], &[0x00, 0x01, 0x00, 70]);
    assert_eq!(&req[4..8], &[0x11, 0x22, 0x33, 0x44]);

    let mut resp = [0_u8; 74];
    resp[0..2].copy_from_slice(&2_u16.to_be_bytes());
    resp[2..4].copy_from_slice(&70_u16.to_be_bytes());
    resp[4..8].copy_from_slice(&0x1122_3344_u32.to_be_bytes());
    let ip = b"203.0.113.42";
    resp[8..8 + ip.len()].copy_from_slice(ip);
    resp[72..74].copy_from_slice(&50_005_u16.to_be_bytes());
    let (ssrc, addr) = decode_ip_discovery_response(&resp).expect("decode discovery");
    assert_eq!(ssrc, 0x1122_3344);
    assert_eq!(
        addr,
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42)), 50_005)
    );

    let key = [0x42_u8; 32];
    for mode in [
        VoiceTransportMode::AeadXChaCha20Poly1305RtpSize,
        VoiceTransportMode::AeadAes256GcmRtpSize,
    ] {
        let mut cipher = UdpTransportCipher::new(mode, key, 7777);
        let pkt = cipher
            .seal_opus_frame(b"hello-opus-frame")
            .expect("seal opus");
        let opened = cipher.open_packet(&pkt).expect("open opus");
        assert_eq!(opened.ssrc, 7777);
        assert_eq!(opened.sequence, 0);
        assert_eq!(opened.timestamp, 0);
        assert_eq!(opened.payload, b"hello-opus-frame");

        // Test RFC 5285 one-byte header extension authentication + encryption
        let ext = [0xBE, 0xDE, 0x00, 0x01, 0x10, 0xAA, 0x00, 0x00];
        let ext_pkt = cipher
            .seal_packet(0x78, 9, 9600, Some(&ext), b"opus-ext")
            .expect("seal ext");
        let opened_ext = cipher.open_packet(&ext_pkt).expect("open ext");
        assert_eq!(opened_ext.extension.as_deref(), Some(ext.as_slice()));
        assert_eq!(opened_ext.payload, b"opus-ext");

        // Tampering with the RTP header (AAD) must fail authentication
        let mut tampered = pkt.clone();
        tampered[2] ^= 0xFF;
        assert!(cipher.open_packet(&tampered).is_err());

        // Silence burst emits 5 valid frames
        let silence = cipher.seal_silence_burst().expect("silence burst");
        assert_eq!(silence.len(), 5);
        assert_eq!(
            cipher
                .open_packet(&silence[0])
                .expect("open silence")
                .payload,
            OPUS_SILENCE_FRAME
        );
    }
}

#[test]
fn dave_media_cipher_preserves_silence_and_authenticates_opus() {
    let mut dave = DaveMediaCipher::new([0xA5_u8; 16]);
    assert_eq!(
        dave.encrypt_opus(&OPUS_SILENCE_FRAME).expect("silence"),
        OPUS_SILENCE_FRAME
    );

    let enc = dave.encrypt_opus(b"secret-voice-frame").expect("encrypt");
    assert_eq!(&enc[enc.len() - 2..], &[0xFA, 0xFA]);
    let dec = dave.decrypt_opus(&enc).expect("decrypt");
    assert_eq!(dec, b"secret-voice-frame");

    let mut bad = enc;
    bad[0] ^= 0x01;
    assert!(dave.decrypt_opus(&bad).is_err());
}

fn connect_test_fsm() -> VoiceGatewayFsm<StaticKeyDaveSession> {
    let cfg = VoiceGatewayConfig {
        server_id: GuildId::new(100),
        channel_id: ChannelId::new(200),
        user_id: UserId::new(300),
        session_id: String::from("sess_1"),
        token: String::from("vtok"),
        endpoint: String::from("rotterdam1.discord.media:443"),
        max_dave_protocol_version: DAVE_PROTOCOL_VERSION_1,
    };
    assert_eq!(
        cfg.websocket_url(),
        "wss://rotterdam1.discord.media:443/?v=8"
    );

    let mut fsm = VoiceGatewayFsm::new(cfg, StaticKeyDaveSession::new());
    let (cmds, _) = fsm
        .on_text_frame(r#"{"op":8,"d":{"heartbeat_interval":13750}}"#)
        .expect("hello");
    assert_eq!(cmds.len(), 2);
    assert_eq!(fsm.phase(), VoicePhase::Identifying);
    let VoiceCommand::SendText(ref ident_txt) = cmds[1] else {
        panic!("expected Identify");
    };
    let ident: Value = serde_json::from_str(ident_txt).expect("json");
    assert_eq!(ident["op"], 0);
    assert_eq!(ident["d"]["max_dave_protocol_version"], 1);

    let (cmds, _) = fsm
        .on_text_frame(
            r#"{"op":2,"seq":1,"d":{"ssrc":42,"ip":"198.51.100.1","port":50000,"modes":["xsalsa20_poly1305","aead_xchacha20_poly1305_rtpsize"]}}"#,
        )
        .expect("ready");
    assert_eq!(fsm.phase(), VoicePhase::AwaitingIpDiscovery);
    assert!(matches!(
        cmds[0],
        VoiceCommand::PerformIpDiscovery { ssrc: 42, .. }
    ));

    let select = fsm
        .on_ip_discovered(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)),
            44444,
        ))
        .expect("select");
    let VoiceCommand::SendText(select_txt) = select else {
        panic!("expected SelectProtocol");
    };
    assert!(select_txt.contains("aead_xchacha20_poly1305_rtpsize"));

    let sd = json!({
        "op": 4,
        "seq": 2,
        "d": {
            "mode": "aead_xchacha20_poly1305_rtpsize",
            "secret_key": vec![7_u8; 32],
            "dave_protocol_version": 1
        }
    });
    let (cmds, events) = fsm.on_text_frame(&sd.to_string()).expect("session desc");
    assert_eq!(fsm.phase(), VoicePhase::Connected);
    assert_eq!(cmds.len(), 1);
    assert!(matches!(&cmds[0], VoiceCommand::SendBinary(b) if b[0] == 26));
    assert!(matches!(
        events[0],
        VoiceEvent::SessionReady {
            mode: VoiceTransportMode::AeadXChaCha20Poly1305RtpSize,
            dave_protocol_version: 1,
            ..
        }
    ));
    fsm
}

#[test]
fn voice_gateway_v8_fsm_drives_handshake_dave_transitions_and_4017() {
    let mut fsm = connect_test_fsm();

    // 5. DAVE binary ExternalSender (op 25) + AnnounceCommitTransition (op 29) -> op 23 TransitionReady
    let mut ext_sender_bin = vec![0x00, 0x03, 25];
    ext_sender_bin.extend_from_slice(b"ext_sender_pubkey");
    assert!(
        fsm.on_binary_frame(&ext_sender_bin)
            .expect("ext")
            .is_empty()
    );

    let mut commit_bin = vec![0x00, 0x04, 29, 0x00, 0x09];
    commit_bin.extend_from_slice(b"mls_commit_bytes");
    let cmds = fsm.on_binary_frame(&commit_bin).expect("commit");
    assert_eq!(cmds.len(), 1);
    assert!(
        matches!(&cmds[0], VoiceCommand::SendText(t) if t.contains("\"op\":23") && t.contains("\"transition_id\":9"))
    );

    // 6. ExecuteTransition (op 22) -> activates DAVE v1
    let (_, events) = fsm
        .on_text_frame(r#"{"op":22,"seq":5,"d":{"transition_id":9}}"#)
        .expect("exec transition");
    assert_eq!(
        events,
        vec![VoiceEvent::DaveProtocolChanged {
            protocol_version: 1,
            transition_id: 9,
        }]
    );

    // 7. Invalid commit triggers op 31 recovery + reinit KeyPackage (op 26)
    fsm.dave_mut().reject_next_commit();
    let cmds = fsm.on_binary_frame(&commit_bin).expect("invalid commit");
    assert_eq!(cmds.len(), 2);
    assert!(matches!(&cmds[0], VoiceCommand::SendText(t) if t.contains("\"op\":31")));
    assert!(matches!(&cmds[1], VoiceCommand::SendBinary(b) if b[0] == 26));

    // 8. Speaking command + Heartbeat v8 seq_ack + Close 4017 DaveRequired
    assert!(fsm.speaking_command(SpeakingFlags::MICROPHONE, 0).is_some());
    let hb = fsm.on_heartbeat_tick();
    assert!(matches!(hb, VoiceCommand::SendText(ref t) if t.contains("\"seq_ack\":4")));
    assert_eq!(fsm.on_close(4017), VoiceCloseAction::FatalDaveRequired);
    assert_eq!(fsm.phase(), VoicePhase::Closed);

    // Binary helper round-trip sanity
    let kp = DaveBinaryFrame::KeyPackage {
        payload: vec![1, 2, 3],
    };
    assert_eq!(kp.encode_client_frame(), Some(vec![26, 1, 2, 3]));
}

#[cfg(feature = "lavalink")]
#[tokio::test]
async fn lavalink_v4_rest_works_against_local_mock() {
    use relega_discord_voice::{
        LavalinkClient, LavalinkConfig, LavalinkPlayerUpdate, LavalinkTrackUpdate, LoadResult,
    };
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    let http_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind http");
    let http_addr = http_listener.local_addr().expect("http addr");
    let http_task = tokio::spawn(async move {
        for idx in 0..2 {
            let (mut sock, _) = http_listener.accept().await.expect("accept http");
            let mut buf = [0_u8; 4096];
            let n = sock.read(&mut buf).await.expect("read");
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req.to_ascii_lowercase()
                    .contains("authorization: youshallnotpass")
            );
            let body = if idx == 0 {
                json!({
                    "loadType": "track",
                    "data": {
                        "encoded": "QAAAjQIAJVJpY2sgQXN0bGV5",
                        "info": {
                            "identifier": "dQw4w9WgXcQ",
                            "isSeekable": true,
                            "author": "Rick Astley",
                            "length": 212_000,
                            "isStream": false,
                            "position": 0,
                            "title": "Never Gonna Give You Up",
                            "uri": "https://example.com/track",
                            "sourceName": "youtube"
                        }
                    }
                })
                .to_string()
            } else {
                json!({ "guildId": "42", "volume": 80 }).to_string()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(resp.as_bytes()).await.expect("write");
        }
    });

    let rest_client = LavalinkClient::new(LavalinkConfig {
        base_url: format!("http://{http_addr}"),
        password: String::from("youshallnotpass"),
        user_id: UserId::new(999),
        client_name: String::from("relega/0.1.0"),
        resume_session_id: None,
    });
    assert!(!format!("{rest_client:?}").contains("youshallnotpass"));

    let loaded = rest_client
        .load_tracks("ytsearch:never gonna give you up")
        .await
        .expect("load_tracks");
    let encoded = match loaded {
        LoadResult::Track(t) => {
            assert_eq!(t.info.title, "Never Gonna Give You Up");
            t.encoded
        }
        other => panic!("unexpected load result: {other:?}"),
    };
    let updated = rest_client
        .update_player(
            "sess_abc",
            GuildId::new(42),
            &LavalinkPlayerUpdate {
                track: Some(LavalinkTrackUpdate {
                    encoded: Some(encoded),
                }),
                volume: Some(80),
                ..Default::default()
            },
        )
        .await
        .expect("update_player");
    assert_eq!(updated["volume"], 80);
    http_task.await.expect("http task");
}

#[cfg(feature = "lavalink")]
#[tokio::test]
async fn lavalink_v4_websocket_streams_events_against_local_mock() {
    use futures_util::SinkExt as _;
    use relega_discord_voice::{
        LavalinkClient, LavalinkConfig, LavalinkEvent, LavalinkMessage, TrackEndReason,
    };
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::Message as WsMessage;

    let ws_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ws");
    let ws_addr = ws_listener.local_addr().expect("ws addr");
    let ws_task = tokio::spawn(async move {
        let (stream, _) = ws_listener.accept().await.expect("accept ws");
        let mut ws = accept_async(stream).await.expect("ws handshake");
        ws.send(WsMessage::Text(
            json!({ "op": "ready", "resumed": false, "sessionId": "ll_sess_9" })
                .to_string()
                .into(),
        ))
        .await
        .expect("send ready");
        ws.send(WsMessage::Text(
            json!({
                "op": "event",
                "type": "TrackEndEvent",
                "guildId": "42",
                "reason": "finished",
                "track": {
                    "encoded": "ENC",
                    "info": {
                        "identifier": "id1",
                        "isSeekable": true,
                        "author": "A",
                        "length": 1000,
                        "isStream": false,
                        "position": 0,
                        "title": "Song",
                        "sourceName": "http"
                    }
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send event");
        let _ = ws.close(None).await;
    });

    let ws_client = LavalinkClient::new(LavalinkConfig {
        base_url: format!("http://{ws_addr}"),
        password: String::from("youshallnotpass"),
        user_id: UserId::new(999),
        client_name: String::from("relega/0.1.0"),
        resume_session_id: None,
    });
    let mut seen = Vec::new();
    ws_client
        .stream_events(|msg| {
            seen.push(msg);
            seen.len() < 2
        })
        .await
        .expect("ws stream");
    ws_task.await.expect("ws task");

    assert!(matches!(
        &seen[0],
        LavalinkMessage::Ready { session_id, resumed: false } if session_id == "ll_sess_9"
    ));
    assert!(matches!(
        &seen[1],
        LavalinkMessage::Event(LavalinkEvent::TrackEnd {
            reason: TrackEndReason::Finished,
            ..
        })
    ));
}
