//! End-to-end integration tests for full MCP 2025-11-25 specification & OAuth 2.1 in `relega-mcp`:
//! - Resources & Resource Templates (`relega://actors/{key}` secret-redacted + custom resources)
//! - Prompts (`prompts/list`, `prompts/get` -> `relega_agent::ChatMessage`)
//! - Server->Client Elicitation routed through `HumanBridgeElicitationAdapter` (HITL)
//! - Strictly opt-in, allowlist- and budget-capped Sampling (`McpSamplingConfig`)
//! - OAuth 2.1 RFC 9728 `/.well-known/oauth-protected-resource`, `WWW-Authenticate` 401 header,
//!   PKCE S256, and live HTTP JWKS (`EdDSA`) token verification on Streamable HTTP.

#![expect(
    deprecated,
    reason = "tests MCP 2025-11-25 Sampling types marked deprecated per SEP-2577 in rmcp 3.17"
)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::routing::get;
use ed25519_dalek::SigningKey;
use http::StatusCode;
use pretty_assertions::assert_eq;
use relega_agent::{
    ChatMessage, LlmFuture, LlmProvider, LlmRequest, LlmResponse, ProviderError, TokenUsage,
    ToolContext,
};
use relega_mcp::{
    ActorInspectBridge, HumanBridge, HumanBridgeElicitationAdapter, HumanQuestionRequest,
    HumanQuestionResponse, Jwk, JwkSet, JwtClaims, McpActorToolSpec, McpClientPool,
    McpClientServerConfig, McpError, McpFuture, McpPromptArgument, McpPromptMessage, McpPromptSpec,
    McpResourceSpec, McpSamplingConfig, McpServerAuth, McpServerConfig, McpToolPolicy,
    McpTransportConfig, OAuth2JwksConfig, OAuth2JwksValidator, OAuthProtectedResourceMetadata,
    PkceChallenge, RelegaMcpServer, WELL_KNOWN_OAUTH_PROTECTED_RESOURCE, sign_eddsa_jwt,
};
use relega_omni::{ChannelPeer, OmniKey};
use rmcp::model::{CreateMessageRequestParams, ElicitationSchema, SamplingMessage};
use serde_json::{Map, Value, json};
use tokio::io::duplex;
use tokio::net::TcpListener;

struct DemoInspector;

impl ActorInspectBridge for DemoInspector {
    fn read_actor_state<'a>(
        &'a self,
        actor_key: &'a str,
    ) -> McpFuture<'a, Result<Option<Value>, McpError>> {
        let key = actor_key.to_owned();
        Box::pin(async move {
            if key == "acc:bob" {
                Ok(Some(json!({
                    "tier": "enterprise",
                    "api_key": "sk_live_secret_must_be_redacted",
                    "credits": 500
                })))
            } else {
                Ok(None)
            }
        })
    }

    fn list_actor_keys(&self) -> McpFuture<'_, Result<Vec<String>, McpError>> {
        Box::pin(async { Ok(vec![String::from("acc:bob")]) })
    }
}

struct JsonHumanBridge;

impl HumanBridge for JsonHumanBridge {
    fn ask_human(
        &self,
        request: HumanQuestionRequest,
    ) -> McpFuture<'_, Result<HumanQuestionResponse, McpError>> {
        Box::pin(async move {
            Ok(HumanQuestionResponse {
                approved: true,
                answer: json!({
                    "reason": "Confirmed by on-call engineer",
                    "prompt_seen": request.prompt
                })
                .to_string(),
                answered_by: String::from("tg:oncall"),
            })
        })
    }
}

struct ScriptedSamplingLlm(Mutex<VecDeque<LlmResponse>>);

