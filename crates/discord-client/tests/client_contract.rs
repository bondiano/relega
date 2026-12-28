//! End-to-end client execution, multipart, path encoding, and error classification tests
//! for `relega-discord-client`.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_discord_client::requests::{
    AddMyMessageReaction, CreateMessage, DeleteMessage, GetBotGateway, UpdateMessage,
};
use relega_discord_client::{
    Client, ClientError, DiscordApiError, DiscordErrorKind, DiscordFile, MajorParam,
    PreparedRequest, RawResponse, RequestBody, SyncTransport, Transport, encode_path_segment,
};
use relega_discord_types::models::{MessageCreateRequest, MessageEditRequestPartial};
use relega_discord_types::{AuthMode, ChannelId, HttpMethod, MessageId, Patch};

#[derive(Clone, Default)]
struct MockTransport {
    captured: Arc<Mutex<Vec<PreparedRequest>>>,
    next_response: Arc<Mutex<Option<RawResponse>>>,
}

impl MockTransport {
    fn responding(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            captured: Arc::new(Mutex::new(Vec::new())),
            next_response: Arc::new(Mutex::new(Some(RawResponse {
                status,
                body: body.into(),
            }))),
        }
    }

    fn last_request(&self) -> PreparedRequest {
        self.captured
            .lock()
            .expect("lock")
            .last()
            .expect("at least one request")
            .clone()
    }
}

impl SyncTransport for MockTransport {
    type Error = String;

    fn send_sync(&self, request: PreparedRequest) -> Result<RawResponse, Self::Error> {
        self.captured.lock().expect("lock").push(request);
        Ok(self
            .next_response
            .lock()
            .expect("lock")
            .take()
            .unwrap_or(RawResponse {
                status: 204,
                body: Vec::new(),
            }))
    }
}

impl Transport for MockTransport {
    type Error = String;

    fn send(
        &self,
        request: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>> + Send {
        ready(self.send_sync(request))
    }
}

#[test]
fn create_message_json_and_multipart_prepare_correctly() {
    let channel = ChannelId::new(987_654_321);
    let body = MessageCreateRequest {
        content: Some(String::from("Hello Discord")),
        ..Default::default()
    };

    // JSON-only without files
    let transport = MockTransport::responding(
        200,
        br#"{"id":"1","type":0,"content":"Hello Discord","channel_id":"987654321","author":{"id":"2","username":"bot","discriminator":"0","global_name":null,"avatar":null,"public_flags":0,"flags":0},"attachments":[],"embeds":[],"mentions":[],"mention_roles":[],"pinned":false,"mention_everyone":false,"tts":false,"timestamp":"2026-01-01T00:00:00Z","flags":0,"components":[]}"#.to_vec(),
    );
    let client = Client::new(transport.clone());
    let resp = client
        .execute_sync(CreateMessage::new(channel, body.clone()))
        .expect("create message");
    assert_eq!(resp.0.content, "Hello Discord");
    let req = transport.last_request();
    assert_eq!(req.operation_id, "create_message");
    assert_eq!(req.method, HttpMethod::Post);
    assert_eq!(req.route_template, "/channels/{channel_id}/messages");
    assert_eq!(req.path, "/channels/987654321/messages");
    assert_eq!(req.major_param, MajorParam::Channel(channel.snowflake()));
    assert_eq!(req.auth, AuthMode::Bot);
    assert!(!req.is_idempotent);
    assert!(matches!(req.body, RequestBody::Json(_)));

    // Multipart with attachment file
    let mp_transport = MockTransport::responding(
        200,
        br#"{"id":"2","type":0,"content":"Hello Discord","channel_id":"987654321","author":{"id":"2","username":"bot","discriminator":"0","global_name":null,"avatar":null,"public_flags":0,"flags":0},"attachments":[],"embeds":[],"mentions":[],"mention_roles":[],"pinned":false,"mention_everyone":false,"tts":false,"timestamp":"2026-01-01T00:00:00Z","flags":0,"components":[]}"#.to_vec(),
    );
    let mp_client = Client::new(mp_transport.clone());
    let _ = mp_client
        .execute_sync(
            CreateMessage::new(channel, body)
                .file(DiscordFile::new("note.txt", b"hi").with_content_type("text/plain")),
        )
        .expect("multipart create message");
    let mp_req = mp_transport.last_request();
    match mp_req.body {
        RequestBody::Multipart {
            payload_json,
            files,
        } => {
            assert!(payload_json.is_some());
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].filename, "note.txt");
            assert_eq!(files[0].content_type.as_deref(), Some("text/plain"));
        }
        other => panic!("expected multipart body, got {other:?}"),
    }
}

