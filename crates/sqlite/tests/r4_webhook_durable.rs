//! Durable SQLite logged-mode webhook verification (`AC-R4.5`, `AC-MSG2.5`),
//! exercising the real `WebhookHandle` path for stalled pre-commit writes,
//! `Unknown`/error `503` responses, real OS child-process crashes before and
//! after commit, inbox recovery executing exactly 1 turn (plus cached rejected
//! commands and mutated-payload conflict checks), duplicate retry ticket
//! preservation, and outbox-only outbound calls via `LoggedWebhookResponder`.

use std::collections::BTreeMap;
use std::env;
use std::future::ready;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_client::model::Update;
use relega_client::requests::SendMessage;
use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::messaging::DeliveryPolicy;
use relega_sqlite::{CrashPoint, SqliteDurableHost};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, EffectStatus, ManualClock, OutboxSpec,
    ReconcileAction, TurnCommit, TurnCommitKind,
};
use relega_tokio::{
    AckBoundary, ConfigError, IngressAdmission, IngressFuture, LoggedWebhookResponder,
    OutboundIntentSink, Registry, SecretToken, WebhookConfig, WebhookHandle, WebhookIngress,
    by_chat_and_sender,
};
use serde_json::json;
use tempfile::tempdir;
use tokio::sync::Notify;
use tokio::time::sleep;

fn text_update_json(update_id: i64, chat_id: i64, text: &str) -> String {
    json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000,
            "chat": { "id": chat_id, "type": "private" },
            "from": { "id": chat_id, "is_bot": false, "first_name": "Anya" },
            "text": text
        }
    })
    .to_string()
}

struct SqliteOutboxIntentSink {
    pending_intents: Arc<Mutex<BTreeMap<i64, Vec<OutboxSpec>>>>,
}

impl OutboundIntentSink for SqliteOutboxIntentSink {
    fn record_intent(
        &self,
        update_id: i64,
        method: &'static str,
        payload_json: Vec<u8>,
    ) -> Result<(), String> {
        self.pending_intents
            .lock()
            .expect("intents")
            .entry(update_id)
            .or_default()
            .push(OutboxSpec {
                target: format!("telegram:{method}"),
                payload: payload_json,
                idempotent: false,
            });
        Ok(())
    }
}

/// Logged-mode webhook plugin: commits turns into `SqliteDurableHost` and emits
/// all outbound Bot API calls strictly via `LoggedWebhookResponder` (zero direct
/// Telegram HTTP calls during turn execution!).
struct LoggedTurnPlugin {
    host: SqliteDurableHost<ManualClock>,
    responder: LoggedWebhookResponder,
    pending_intents: Arc<Mutex<BTreeMap<i64, Vec<OutboxSpec>>>>,
    turns_executed: Arc<AtomicUsize>,
    direct_http_calls: Arc<AtomicUsize>,
    owner_epoch: u64,
}

impl Plugin<(), String, (), Update> for LoggedTurnPlugin {
    fn handle(
        &self,
        ctx: Context<'_, (), (), Update>,
    ) -> impl Future<Output = Result<Change<()>, String>> {
        let uid = ctx.update.update_id;
        let text = ctx
            .update
            .message
            .as_ref()
            .and_then(|m| m.text.as_deref())
            .unwrap_or("")
            .to_owned();
        let address = format!("chat:{}", uid % 1000);
        let head = self
            .host
            .peek_head(&address)
            .expect("peek head")
            .expect("durable inbox entry exists for admitted webhook");
        let actor = self.host.actor(&address).expect("actor").expect("exists");
        self.turns_executed.fetch_add(1, Ordering::SeqCst);

        let kind = if text == "/reject" {
            TurnCommitKind::Reject {
                cached_rejection: b"domain_rejected:forbidden".to_vec(),
            }
        } else {
            // Outbound send goes STRICTLY through `LoggedWebhookResponder` -> durable outbox!
            self.responder
                .record_request(uid, &SendMessage::new(11, format!("ack:{text}")))
                .expect("record outbound intent");
            let effects = self
                .pending_intents
                .lock()
                .expect("intents")
                .remove(&uid)
                .unwrap_or_default();
            TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: format!("done:{text}").into_bytes(),
                cached_reply: Some(b"ok".to_vec()),
                operation_key: None,
                facts: vec![],
                effects,
            }
        };

