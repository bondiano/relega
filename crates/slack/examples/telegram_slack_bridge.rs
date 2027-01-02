//! Local runnable Telegram <-> Slack support bridge prototype (`M07`) backed by SQLite
//! (`SqliteDurableHost`) and simulated Telegram/Slack APIs (zero live tokens required).
//!
//! Run with:
//! ```bash
//! cargo run --locked -p relega-slack --features omni --example telegram_slack_bridge
//! ```

use std::error::Error;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use relega_omni::{
    BindingVisibility, CaseParticipant, ChannelId, ChannelPeer, ChatBinding, IntegrationId,
    OmniFuture, OmniKey, OmniPushSink, OmniReply, OrganizationId, ParticipantAccess,
    ParticipantRole, PushDeliveryStatus, RemoteMessageRef, SupportCaseHost, SupportCommand,
    SupportDeliveryWorker, ThreadKey,
};
use relega_slack::{
    SlackAppToken, SlackChannelAdapter, SlackClient, SlackError, SlackFuture, SlackTransport,
};
use relega_sqlite::SqliteDurableHost;
use relega_storage::DynDurableHost;
use serde_json::{Value, json};

#[derive(Default)]
struct SimulatedSlackApi {
    log: Mutex<Vec<String>>,
    seq: AtomicU64,
}

impl SlackTransport for SimulatedSlackApi {
    fn post_json<'a>(
        &'a self,
        method: &'a str,
        body: &'a Value,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        let ch = body["channel"].as_str().unwrap_or("?");
        let th = body["thread_ts"].as_str().unwrap_or("-");
        let txt = body["text"].as_str().unwrap_or("");
        self.log.lock().expect("lock").push(format!(
            "[Slack {method}] channel={ch} thread={th} text={txt:?}"
        ));
        let ch_owned = ch.to_owned();
        Box::pin(async move {
            Ok(json!({
                "ok": true,
                "channel": ch_owned,
                "ts": format!("1700000200.{seq:06}")
            }))
        })
    }

    fn open_socket_mode<'a>(
        &'a self,
        _app_token: &'a SlackAppToken,
    ) -> SlackFuture<'a, Result<Value, SlackError>> {
        Box::pin(async { Ok(json!({ "ok": true, "url": "wss://simulated.local/socket" })) })
    }

    fn download_file<'a>(
        &'a self,
        _url: &'a str,
        _max_bytes: usize,
    ) -> SlackFuture<'a, Result<Vec<u8>, SlackError>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

struct SimulatedTelegramApi {
    log: Mutex<Vec<String>>,
    next_id: AtomicI64,
}

impl SimulatedTelegramApi {
    fn new() -> Self {
        Self {
            log: Mutex::new(Vec::new()),
            next_id: AtomicI64::new(9001),
        }
    }
}

impl OmniPushSink for SimulatedTelegramApi {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        let text = replies
            .first()
            .map_or_else(String::new, |r| format!("{r:?}"));
        self.log
            .lock()
            .expect("lock")
            .push(format!("[Telegram chat={}] {text}", peer.conversation_id));
        Box::pin(async { Ok(()) })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let summary = match replies.first() {
            Some(OmniReply::Text { text, options }) => format!(
                "[Telegram chat={} reply_to={:?}] text={:?}",
                peer.conversation_id,
                options.telegram.reply_to_message_id,
                text.to_plain_text()
            ),
            other => format!("[Telegram chat={}] {other:?}", peer.conversation_id),
        };
        self.log.lock().expect("lock").push(summary);
        let thread = peer.thread_id.clone();
        Box::pin(async move {
            PushDeliveryStatus::Delivered {
                remote_message_id: Some(id.to_string()),
                remote_thread_id: thread,
            }
        })
    }
}

