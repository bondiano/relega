//! Wire-level tests for `relega-discord-reqwest` against a local loopback HTTP server.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use pretty_assertions::assert_eq;
use relega_discord_client::requests::{CreateMessage, DeleteMessage, GetBotGateway};
use relega_discord_client::{Client, DiscordFile};
use relega_discord_ratelimit::RateLimiterConfig;
use relega_discord_reqwest::ReqwestTransport;
use relega_discord_types::models::MessageCreateRequest;
use relega_discord_types::{ChannelId, MessageId};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

async fn spawn_mock_server(
    responses: Vec<String>,
) -> (String, Arc<Mutex<Vec<String>>>, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = Arc::clone(&captured);
    let idx = Arc::new(AtomicUsize::new(0));

    let handle = tokio::spawn(async move {
        for _ in 0..responses.len() {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0_u8; 16_384];
            let n = socket.read(&mut buf).await.unwrap_or(0);
            let req_str = String::from_utf8_lossy(&buf[..n]).into_owned();
            cap_clone.lock().await.push(req_str);
            let i = idx.fetch_add(1, Ordering::SeqCst);
            if let Some(resp) = responses.get(i) {
                let _ = socket.write_all(resp.as_bytes()).await;
            }
            let _ = socket.shutdown().await;
        }
    });
    (format!("http://{addr}/api/v10"), captured, handle)
}

#[tokio::test]
async fn handles_auth_audit_reason_multipart_and_429_auto_retry() {
    let r429 = concat!(
        "HTTP/1.1 429 Too Many Requests\r\n",
        "Content-Type: application/json\r\n",
        "X-RateLimit-Bucket: b_gw\r\n",
        "X-RateLimit-Scope: user\r\n",
        "Retry-After: 0.01\r\n",
        "Content-Length: 55\r\n\r\n",
        r#"{"message":"rate limited","retry_after":0.01,"global":false}"#
    )
    .replace("Content-Length: 55", "Content-Length: 60");
    let gw_body = r#"{"url":"wss://gateway.discord.gg","shards":2,"session_start_limit":{"total":1000,"remaining":999,"reset_after":14400000,"max_concurrency":1}}"#;
    let r200_gw = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-RateLimit-Bucket: b_gw\r\nX-RateLimit-Limit: 5\r\nX-RateLimit-Remaining: 4\r\nX-RateLimit-Reset-After: 1.0\r\nContent-Length: {}\r\n\r\n{gw_body}",
        gw_body.len()
    );
    let msg_body = r#"{"id":"9","type":0,"content":"hi","channel_id":"42","author":{"id":"1","username":"bot","discriminator":"0","global_name":null,"avatar":null,"public_flags":0,"flags":0},"attachments":[],"embeds":[],"mentions":[],"mention_roles":[],"pinned":false,"mention_everyone":false,"tts":false,"timestamp":"2026-01-01T00:00:00Z","flags":0,"components":[]}"#;
    let r200_msg = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{msg_body}",
        msg_body.len()
    );
    let r204_del = "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n".to_owned();

    let (base_url, captured, server) =
        spawn_mock_server(vec![r429, r200_gw, r200_msg, r204_del]).await;

    let transport = ReqwestTransport::builder("test_bot_token")
        .base_url(base_url)
        .ratelimit(RateLimiterConfig {
            safety_margin_ms: 0,
            ..RateLimiterConfig::default()
        })
        .build()
        .expect("build transport");
    let client = Client::new(transport);

    // 1. Automatic 429 retry succeeds transparently
    let gw = client
        .execute(GetBotGateway::new())
        .await
        .expect("gateway after 429 retry");
    assert_eq!(gw.0.shards, 2);

    // 2. Multipart payload_json + files[0]
    let msg = client
        .execute(
            CreateMessage::new(
                ChannelId::new(42),
                MessageCreateRequest {
                    content: Some(String::from("hi")),
                    ..Default::default()
                },
            )
            .file(
                DiscordFile::new("hello.txt", b"payload".to_vec()).with_content_type("text/plain"),
            ),
        )
        .await
        .expect("multipart send");
    assert_eq!(msg.0.content, "hi");

    // 3. Delete with X-Audit-Log-Reason
    client
        .execute(
            DeleteMessage::new(ChannelId::new(42), MessageId::new(9)).audit_log_reason("clean up"),
        )
        .await
        .expect("delete");

    let _ = server.await;
    let logs = captured.lock().await;
    assert_eq!(logs.len(), 4);
    assert!(
        logs[0].contains("authorization: Bot test_bot_token")
            || logs[0].contains("Authorization: Bot test_bot_token")
    );
    assert!(
        logs[2].contains("payload_json")
            && logs[2].contains("files[0]")
            && logs[2].contains("hello.txt")
    );
    assert!(
        logs[3]
            .to_ascii_lowercase()
            .contains("x-audit-log-reason: clean%20up")
    );
}