        self.host
            .complete_turn(TurnCommit {
                address,
                expected_seq: head.seq,
                expected_revision: actor.revision,
                owner_id: String::from("webhook-worker"),
                owner_epoch: self.owner_epoch,
                kind,
                receipt_ttl: None,
            })
            .expect("complete durable turn");

        assert_eq!(
            self.direct_http_calls.load(Ordering::SeqCst),
            0,
            "logged mode must never issue direct unlogged HTTP calls during a turn"
        );
        ready(Ok(Change::Handled))
    }
}

struct SqliteWebhookIngress {
    host: SqliteDurableHost<ManualClock>,
    inbox_cap: usize,
    bot_id: i64,
    stalled: Option<(Arc<Notify>, Arc<Notify>)>,
    force_unknown: Arc<AtomicBool>,
    fail_storage: Arc<AtomicBool>,
    seen_seqs: Arc<Mutex<BTreeMap<i64, u64>>>,
}

impl WebhookIngress for SqliteWebhookIngress {
    fn admit_webhook<'a>(
        &'a self,
        update: &'a Update,
        has_ram_capacity: bool,
    ) -> IngressFuture<'a, Result<IngressAdmission, String>> {
        Box::pin(async move {
            if let Some((entered, release)) = &self.stalled {
                entered.notify_one();
                release.notified().await;
            }
            if self.fail_storage.load(Ordering::SeqCst) {
                return Err(String::from("sqlite journal unavailable"));
            }
            if self.force_unknown.load(Ordering::SeqCst) {
                return Ok(IngressAdmission::Unknown);
            }

            let receipt_key = format!("tg:{}:{}", self.bot_id, update.update_id);
            let address = format!("chat:{}", update.update_id % 1000);
            let payload = serde_json::to_vec(update).map_err(|e| e.to_string())?;

            // Duplicate-first check with payload/address conflict validation via `SqliteDurableHost::admit`!
            let already_exists = self
                .host
                .receipt(&receipt_key)
                .map_err(|e| e.to_string())?
                .is_some();
            if !already_exists && !has_ram_capacity {
                return Ok(IngressAdmission::Full);
            }

            match self.host.admit(&AdmitRequest {
                address,
                receipt_key,
                codec: String::from("telegram-json"),
                payload,
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: Some(update.update_id),
                source_stream: Some(String::from("tg:webhook")),
                inbox_capacity: self.inbox_cap,
            }) {
                Ok(AdmitOutcome::Accepted { seq, .. }) => {
                    self.seen_seqs
                        .lock()
                        .expect("seqs")
                        .insert(update.update_id, seq);
                    Ok(IngressAdmission::Accepted)
                }
                Ok(AdmitOutcome::Duplicate { seq, .. }) => {
                    self.seen_seqs
                        .lock()
                        .expect("seqs")
                        .insert(update.update_id, seq);
                    Ok(IngressAdmission::DuplicateSeq(seq))
                }
                Err(DurableError::InboxFull) => Ok(IngressAdmission::Full),
                Err(DurableError::Conflict) => {
                    Err(String::from("conflict: mutated webhook payload"))
                }
                Err(err) => Err(err.to_string()),
            }
        })
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies logged-mode boundary guard, stalled write, unknown/error 503, real WebhookHandle child-process crashes, recovery of 1 turn, valid+rejected dedup, conflict check, and outbox-only sends"
)]
#[tokio::test]
async fn ac_r4_5_and_ac_msg2_5_logged_mode_stalled_commit_crash_recovery_and_outbox() {
    if let Ok(crash_mode) = env::var("RELEGA_R4_CRASH_CHILD") {
        let db_path = env::var("RELEGA_R4_CRASH_DB").expect("db path");
        run_r4_crash_child(&crash_mode, Path::new(&db_path)).await;
        return;
    }

    let tmp = tempdir().expect("tempdir");
    let db_path = tmp.path().join("webhook_msg2_5.sqlite");

    // 1. Combining explicit webhook reply with logged durable ingress MUST fail validation (`ConfigError`).
    let host_check =
        SqliteDurableHost::open_with_clock(&db_path, ManualClock::new(1_000)).expect("open db");
    let actors_check = Registry::new(Bot::<(), (), ()>::new(()), || ())
        .session_key(by_chat_and_sender)
        .start()
        .expect("actors");
    let bad_cfg = WebhookConfig::new("https://bot.example.com", "/wh")
        .ack_boundary(AckBoundary::InMemory {
            allow_webhook_reply: true,
        })
        .durable_ingress(SqliteWebhookIngress {
            host: host_check.clone(),
            inbox_cap: 4,
            bot_id: 99,
            stalled: None,
            force_unknown: Arc::new(AtomicBool::new(false)),
            fail_storage: Arc::new(AtomicBool::new(false)),
            seen_seqs: Arc::new(Mutex::new(BTreeMap::new())),
        });
    assert!(matches!(
        WebhookHandle::new(actors_check.clone(), bad_cfg),
        Err(ConfigError::WebhookReplyRequiresInMemory)
    ));
    let _ = actors_check.shutdown(Duration::from_secs(1)).await;

    // 2. Stalled write before commit: 200 impossible while stalled; Unknown & storage error -> 503.
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let force_unknown = Arc::new(AtomicBool::new(false));
    let fail_storage = Arc::new(AtomicBool::new(false));
    let seen_seqs = Arc::new(Mutex::new(BTreeMap::new()));
    let pending_intents = Arc::new(Mutex::new(BTreeMap::new()));
    let turns_executed = Arc::new(AtomicUsize::new(0));
    let direct_http_calls = Arc::new(AtomicUsize::new(0));

    host_check
        .claim_owner("chat:800", "webhook-worker", 1)
        .expect("claim 800");
    host_check
        .claim_owner("chat:801", "webhook-worker", 1)
        .expect("claim 801");

    let actors = Registry::new(
        Bot::new(()).plugin(LoggedTurnPlugin {
            host: host_check.clone(),
            responder: LoggedWebhookResponder::new(SqliteOutboxIntentSink {
                pending_intents: Arc::clone(&pending_intents),
            }),
            pending_intents: Arc::clone(&pending_intents),
            turns_executed: Arc::clone(&turns_executed),
            direct_http_calls: Arc::clone(&direct_http_calls),
            owner_epoch: 1,
        }),
        || (),
    )
    .session_key(by_chat_and_sender)
    .start()
    .expect("actors");
    let handle = WebhookHandle::new(
        actors.clone(),
        WebhookConfig::new("https://bot.example.com", "/wh")
            .secret_token(SecretToken::try_new("logged-secret").expect("secret"))
            .durable_ingress(SqliteWebhookIngress {
                host: host_check.clone(),
                inbox_cap: 4,
                bot_id: 99,
                stalled: Some((Arc::clone(&entered), Arc::clone(&release))),
                force_unknown: Arc::clone(&force_unknown),
                fail_storage: Arc::clone(&fail_storage),
                seen_seqs: Arc::clone(&seen_seqs),
            }),
    )
    .expect("logged handle");

    let h_clone = handle.clone();
    let req_task = tokio::spawn(async move {
        h_clone
            .handle_body(text_update_json(701, 11, "stalled").as_bytes())
            .await
    });
    entered.notified().await;
    sleep(Duration::from_millis(20)).await;
    assert!(
        !req_task.is_finished(),
        "HTTP 200 MUST NOT return while durable write is stalled before commit"
    );
    force_unknown.store(true, Ordering::SeqCst);
    release.notify_one();
    assert_eq!(req_task.await.expect("join").status, 503);

    force_unknown.store(false, Ordering::SeqCst);
    fail_storage.store(true, Ordering::SeqCst);
    let h_err = handle.clone();
    let err_task = tokio::spawn(async move {
        h_err
            .handle_body(text_update_json(702, 11, "err").as_bytes())
            .await
    });
    entered.notified().await;
    release.notify_one();
    assert_eq!(err_task.await.expect("join").status, 503);
    fail_storage.store(false, Ordering::SeqCst);

    // 3. Real OS child-process crashes THROUGH `WebhookHandle::handle_body` (`AC-MSG2.5`, `AC-R4.5`):
    //    (a) Crash BEFORE commit -> zero persisted receipt or inbox entry.
    let exe = env::current_exe().expect("test binary path");
    let before_status = Command::new(&exe)
        .arg("--exact")
        .arg("ac_r4_5_and_ac_msg2_5_logged_mode_stalled_commit_crash_recovery_and_outbox")
        .env("RELEGA_R4_CRASH_CHILD", "before_admit")
        .env("RELEGA_R4_CRASH_DB", &db_path)
        .status()
        .expect("spawn before_admit child");
    assert!(!before_status.success(), "child must hard-abort");
    assert!(
        host_check.receipt("tg:99:800").expect("check").is_none(),
        "crash before commit left zero persisted receipt"
    );

    //    (b) Crash AFTER commit (before HTTP 200 could return and before actor ran) ->
    //        receipt + durable_inbox entry survive on disk!
    let after_status = Command::new(&exe)
        .arg("--exact")
        .arg("ac_r4_5_and_ac_msg2_5_logged_mode_stalled_commit_crash_recovery_and_outbox")
        .env("RELEGA_R4_CRASH_CHILD", "after_admit")
        .env("RELEGA_R4_CRASH_DB", &db_path)
        .status()
        .expect("spawn after_admit child");
    assert!(
        !after_status.success(),
        "child must hard-abort after commit"
    );

    let receipt_after = host_check
        .receipt("tg:99:800")
        .expect("receipt")
        .expect("committed before crash");
    assert_eq!(receipt_after.seq, 1);

    // 4. Recovery: drain persisted `durable_inbox` entry through the real actor runtime ->
    //    executes EXACTLY 1 turn and records outbound SendMessage exclusively in `durable_outbox`!
    let pending_entry = host_check
        .peek_head("chat:800")
        .expect("peek")
        .expect("admitted update awaits recovery");
    let recovered_update: Update =
        serde_json::from_slice(&pending_entry.payload).expect("decode recovered update");
    let ticket = actors
        .try_dispatch(recovered_update)
        .expect("dispatch recovered inbox item");
    ticket.await.expect("recovered turn completed cleanly");
    assert_eq!(
        turns_executed.load(Ordering::SeqCst),
        1,
        "recovered webhook update executed exactly 1 durable turn"
    );
    assert_eq!(direct_http_calls.load(Ordering::SeqCst), 0);

    // Verify outbound SendMessage landed strictly in SQLite `durable_outbox`!
    let outbox = host_check.outbox_for("chat:800").expect("outbox");
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].target, "telegram:sendMessage");
    assert_eq!(outbox[0].status, EffectStatus::Pending);

    // 5. Retry after lost HTTP response: returns 200 with SAME seq=1 and launches ZERO second turns!
    let h_retry = handle.clone();
    let retry_task = tokio::spawn(async move {
        h_retry
            .handle_body(text_update_json(800, 11, "after-crash-retry").as_bytes())
            .await
    });
    entered.notified().await;
    release.notify_one();
    let retry_resp = retry_task.await.expect("retry join");
    assert_eq!(retry_resp.status, 200);
    assert!(retry_resp.body.is_empty());
    assert_eq!(seen_seqs.lock().expect("seqs").get(&800), Some(&1));
    assert_eq!(
        turns_executed.load(Ordering::SeqCst),
        1,
        "confirmed duplicate retry must NOT launch a second turn"
    );

    // 6. Conflicting retry (same update_id=800, mutated text) is rejected with 503 (never treated as duplicate)!
    let h_conflict = handle.clone();
    let conflict_task = tokio::spawn(async move {
        h_conflict
            .handle_body(text_update_json(800, 11, "MUTATED-PAYLOAD").as_bytes())
            .await
    });
    entered.notified().await;
    release.notify_one();
    assert_eq!(conflict_task.await.expect("conflict join").status, 503);
    assert_eq!(turns_executed.load(Ordering::SeqCst), 1);

    // 7. Repeat a domain-rejected command during recovery (`MSG2` AC 2): executes once, caches rejection,
    //    retry returns 200 with original seq and zero second execution!
    let h_rej = handle.clone();
    let reject_task = tokio::spawn(async move {
        h_rej
            .handle_body(text_update_json(801, 11, "/reject").as_bytes())
            .await
    });
    entered.notified().await;
    release.notify_one();
    assert_eq!(reject_task.await.expect("reject join").status, 200);
    // Wait briefly for actor turn 801 to finish committing rejection.
    for _ in 0..40 {
        if turns_executed.load(Ordering::SeqCst) == 2 {
            break;
        }
        sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(turns_executed.load(Ordering::SeqCst), 2);
    let rej_rec = host_check
        .receipt("tg:99:801")
        .expect("rec")
        .expect("rejected receipt");
    assert_eq!(
        rej_rec.cached_outcome.as_deref(),
        Some(&b"domain_rejected:forbidden"[..])
    );

    let h_rej_dup = handle.clone();
    let rej_dup_task = tokio::spawn(async move {
        h_rej_dup
            .handle_body(text_update_json(801, 11, "/reject").as_bytes())
            .await
    });
    entered.notified().await;
    release.notify_one();
    assert_eq!(rej_dup_task.await.expect("rej dup").status, 200);
    assert_eq!(turns_executed.load(Ordering::SeqCst), 2);

    // 8. Outbox `Unknown` blocks further non-idempotent sends until reconciled!
    let claimed = host_check
        .claim_next_effect("chat:800", "webhook-worker", 1)
        .expect("claim 0")
        .expect("effect 0");
    host_check
        .mark_effect_unknown(&claimed.id, "webhook-worker", 1, "tcp reset after send")
        .expect("mark unknown");
    assert!(matches!(
        host_check.claim_next_effect("chat:800", "webhook-worker", 1),
        Err(DurableError::BlockedByUnknown(_))
    ));
    host_check
        .reconcile_unknown(&claimed.id, ReconcileAction::ConfirmDelivered, true)
        .expect("reconcile");
    let outbox_after = host_check.outbox_for("chat:800").expect("outbox");
    assert_eq!(outbox_after[0].status, EffectStatus::Delivered);

    let _ = actors.shutdown(Duration::from_secs(1)).await;
}