#[test]
fn delete_edit_reaction_and_gateway_bot_metadata() {
    let channel = ChannelId::new(10);
    let message = MessageId::new(20);

    // DeleteMessage carries X-Audit-Log-Reason and returns () on 204
    let transport = MockTransport::responding(204, Vec::new());
    let client = Client::new(transport.clone());
    client
        .execute_sync(DeleteMessage::new(channel, message).audit_log_reason("spam cleanup"))
        .expect("delete");
    let del_req = transport.last_request();
    assert!(del_req.is_idempotent);
    assert_eq!(del_req.audit_log_reason.as_deref(), Some("spam cleanup"));
    assert_eq!(del_req.path, "/channels/10/messages/20");

    // UpdateMessage uses three-state Patch::Clear
    let edit_t = MockTransport::responding(204, Vec::new());
    let _ = Client::new(edit_t.clone()).execute_sync(UpdateMessage::new(
        channel,
        message,
        MessageEditRequestPartial {
            content: Patch::Clear,
            ..Default::default()
        },
    ));
    let edit_req = edit_t.last_request();
    assert_eq!(edit_req.method, HttpMethod::Patch);
    if let RequestBody::Json(bytes) = edit_req.body {
        assert_eq!(bytes, br#"{"content":null}"#);
    } else {
        panic!("expected json patch body");
    }

    // AddMyMessageReaction percent-encodes Unicode emoji segment
    let react_t = MockTransport::responding(204, Vec::new());
    Client::new(react_t.clone())
        .execute_sync(AddMyMessageReaction::new(channel, message, "🔥"))
        .expect("reaction");
    assert_eq!(
        react_t.last_request().path,
        format!(
            "/channels/10/messages/20/reactions/{}/@me",
            encode_path_segment("🔥")
        )
    );

    // GetBotGateway decodes session_start_limit
    let gw_t = MockTransport::responding(
        200,
        br#"{"url":"wss://gateway.discord.gg","shards":4,"session_start_limit":{"total":1000,"remaining":998,"reset_after":14400000,"max_concurrency":1}}"#.to_vec(),
    );
    let gw = Client::new(gw_t)
        .execute_sync(GetBotGateway::default())
        .expect("gateway bot");
    assert_eq!(gw.0.shards, 4);
    assert_eq!(gw.0.session_start_limit.max_concurrency, 1);
}

#[test]
fn non_2xx_errors_parse_rate_limit_and_invalid_request_classification() {
    let t = MockTransport::responding(
        429,
        br#"{"message":"You are being rate limited.","retry_after":1.25,"global":true}"#.to_vec(),
    );
    let err = Client::new(t)
        .execute_sync(GetBotGateway::new())
        .expect_err("must fail with 429");
    match err {
        ClientError::Api(api) => {
            assert_eq!(api.status, 429);
            assert_eq!(api.kind(), DiscordErrorKind::RateLimited);
            assert_eq!(api.retry_after, Some(1.25));
            assert!(api.global);
            assert!(api.is_retryable());
            assert!(api.counts_as_invalid_request());
        }
        other => panic!("unexpected error variant: {other:?}"),
    }

    let bad_req =
        DiscordApiError::from_raw(400, br#"{"code":50035,"message":"Invalid Form Body"}"#);
    assert_eq!(bad_req.kind(), DiscordErrorKind::BadRequest);
    assert!(!bad_req.is_retryable());
    assert!(!bad_req.counts_as_invalid_request());
}