#[tokio::main]
#[expect(
    clippy::too_many_lines,
    reason = "self-contained M07 Telegram <-> Slack SQLite mock-API demo spanning restart"
)]
async fn main() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("telegram_slack_bridge.db");
    let org = OrganizationId::try_new("org:acme")?;
    let int_tg = IntegrationId::try_new("int:tg-acme")?;
    let int_slack = IntegrationId::try_new("int:slack-acme")?;
    let case_key = OmniKey::shared_case("org:acme", "case-101");

    let slack_api = Arc::new(SimulatedSlackApi::default());
    let slack_adapter = Arc::new(SlackChannelAdapter::new(Arc::new(SlackClient::new(
        Arc::clone(&slack_api),
    ))));
    let tg_api = Arc::new(SimulatedTelegramApi::new());

    // Process 1: customer opens case in Telegram, operator claims it and adds internal note.
    {
        let sqlite = SqliteDurableHost::open(&db_path)?;
        let host = SupportCaseHost::new(DynDurableHost::new(sqlite), "demo-1", 1);
        let worker = SupportDeliveryWorker::new(host.clone());
        worker.register_integration_sink(int_tg.clone(), ChannelId::TELEGRAM, tg_api.clone());
        worker.register_integration_sink(
            int_slack.clone(),
            ChannelId::SLACK,
            slack_adapter.clone(),
        );

        let _ = host
            .submit(
                &case_key,
                "open",
                SupportCommand::OpenCase {
                    org_id: org.clone(),
                    case_id: String::from("case-101"),
                    client_account_id: String::from("acct:nora"),
                    subject: String::from("Invoice export stalled"),
                },
            )
            .await?;
        let _ = host
            .submit(
                &case_key,
                "op-ivan",
                SupportCommand::UpsertParticipant {
                    org_id: org.clone(),
                    participant: CaseParticipant {
                        org_id: org.clone(),
                        case_id: String::from("case-101"),
                        account_id: String::from("acct:ivan"),
                        role: ParticipantRole::Operator,
                        access: ParticipantAccess::Active,
                    },
                },
            )
            .await?;
        let _ = host
            .submit(
                &case_key,
                "bind-tg",
                SupportCommand::AttachBinding {
                    org_id: org.clone(),
                    binding: ChatBinding {
                        binding_id: String::from("bind:tg-nora"),
                        org_id: org.clone(),
                        integration_id: int_tg.clone(),
                        channel: ChannelId::TELEGRAM,
                        thread: ThreadKey::root("9001"),
                        visibility: BindingVisibility::ExternalClient,
                        owner_account_id: Some(String::from("acct:nora")),
                        active: true,
                    },
                },
            )
            .await?;
        let _ = host
            .submit(
                &case_key,
                "bind-slack",
                SupportCommand::AttachBinding {
                    org_id: org.clone(),
                    binding: ChatBinding {
                        binding_id: String::from("bind:slack-triage"),
                        org_id: org.clone(),
                        integration_id: int_slack.clone(),
                        channel: ChannelId::SLACK,
                        thread: ThreadKey::threaded("C-triage", "ts-1001"),
                        visibility: BindingVisibility::InternalStaff,
                        owner_account_id: Some(String::from("acct:ivan")),
                        active: true,
                    },
                },
            )
            .await?;

        let _ = host
            .submit(
                &case_key,
                "msg-1",
                SupportCommand::PostPublicReply {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:nora"),
                    message_id: String::from("msg-1"),
                    text: String::from("Monthly CSV export stopped at 40%."),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: Some(String::from("bind:tg-nora")),
                    origin_remote: Some(RemoteMessageRef {
                        integration_id: int_tg.clone(),
                        channel: ChannelId::TELEGRAM,
                        conversation_id: String::from("9001"),
                        thread_id: None,
                        remote_message_id: String::from("5001"),
                    }),
                    remote_event_id: Some(String::from("tg-upd-5001")),
                },
            )
            .await?;
        let _ = host
            .submit(
                &case_key,
                "assign",
                SupportCommand::Assign {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    assignee_account_id: String::from("acct:ivan"),
                    expected_version: None,
                },
            )
            .await?;
        let _ = host
            .submit(
                &case_key,
                "msg-2",
                SupportCommand::PostInternalNote {
                    org_id: org.clone(),
                    actor_account_id: String::from("acct:ivan"),
                    message_id: String::from("msg-2"),
                    text: String::from("Internal: check worker shard 3 queue."),
                    in_reply_to: None,
                    reply_to_remote: None,
                    origin_binding_id: None,
                    origin_remote: None,
                    remote_event_id: None,
                },
            )
            .await?;
        let _ = worker.drain_case(&case_key).await?;
    }

    // Process 2 (SQLite restart): operator replies publicly in Slack -> delivered to Telegram
    // replying to Telegram message_id 5001.
    let sqlite = SqliteDurableHost::open(&db_path)?;
    let host = SupportCaseHost::new(DynDurableHost::new(sqlite), "demo-2", 2);
    let worker = SupportDeliveryWorker::new(host.clone());
    worker.register_integration_sink(int_tg, ChannelId::TELEGRAM, tg_api.clone());
    worker.register_integration_sink(int_slack.clone(), ChannelId::SLACK, slack_adapter);

    let restored = host.load_case(&case_key).await?;
    let slack_ts = restored
        .remote_id_for_binding("msg-1", "bind:slack-triage")
        .ok_or("missing persisted Slack copy ts")?
        .to_owned();
    let _ = host
        .submit(
            &case_key,
            "msg-4",
            SupportCommand::PostPublicReply {
                org_id: org,
                actor_account_id: String::from("acct:ivan"),
                message_id: String::from("msg-4"),
                text: String::from("Your CSV export has resumed and finishes in 2 minutes."),
                in_reply_to: None,
                reply_to_remote: Some(RemoteMessageRef {
                    integration_id: int_slack,
                    channel: ChannelId::SLACK,
                    conversation_id: String::from("C-triage"),
                    thread_id: Some(String::from("ts-1001")),
                    remote_message_id: slack_ts,
                }),
                origin_binding_id: Some(String::from("bind:slack-triage")),
                origin_remote: None,
                remote_event_id: None,
            },
        )
        .await?;
    let _ = worker.drain_case(&case_key).await?;

    let final_case = host.load_case(&case_key).await?;
    println!(
        "Telegram <-> Slack SQLite prototype complete (db={})",
        db_path.display()
    );
    println!(
        "Customer visible messages: {:?}",
        final_case
            .visible_messages_for("acct:nora")
            .iter()
            .map(|m| &m.message_id)
            .collect::<Vec<_>>()
    );
    println!(
        "Operator visible messages: {:?}",
        final_case
            .visible_messages_for("acct:ivan")
            .iter()
            .map(|m| &m.message_id)
            .collect::<Vec<_>>()
    );
    for line in slack_api.log.lock().expect("lock").iter() {
        println!("{line}");
    }
    for line in tg_api.log.lock().expect("lock").iter() {
        println!("{line}");
    }
    Ok(())
}