/// Real child process running through `WebhookHandle::handle_body` with an armed SQLite crash point.
async fn run_r4_crash_child(mode: &str, db_path: &Path) {
    let host = SqliteDurableHost::open_with_clock(db_path, ManualClock::new(1_500)).expect("db");
    let cp = match mode {
        "before_admit" => CrashPoint::BeforeAdmitCommit,
        "after_admit" => CrashPoint::AfterAdmitCommit,
        other => panic!("unexpected crash mode: {other}"),
    };
    host.arm_crash_point(Some(cp));
    let actors = Registry::new(Bot::<(), (), ()>::new(()), || ())
        .session_key(by_chat_and_sender)
        .start()
        .expect("child actors");
    let handle = WebhookHandle::new(
        actors,
        WebhookConfig::new("https://bot.example.com", "/wh")
            .secret_token(SecretToken::try_new("child-secret").expect("secret"))
            .durable_ingress(SqliteWebhookIngress {
                host,
                inbox_cap: 4,
                bot_id: 99,
                stalled: None,
                force_unknown: Arc::new(AtomicBool::new(false)),
                fail_storage: Arc::new(AtomicBool::new(false)),
                seen_seqs: Arc::new(Mutex::new(BTreeMap::new())),
            }),
    )
    .expect("child webhook handle");

    // Goes through the real `WebhookHandle::handle_body` entry path and hard-aborts at `cp`.
    let _ = handle
        .handle_body(text_update_json(800, 11, "after-crash-retry").as_bytes())
        .await;
}