impl LlmProvider for ScriptedSamplingLlm {
    fn provider_name(&self) -> &'static str {
        "scripted-sampling"
    }

    fn complete(&self, _request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {
        let next = self
            .0
            .lock()
            .expect("lock")
            .pop_front()
            .ok_or_else(|| ProviderError::Api {
                status: 500,
                message: String::from("sampling queue empty"),
                retry_after_ms: None,
            });
        Box::pin(async move { next })
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end duplex MCP test verifying Resources, Prompts, Elicitation via HumanBridge, and opt-in budget-capped Sampling"
)]
async fn mcp_resources_prompts_elicitation_and_budget_capped_sampling() {
    let server = RelegaMcpServer::new(McpServerConfig::default().allow_mutations(true))
        .with_inspector(Arc::new(DemoInspector))
        .register_resource(
            McpResourceSpec {
                uri: String::from("relega://docs/runbook"),
                name: String::from("runbook"),
                description: Some(String::from("Incident runbook")),
                mime_type: Some(String::from("text/markdown")),
            },
            |_uri| async { Ok(String::from("# Runbook\nCheck outbox first.")) },
        )
        .register_prompt(
            McpPromptSpec {
                name: String::from("triage_incident"),
                description: Some(String::from("Generate an incident triage prompt")),
                arguments: vec![McpPromptArgument {
                    name: String::from("service"),
                    description: Some(String::from("Service name")),
                    required: true,
                }],
            },
            |args| async move {
                let svc = args
                    .get("service")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                Ok(vec![
                    McpPromptMessage::user(format!("Triage alerts for {svc}.")),
                    McpPromptMessage::assistant(format!("Inspecting {svc} actors now.")),
                ])
            },
        )
        .register_peer_tool(
            McpActorToolSpec {
                name: String::from("confirm_deploy"),
                description: String::from("Ask human via MCP Elicitation before deploy"),
                input_schema: json!({"type": "object"}),
                read_only: true,
            },
            |_args, peer_ctx| async move {
                let schema = ElicitationSchema::builder()
                    .required_string("reason")
                    .build()
                    .map_err(|err| McpError::Protocol(err.to_string()))?;
                let res = peer_ctx
                    .elicit_form("Confirm production deploy?", schema)
                    .await?;
                Ok(json!({
                    "action": format!("{:?}", res.action),
                    "content": res.content,
                }))
            },
        )
        .register_peer_tool(
            McpActorToolSpec {
                name: String::from("summarize_via_client"),
                description: String::from("Ask client LLM via MCP Sampling"),
                input_schema: json!({
                    "type": "object",
                    "properties": { "text": { "type": "string" } }
                }),
                read_only: true,
            },
            |args, peer_ctx| async move {
                let text = args
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("empty")
                    .to_owned();
                let params = CreateMessageRequestParams::new(
                    vec![SamplingMessage::user_text(format!("Summarize: {text}"))],
                    128,
                );
                let sampled = peer_ctx.request_sampling(params).await?;
                Ok(json!({
                    "model": sampled.model,
                    "reply": format!("{:?}", sampled.message.content),
                }))
            },
        );

    let (client_io, server_io) = duplex(128 * 1024);
    let srv_task = tokio::spawn(async move {
        let svc = server
            .serve_transport(server_io)
            .await
            .expect("serve duplex");
        let _ = svc.waiting().await;
    });

    let sampling_llm = Arc::new(ScriptedSamplingLlm(Mutex::new(VecDeque::from([
        LlmResponse {
            content: Some(String::from("TL;DR: all systems nominal")),
            usage: TokenUsage {
                input_tokens: 25,
                output_tokens: 10,
                estimated_cost_microdollars: 80,
                ..TokenUsage::default()
            },
            ..LlmResponse::default()
        },
        LlmResponse {
            content: Some(String::from("Second call must never run")),
            ..LlmResponse::default()
        },
    ]))));
    let sampling_cfg = Arc::new(
        McpSamplingConfig::new(sampling_llm, "sampling-mini")
            .allow_server("ops")
            .with_max_requests(1)
            .with_max_tokens(500),
    );
    let elicitation = Arc::new(HumanBridgeElicitationAdapter::new(
        Arc::new(JsonHumanBridge),
        "acc:oncall",
        10,
    ));

    let pool = McpClientPool::new()
        .with_sampling(Arc::clone(&sampling_cfg))
        .with_elicitation_handler(elicitation);
    let cfg = McpClientServerConfig::streamable_http("ops", "http://unused.local/mcp")
        .with_policy(McpToolPolicy::AllowAll);
    let tools_count = pool
        .connect_with_transport(cfg, "duplex", client_io)
        .await
        .expect("connect");
    assert_eq!(tools_count, 3);

    // 1. Resources + Templates + secret redaction on relega://actors/acc:bob
    let resources = pool.list_resources("ops").await.expect("list resources");
    assert!(resources.iter().any(|r| r.uri == "relega://docs/runbook"));
    assert!(resources.iter().any(|r| r.uri == "relega://actors/acc:bob"));

    let templates = pool
        .list_resource_templates("ops")
        .await
        .expect("list templates");
    assert!(
        templates
            .iter()
            .any(|t| t.uri_template == "relega://actors/{key}")
    );

    let runbook = pool
        .read_resource_text("ops", "relega://docs/runbook")
        .await
        .expect("read runbook");
    assert!(runbook.contains("Check outbox first."));

    let bob_json = pool
        .read_resource_text("ops", "relega://actors/acc:bob")
        .await
        .expect("read actor resource");
    assert!(bob_json.contains("\"credits\":500"));
    assert!(bob_json.contains("[REDACTED]"));
    assert!(!bob_json.contains("sk_live_secret_must_be_redacted"));

    // 2. Prompts bridged directly into relega_agent::ChatMessage
    let prompts = pool.list_prompts("ops").await.expect("list prompts");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].name, "triage_incident");

    let mut prompt_args = Map::new();
    prompt_args.insert(
        String::from("service"),
        Value::String(String::from("billing")),
    );
    let chat_msgs = pool
        .get_prompt_messages("ops", "triage_incident", Some(prompt_args))
        .await
        .expect("get prompt");
    assert_eq!(chat_msgs.len(), 2);
    assert!(
        matches!(&chat_msgs[0], ChatMessage::User { .. })
            && chat_msgs[0].text_content().contains("billing")
    );
    assert!(
        matches!(&chat_msgs[1], ChatMessage::Assistant { content: Some(c), .. } if c.contains("billing"))
    );

    // 3. Elicitation round-trip: server tool -> peer.create_elicitation -> HumanBridge -> result
    let bridged = pool.bridged_tools();
    let peer = ChannelPeer::web("ops", "admin");
    let tool_ctx = ToolContext {
        run_id: String::from("r1"),
        step_id: String::from("s1"),
        actor_key: OmniKey::per_channel(&peer),
        peer,
        traceparent: None,
        approval_audit: None,
    };

    let elicit_tool = bridged
        .iter()
        .find(|t| t.schema().name == "ops.confirm_deploy")
        .expect("confirm_deploy tool");
    let elicit_out = elicit_tool
        .execute(&tool_ctx, json!({}))
        .await
        .expect("elicitation succeeds");
    assert!(elicit_out.content.contains("Accept"));
    assert!(elicit_out.content.contains("Confirmed by on-call engineer"));

    // 4. Budget-capped Sampling: 1st call succeeds, 2nd call hits max_requests=1 fail-closed!
    let sample_tool = bridged
        .iter()
        .find(|t| t.schema().name == "ops.summarize_via_client")
        .expect("summarize tool");
    let first_sample = sample_tool
        .execute(&tool_ctx, json!({"text": "cluster healthy"}))
        .await
        .expect("first sampling succeeds");
    assert!(first_sample.content.contains("TL;DR: all systems nominal"));
    let usage = sampling_cfg.usage();
    assert_eq!(usage.requests_used, 1);
    assert_eq!(usage.tokens_used, 35);
    assert_eq!(usage.cost_microdollars_used, 80);

    let second_sample = sample_tool
        .execute(&tool_ctx, json!({"text": "exceeds budget"}))
        .await;
    assert!(
        second_sample.is_err(),
        "second sampling request must be rejected by max_requests=1 cap"
    );

    srv_task.abort();
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "verifies RFC 9728 discovery metadata, 401 WWW-Authenticate header, live remote JWKS fetch, and EdDSA JWT authentication on Streamable HTTP"
)]
async fn mcp_oauth2_rfc9728_metadata_and_remote_jwks_eddsa_auth() {
    // 1. Spin up a local OAuth 2.1 JWKS endpoint serving an Ed25519 public key.
    let signing_key = SigningKey::from_bytes(&[42u8; 32]);
    let jwks = JwkSet::new([Jwk::from_ed25519_verifying_key(
        "key-2026",
        &signing_key.verifying_key(),
    )]);
    let jwks_router = axum::Router::new().route(
        "/jwks.json",
        get({
            let jwks = jwks.clone();
            move || {
                let jwks = jwks.clone();
                async move { axum::Json(jwks) }
            }
        }),
    );
    let jwks_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind jwks");
    let jwks_addr = jwks_listener.local_addr().expect("jwks addr");
    let jwks_task = tokio::spawn(async move {
        let _ = axum::serve(jwks_listener, jwks_router).await;
    });

    // 2. Bind MCP server first so we know its canonical resource URL.
    let mcp_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mcp");
    let mcp_addr = mcp_listener.local_addr().expect("mcp addr");
    let resource_url = format!("http://{mcp_addr}/mcp");
    let issuer = format!("http://{jwks_addr}");

    let validator = OAuth2JwksValidator::from_jwks_url(
        format!("{issuer}/jwks.json"),
        OAuth2JwksConfig::default()
            .with_issuer(&issuer)
            .with_audience(&resource_url)
            .with_required_scopes(vec![String::from("mcp:read")]),
    )
    .expect("validator");

    let metadata = OAuthProtectedResourceMetadata::new(&resource_url, vec![issuer.clone()])
        .with_scopes(vec![String::from("mcp:read"), String::from("mcp:tools")]);

    let server = RelegaMcpServer::new(
        McpServerConfig::default()
            .with_auth(McpServerAuth::oauth2_jwks(validator))
            .with_oauth_metadata(metadata.clone()),
    )
    .with_inspector(Arc::new(DemoInspector));

    let mcp_router = server.axum_router("/mcp");
    let mcp_task = tokio::spawn(async move {
        let _ = axum::serve(mcp_listener, mcp_router).await;
    });

    let http = reqwest::Client::new();

    // 3. Public RFC 9728 Protected Resource Metadata succeeds WITHOUT auth.
    let meta_url = format!("http://{mcp_addr}{WELL_KNOWN_OAUTH_PROTECTED_RESOURCE}");
    let meta_resp = http.get(&meta_url).send().await.expect("get metadata");
    assert_eq!(meta_resp.status(), StatusCode::OK);
    let parsed_meta: OAuthProtectedResourceMetadata =
        serde_json::from_slice(&meta_resp.bytes().await.expect("meta bytes")).expect("meta json");
    assert_eq!(parsed_meta, metadata);

    // 4. Unauthenticated /mcp returns 401 with WWW-Authenticate pointing at metadata!
    let unauth = http
        .post(&resource_url)
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .expect("unauth");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);
    let www = unauth
        .headers()
        .get("www-authenticate")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        www.contains(&meta_url),
        "expected RFC 9728 resource_metadata in WWW-Authenticate, got `{www}`"
    );

    // 5. Verify PKCE S256 helper builds compliant authorize URL.
    let pkce = PkceChallenge::generate();
    let auth_url = pkce.build_authorize_url(
        &format!("{issuer}/authorize"),
        "relega-agent",
        "http://127.0.0.1:9999/cb",
        &["mcp:read"],
        "nonce-1",
        Some(&resource_url),
    );
    assert!(auth_url.contains("code_challenge_method=S256"));
    assert!(auth_url.contains(&pkce.code_challenge().to_owned()));

    // 6. Mint a valid EdDSA JWT and connect McpClientPool over real Streamable HTTP!
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    let claims = JwtClaims {
        sub: Some(String::from("user-42")),
        iss: Some(issuer.clone()),
        aud: Some(Value::String(resource_url.clone())),
        exp: Some(now + 300),
        scope: Some(String::from("mcp:read mcp:tools")),
        ..JwtClaims::default()
    };
    let jwt = sign_eddsa_jwt(Some("key-2026"), &claims, &signing_key).expect("sign jwt");

    let mut cfg = McpClientServerConfig::streamable_http("oauth_srv", &resource_url);
    if let McpTransportConfig::StreamableHttp {
        ref mut extra_headers,
        ..
    } = cfg.transport
    {
        extra_headers.insert(String::from("Authorization"), format!("Bearer {jwt}"));
    }
    let pool = McpClientPool::new();
    let discovered = pool
        .connect(cfg)
        .await
        .expect("connect with EdDSA OAuth JWT");
    assert_eq!(discovered, 1);

    let bob = pool
        .read_resource_text("oauth_srv", "relega://actors/acc:bob")
        .await
        .expect("read actor resource over OAuth2 Streamable HTTP");
    assert!(bob.contains("\"tier\":\"enterprise\""));
    assert!(!bob.contains("sk_live_secret_must_be_redacted"));

    // 7. Missing required scope JWT is rejected with 401!
    let bad_claims = JwtClaims {
        sub: Some(String::from("user-42")),
        iss: Some(issuer),
        aud: Some(Value::String(resource_url.clone())),
        exp: Some(now + 300),
        scope: Some(String::from("unrelated:scope")),
        ..JwtClaims::default()
    };
    let bad_jwt = sign_eddsa_jwt(Some("key-2026"), &bad_claims, &signing_key).expect("sign bad");
    let rejected = http
        .post(&resource_url)
        .header("Authorization", format!("Bearer {bad_jwt}"))
        .json(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .send()
        .await
        .expect("send bad scope");
    assert_eq!(rejected.status(), StatusCode::UNAUTHORIZED);

    mcp_task.abort();
    jwks_task.abort();
}
