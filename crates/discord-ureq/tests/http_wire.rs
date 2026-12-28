//! Blocking wire tests for `relega-discord-ureq` against a local loopback server (zero Tokio).

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use pretty_assertions::assert_eq;
use relega_discord_client::requests::{CreateMessage, GetBotGateway};
use relega_discord_client::{Client, DiscordFile};
use relega_discord_ratelimit::RateLimiterConfig;
use relega_discord_types::ChannelId;
use relega_discord_types::models::MessageCreateRequest;
use relega_discord_ureq::UreqTransport;

#[test]
fn sync_transport_executes_429_retry_and_multipart_without_tokio() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let cap_clone = Arc::clone(&captured);

    let r429 = "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nRetry-After: 0.01\r\nX-RateLimit-Bucket: sync_b\r\nContent-Length: 60\r\n\r\n{\"message\":\"rate limited\",\"retry_after\":0.01,\"global\":false}";
    let gw_body = r#"{"url":"wss://gateway.discord.gg","shards":1,"session_start_limit":{"total":1000,"remaining":999,"reset_after":14400000,"max_concurrency":1}}"#;
    let r200_gw = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{gw_body}",
        gw_body.len()
    );
    let msg_body = r#"{"id":"7","type":0,"content":"sync","channel_id":"5","author":{"id":"1","username":"bot","discriminator":"0","global_name":null,"avatar":null,"public_flags":0,"flags":0},"attachments":[],"embeds":[],"mentions":[],"mention_roles":[],"pinned":false,"mention_everyone":false,"tts":false,"timestamp":"2026-01-01T00:00:00Z","flags":0,"components":[]}"#;
    let r200_msg = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{msg_body}",
        msg_body.len()
    );
    let responses = vec![r429.to_owned(), r200_gw, r200_msg];

    let handle = thread::spawn(move || {
        for resp in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut raw = Vec::new();
            let mut tmp = [0_u8; 4096];
            let mut expected_total: Option<usize> = None;
            loop {
                let n = stream.read(&mut tmp).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&tmp[..n]);
                if expected_total.is_none()
                    && let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n")
                {
                    let head = String::from_utf8_lossy(&raw[..pos]);
                    let content_len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    expected_total = Some(pos + 4 + content_len);
                }
                if let Some(total) = expected_total
                    && raw.len() >= total
                {
                    break;
                }
            }
            cap_clone
                .lock()
                .expect("lock")
                .push(String::from_utf8_lossy(&raw).into_owned());
            let _ = stream.write_all(resp.as_bytes());
        }
    });

    let transport = UreqTransport::builder("sync_secret_token")
        .base_url(format!("http://{addr}/api/v10"))
        .ratelimit(RateLimiterConfig {
            safety_margin_ms: 0,
            ..RateLimiterConfig::default()
        })
        .build()
        .expect("build sync transport");
    assert!(!format!("{transport:?}").contains("sync_secret_token"));

    let client = Client::new(transport);
    let gw = client.execute_sync(GetBotGateway::new()).expect("gateway");
    assert_eq!(gw.0.shards, 1);

    let msg = client
        .execute_sync(
            CreateMessage::new(
                ChannelId::new(5),
                MessageCreateRequest {
                    content: Some(String::from("sync")),
                    ..Default::default()
                },
            )
            .file(DiscordFile::new("a.txt", b"data".to_vec())),
        )
        .expect("multipart");
    assert_eq!(msg.0.content, "sync");

    handle.join().expect("server thread");
    let logs = captured.lock().expect("lock");
    assert_eq!(logs.len(), 3);
    assert!(logs[0].contains("Bot sync_secret_token"));
    assert!(logs[2].contains("payload_json") && logs[2].contains("files[0]"));
}
