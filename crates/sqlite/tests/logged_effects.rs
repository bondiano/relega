//! End-to-end verification for durable logged effects over file-backed SQLite:
//! simulates a successful Telegram `sendMessage` followed by a dropped connection,
//! proving the committed state transition is preserved, the non-idempotent effect
//! surfaces and persists as `Unknown` (blocking blind retries), and snapshot recovery
//! plus duplicate command replay never re-invoke the live plugin or resend the reply.

use std::future::ready;
use std::io::{Error as IoError, ErrorKind};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_core::bot::{Actor, Bot, Change, Context, Outcome as BotOutcome, Plugin, Program};
use relega_core::format::StyledText;
use relega_core::messaging::{AckStatus, AdmissionLevel, DeliveryPolicy};
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableActor, DurableEffectId, DurableError, EffectStatus,
    OutboxRecord, OutboxSpec, ReconcileAction, TurnCommit, TurnCommitKind,
};
use relega_telegram_client::reply::Reply;
use relega_telegram_client::target::ChatTarget;
use relega_telegram_client::{
    Client, ClientError, Outcome as ClientOutcome, RenderedText, Transport, TransportErrorKind,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, from_slice, to_vec};
use tempfile::tempdir;

const ADDRESS: &str = "alerts:chat-4201";
const CHAT_ID: i64 = 4201;
const TOPIC: &str = "outage";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum AlertState {
    #[default]
    Idle,
    Notified {
        topic: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct NotifyCommand {
    chat_id: i64,
    topic: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct LoggedRenderedSend {
    chat_id: i64,
    rendered: RenderedText,
}

struct LoggedPluginDeps {
    plugin_invocations: Arc<AtomicUsize>,
    staged_effects: Arc<Mutex<Vec<OutboxSpec>>>,
}

struct AlertPlugin;

fn expected_rendered_alert() -> RenderedText {
    StyledText::new()
        .bold("Alert")
        .text(" 🌊 ")
        .link("Open", "https://example.com")
        .to_rendered_entities()
}

impl Plugin<AlertState, String, LoggedPluginDeps, NotifyCommand> for AlertPlugin {
    fn handle(
        &self,
        ctx: Context<'_, AlertState, LoggedPluginDeps, NotifyCommand>,
    ) -> impl Future<Output = Result<Change<AlertState>, String>> + Send {
        ctx.deps.plugin_invocations.fetch_add(1, Ordering::SeqCst);
        if *ctx.session != AlertState::Idle {
            return ready(Ok(Change::Pass));
        }
        let payload = match to_vec(&LoggedRenderedSend {
            chat_id: ctx.update.chat_id,
            rendered: expected_rendered_alert(),
        }) {
            Ok(bytes) => bytes,
            Err(err) => return ready(Err(err.to_string())),
        };
        ctx.deps
            .staged_effects
            .lock()
            .expect("staged effects lock")
            .push(OutboxSpec {
                target: String::from("telegram:sendMessage"),
                payload,
                idempotent: false,
            });
        ready(Ok(Change::Set(AlertState::Notified {
            topic: ctx.update.topic.clone(),
        })))
    }
}

struct ReceivedCall {
    method: &'static str,
    body: Value,
}

#[derive(Clone, Default)]
struct DropAfterReceiveTransport {
    deliveries: Arc<Mutex<Vec<ReceivedCall>>>,
    receiver_deliveries: Arc<AtomicUsize>,
}

impl Transport for DropAfterReceiveTransport {
    type Error = IoError;

    fn error_message(cause: &Self::Error) -> String {
        format!("dropped response: {}", cause.kind())
    }

    fn is_transient(cause: &Self::Error) -> bool {
        matches!(
            cause.kind(),
            ErrorKind::UnexpectedEof | ErrorKind::ConnectionReset | ErrorKind::TimedOut
        )
    }

    fn error_kind(_cause: &Self::Error) -> TransportErrorKind {
        TransportErrorKind::Network
    }

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let parsed: Value = from_slice(&body).expect("outbound sendMessage body is valid JSON");
        self.deliveries
            .lock()
            .expect("deliveries lock")
            .push(ReceivedCall {
                method,
                body: parsed,
            });
        self.receiver_deliveries.fetch_add(1, Ordering::SeqCst);
        ready(Err(IoError::new(
            ErrorKind::UnexpectedEof,
            "connection closed after receiver accepted sendMessage",
        )))
    }
}

fn decode_snapshot(actor: &DurableActor) -> AlertState {
    if actor.snapshot.is_empty() {
        AlertState::Idle
    } else {
        from_slice(&actor.snapshot).expect("persisted AlertState snapshot is valid JSON")
    }
}

async fn execute_next_admitted_turn(
    host: &SqliteDurableHost,
    owner_id: &str,
    owner_epoch: u64,
    program: &impl Program<AlertState, String, LoggedPluginDeps, NotifyCommand>,
) -> AckStatus {
    let actor_row = host
        .actor(ADDRESS)
        .expect("load durable actor")
        .expect("owner claimed before turn execution");
    let head = host
        .peek_head(ADDRESS)
        .expect("peek durable inbox")
        .expect("admitted turn waiting in inbox");
    let command: NotifyCommand = from_slice(&head.payload).expect("decode NotifyCommand");

    let mut live_actor = Actor::new(decode_snapshot(&actor_row));
    let outcome = live_actor
        .receive(program, &command)
        .await
        .expect("plugin turn succeeds");
    assert_eq!(outcome, BotOutcome::Changed);

    let effects: Vec<OutboxSpec> = program
        .dependencies()
        .staged_effects
        .lock()
        .expect("staged effects lock")
        .drain(..)
        .collect();
    assert_eq!(
        effects.len(),
        1,
        "turn stages exactly one logged send effect"
    );

    let next_snapshot = to_vec(&live_actor.into_session()).expect("encode AlertState snapshot");
    let cached_reply = format!("notified:{}", command.topic).into_bytes();

    host.complete_turn(TurnCommit {
        address: String::from(ADDRESS),
        expected_seq: head.seq,
        expected_revision: actor_row.revision,
        owner_id: owner_id.to_owned(),
        owner_epoch,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot,
            cached_reply: Some(cached_reply),
            operation_key: Some((format!("alert:{ADDRESS}:{}", command.topic), b"ok".to_vec())),
            facts: Vec::new(),
            effects,
        },
        receipt_ttl: Some(Duration::from_secs(60)),
    })
    .expect("atomic turn completion commits transition and outbox effect together")
}

async fn dispatch_outbox_effect(
    client: &Client<DropAfterReceiveTransport>,
    record: &OutboxRecord,
) -> Result<(), ClientError<IoError>> {
    assert_eq!(record.target, "telegram:sendMessage");
    assert!(!record.idempotent, "sendMessage must be non-idempotent");
    let send: LoggedRenderedSend =
        from_slice(&record.payload).expect("decode persisted RenderedText outbox payload");
    let _sent = Reply::new(client, ChatTarget::new(send.chat_id))
        .rendered(&send.rendered)
        .await?;
    Ok(())
}

fn assert_expected_rendered_wire(call: &ReceivedCall) {
    assert_eq!(call.method, "sendMessage");
    assert_eq!(call.body["chat_id"], CHAT_ID);
    assert_eq!(call.body["text"], "Alert 🌊 Open");
    assert!(
        call.body.get("parse_mode").is_none(),
        "RenderedText::Entities must never send parse_mode: {}",
        call.body
    );
    let entities = call.body["entities"]
        .as_array()
        .expect("wire entities array");
    assert_eq!(entities.len(), 2);
    assert_eq!(entities[0]["type"], "bold");
    assert_eq!(entities[0]["offset"], 0);
    assert_eq!(entities[0]["length"], 5);
    // `"Alert"` (5) + `" "` (1) + `"🌊"` (2 UTF-16 units) + `" "` (1) = offset 9.
    assert_eq!(entities[1]["type"], "text_link");
    assert_eq!(entities[1]["offset"], 9);
    assert_eq!(entities[1]["length"], 4);
    assert_eq!(entities[1]["url"], "https://example.com");
}

fn verify_recovered_snapshot_and_unknown_outbox(
    reopened: &SqliteDurableHost,
    effect_id: &DurableEffectId,
    plugin_invocations: &AtomicUsize,
    receiver_deliveries: &AtomicUsize,
) {
    let recovered_actor = reopened
        .claim_owner(ADDRESS, "worker-2", 2)
        .expect("claim owner epoch 2 after restart");

    // Snapshot recovery reconstructs state directly from SQLite without replaying AlertPlugin.
    let restored_live_actor =
        Actor::<AlertState, NotifyCommand>::new(decode_snapshot(&recovered_actor));
    assert_eq!(
        restored_live_actor.session(),
        &AlertState::Notified {
            topic: String::from(TOPIC),
        }
    );
    assert_eq!(recovered_actor.revision, 1);
    assert_eq!(recovered_actor.completed_seq, 1);
    assert!(
        reopened
            .peek_head(ADDRESS)
            .expect("peek inbox after restart")
            .is_none()
    );

    // Inspect persisted outbox reply directly from SQLite: still Unknown, exact RenderedText intact.
    let outbox = reopened
        .outbox_for(ADDRESS)
        .expect("inspect outbox after restart");
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].id, *effect_id);
    assert_eq!(outbox[0].status, EffectStatus::Unknown);
    let persisted_send: LoggedRenderedSend =
        from_slice(&outbox[0].payload).expect("decode persisted RenderedText after restart");
    assert_eq!(persisted_send.chat_id, CHAT_ID);
    assert_eq!(persisted_send.rendered, expected_rendered_alert());

    // Blind dispatch remains blocked after restart until explicit reconciliation.
    assert_eq!(
        reopened.claim_next_effect(ADDRESS, "worker-2", 2),
        Err(DurableError::BlockedByUnknown(effect_id.clone()))
    );
    assert_eq!(plugin_invocations.load(Ordering::SeqCst), 1);
    assert_eq!(receiver_deliveries.load(Ordering::SeqCst), 1);
}

fn verify_duplicate_replay_and_reconciliation(
    reopened: &SqliteDurableHost,
    admit_req: &AdmitRequest,
    effect_id: &DurableEffectId,
    plugin_invocations: &AtomicUsize,
    receiver_deliveries: &AtomicUsize,
) {
    // Replaying the duplicate incoming command ID after restart returns the saved receipt
    // without enqueuing a second turn or invoking the live plugin.
    assert_eq!(
        reopened
            .admit(admit_req)
            .expect("duplicate command returns saved committed receipt"),
        AdmitOutcome::Duplicate {
            seq: 1,
            status: AckStatus::Committed { seq: 1 },
            cached_outcome: Some(b"notified:outage".to_vec()),
        }
    );
    assert!(
        reopened
            .peek_head(ADDRESS)
            .expect("peek inbox after duplicate")
            .is_none()
    );

    // Mutating payload under the same receipt key is rejected with Conflict.
    let mut mutated = admit_req.clone();
    mutated.payload = to_vec(&NotifyCommand {
        chat_id: CHAT_ID,
        topic: String::from("tampered"),
    })
    .expect("encode mutated command");
    assert_eq!(reopened.admit(&mutated), Err(DurableError::Conflict));

    // Reconciliation requires operator authorization and drains the Unknown block cleanly.
    assert_eq!(
        reopened.reconcile_unknown(effect_id, ReconcileAction::ConfirmDelivered, false),
        Err(DurableError::Unauthorized)
    );
    assert_eq!(
        reopened
            .reconcile_unknown(effect_id, ReconcileAction::ConfirmDelivered, true)
            .expect("authorized reconciliation"),
        EffectStatus::Delivered
    );
    assert!(
        reopened
            .claim_next_effect(ADDRESS, "worker-2", 2)
            .expect("outbox drained after reconciliation")
            .is_none()
    );
    assert_eq!(plugin_invocations.load(Ordering::SeqCst), 1);
    assert_eq!(receiver_deliveries.load(Ordering::SeqCst), 1);
}

async fn run_initial_turn_and_lost_send(
    db_path: &Path,
    admit_req: &AdmitRequest,
    plugin_invocations: &AtomicUsize,
    program: &impl Program<AlertState, String, LoggedPluginDeps, NotifyCommand>,
    transport: &DropAfterReceiveTransport,
) -> DurableEffectId {
    let client = Client::new(transport.clone());
    let host = SqliteDurableHost::open(db_path).expect("open file-backed sqlite host");
    let _ = host
        .claim_owner(ADDRESS, "worker-1", 1)
        .expect("claim owner epoch 1");

    assert_eq!(
        host.admit(admit_req).expect("admit turn 1"),
        AdmitOutcome::Accepted {
            level: AdmissionLevel::LocalDisk,
            seq: 1,
        }
    );

    let ack = execute_next_admitted_turn(&host, "worker-1", 1, program).await;
    assert_eq!(ack, AckStatus::Committed { seq: 1 });
    assert_eq!(plugin_invocations.load(Ordering::SeqCst), 1);

    let committed_actor = host
        .actor(ADDRESS)
        .expect("load committed actor")
        .expect("actor exists");
    assert_eq!(
        decode_snapshot(&committed_actor),
        AlertState::Notified {
            topic: String::from(TOPIC),
        }
    );
    let pending_outbox = host.outbox_for(ADDRESS).expect("pending outbox");
    assert_eq!(pending_outbox.len(), 1);
    assert_eq!(pending_outbox[0].status, EffectStatus::Pending);

    // Claim and dispatch through real `Client` + `Reply::rendered`: receiver gets
    // the message, then drops the connection -> `Outcome::Unknown`.
    let claimed = host
        .claim_next_effect(ADDRESS, "worker-1", 1)
        .expect("claim effect")
        .expect("one pending effect");
    let send_err = dispatch_outbox_effect(&client, &claimed)
        .await
        .expect_err("dropped response must return ClientError");
    assert_eq!(send_err.outcome(), ClientOutcome::Unknown);
    assert_eq!(transport.receiver_deliveries.load(Ordering::SeqCst), 1);
    {
        let recorded = transport.deliveries.lock().expect("deliveries lock");
        assert_eq!(recorded.len(), 1);
        assert_expected_rendered_wire(&recorded[0]);
    }

    // Persist `Unknown` in SQLite; committed state stays intact and blind retries block.
    host.mark_effect_unknown(&claimed.id, "worker-1", 1, &send_err.to_string())
        .expect("mark effect unknown");
    let after_unknown_actor = host
        .actor(ADDRESS)
        .expect("actor after unknown")
        .expect("actor exists");
    assert_eq!(
        decode_snapshot(&after_unknown_actor),
        AlertState::Notified {
            topic: String::from(TOPIC),
        }
    );
    let unknown_outbox = host.outbox_for(ADDRESS).expect("outbox after unknown");
    assert_eq!(unknown_outbox[0].status, EffectStatus::Unknown);
    assert_eq!(
        host.claim_next_effect(ADDRESS, "worker-1", 1),
        Err(DurableError::BlockedByUnknown(claimed.id.clone()))
    );
    assert_eq!(transport.receiver_deliveries.load(Ordering::SeqCst), 1);

    claimed.id
}

#[tokio::test]
async fn logged_effect_lost_response_preserves_state_and_never_replays_plugin() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("logged_effects.sqlite3");

    let plugin_invocations = Arc::new(AtomicUsize::new(0));
    let staged_effects = Arc::new(Mutex::new(Vec::new()));
    let program = Bot::new(LoggedPluginDeps {
        plugin_invocations: Arc::clone(&plugin_invocations),
        staged_effects,
    })
    .plugin(AlertPlugin);

    let command_bytes = to_vec(&NotifyCommand {
        chat_id: CHAT_ID,
        topic: String::from(TOPIC),
    })
    .expect("encode NotifyCommand");
    let admit_req = AdmitRequest {
        address: String::from(ADDRESS),
        receipt_key: String::from("alert:chat-4201:cmd-1"),
        codec: String::from("notify-command/v1"),
        payload: command_bytes,
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 4,
    };
    let transport = DropAfterReceiveTransport::default();

    let effect_id = run_initial_turn_and_lost_send(
        &db_path,
        &admit_req,
        &plugin_invocations,
        &program,
        &transport,
    )
    .await;

    // Simulate process restart by reopening the same SQLite file from disk.
    let reopened = SqliteDurableHost::open(&db_path).expect("reopen sqlite host after restart");
    verify_recovered_snapshot_and_unknown_outbox(
        &reopened,
        &effect_id,
        &plugin_invocations,
        &transport.receiver_deliveries,
    );
    verify_duplicate_replay_and_reconciliation(
        &reopened,
        &admit_req,
        &effect_id,
        &plugin_invocations,
        &transport.receiver_deliveries,
    );
}

#[test]
fn m08_m11_sqlite_target_isolated_outbox_and_manual_retry_survive_restart() {
    use relega_storage::{OutboxSpec, TurnCommit, TurnCommitKind};

    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("m08_m11_outbox.sqlite3");
    let addr = "case:acme:c-sqlite-1";

    let failed_dc_id = {
        let host = SqliteDurableHost::open(&db_path).expect("open sqlite");
        let actor = host.claim_owner(addr, "w1", 1).expect("claim owner");
        let admit = host
            .admit(&AdmitRequest {
                address: String::from(addr),
                receipt_key: String::from("rcpt-1"),
                codec: String::from("test/v1"),
                payload: b"hello".to_vec(),
                policy: DeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: 4,
            })
            .expect("admit");
        let seq = match admit {
            relega_storage::AdmitOutcome::Accepted { seq, .. } => seq,
            other @ relega_storage::AdmitOutcome::Duplicate { .. } => {
                panic!("expected accepted, got {other:?}")
            }
        };
        host.complete_turn(TurnCommit {
            address: String::from(addr),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: String::from("w1"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: b"snap".to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: vec![
                    OutboxSpec {
                        target: String::from("binding:dc-1"),
                        payload: b"dc-msg".to_vec(),
                        idempotent: false,
                    },
                    OutboxSpec {
                        target: String::from("binding:tg-1"),
                        payload: b"tg-msg".to_vec(),
                        idempotent: false,
                    },
                ],
            },
            receipt_ttl: None,
        })
        .expect("commit");

        // Mark Discord binding Unknown and verify Telegram binding STILL claims cleanly!
        let dc = host
            .claim_next_effect_for_target(addr, "binding:dc-1", "w1", 1)
            .expect("claim dc")
            .expect("dc row");
        host.mark_effect_unknown(&dc.id, "w1", 1, "timeout")
            .expect("mark dc unknown");
        assert_eq!(
            host.claim_next_effect_for_target(addr, "binding:dc-1", "w1", 1),
            Err(DurableError::BlockedByUnknown(dc.id.clone()))
        );
        // manual_retry_effect MUST reject Unknown (requires explicit reconcile_unknown)!
        assert_eq!(
            host.manual_retry_effect(&dc.id, true),
            Err(DurableError::BlockedByUnknown(dc.id.clone()))
        );

        let tg = host
            .claim_next_effect_for_target(addr, "binding:tg-1", "w1", 1)
            .expect("claim tg while dc is unknown")
            .expect("tg row");
        host.mark_effect_delivered(&tg.id, "w1", 1)
            .expect("deliver tg");

        // Reconcile dc to Failed so we can verify manual_retry_effect across full disk restart.
        host.reconcile_unknown(&dc.id, ReconcileAction::MarkFailed, true)
            .expect("mark dc failed");
        dc.id
    };

    // Full SQLite file reopen (simulated process restart):
    let reopened = SqliteDurableHost::open(&db_path).expect("reopen sqlite");
    let _ = reopened.claim_owner(addr, "w2", 2).expect("reclaim owner");
    assert_eq!(
        reopened.manual_retry_effect(&failed_dc_id, false),
        Err(DurableError::Unauthorized)
    );
    assert_eq!(
        reopened
            .manual_retry_effect(&failed_dc_id, true)
            .expect("authorized manual retry"),
        EffectStatus::Pending
    );
    let reclaimed = reopened
        .claim_next_effect_for_target(addr, "binding:dc-1", "w2", 2)
        .expect("reclaim retried dc")
        .expect("retried dc row");
    assert_eq!(reclaimed.id, failed_dc_id);
    assert_eq!(reclaimed.attempts, 1);
    reopened
        .mark_effect_delivered(&reclaimed.id, "w2", 2)
        .expect("deliver retried dc");
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end A03 verification across SqliteDurableHost and AsyncSqliteDurableHost reopen, timers, outbox, and receipt TTL"
)]
async fn a03_sqlite_and_async_sqlite_provider_guarantees_preserve_state_receipts_timers_and_ttl_across_restart()
 {
    use relega_core::messaging::AckStatus;
    use relega_storage::{
        ManualClock, OutboxSpec, ScheduleOp, ScheduleSpec, TurnCommit, TurnCommitKind,
    };

    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("a03_provider.sqlite3");
    let clock = ManualClock::new(10_000);
    let addr = "a03:room:sqlite";

    {
        let host =
            SqliteDurableHost::open_with_clock(&db_path, clock.clone()).expect("open sqlite");
        let actor = host.claim_owner(addr, "node-1", 1).expect("claim");
        let req = AdmitRequest {
            address: String::from(addr),
            receipt_key: String::from("a03:sqlite:rcpt:1"),
            codec: String::from("booking/v1"),
            payload: b"hold-sqlite".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: Some(7),
            source_stream: Some(String::from("ingress-main")),
            inbox_capacity: 8,
        };
        let seq = match host.admit(&req).expect("admit") {
            relega_storage::AdmitOutcome::Accepted { seq, .. } => seq,
            other @ relega_storage::AdmitOutcome::Duplicate { .. } => {
                panic!("expected accepted, got {other:?}")
            }
        };
        let status = host
            .complete_turn_guarded(
                TurnCommit {
                    address: String::from(addr),
                    expected_seq: seq,
                    expected_revision: actor.revision,
                    owner_id: String::from("node-1"),
                    owner_epoch: 1,
                    kind: TurnCommitKind::Commit {
                        schema_version: 1,
                        next_snapshot: b"snap-sqlite-v1".to_vec(),
                        cached_reply: Some(b"ok-sqlite".to_vec()),
                        operation_key: None,
                        facts: Vec::new(),
                        effects: vec![OutboxSpec {
                            target: String::from("binding:tg"),
                            payload: b"notify".to_vec(),
                            idempotent: false,
                        }],
                    },
                    receipt_ttl: Some(Duration::from_secs(5)),
                },
                &[ScheduleOp::Upsert(ScheduleSpec::one_shot(
                    "sched-sqlite-1",
                    addr,
                    "expire",
                    b"expire".to_vec(),
                    20_000,
                ))],
                None,
            )
            .expect("commit");
        assert_eq!(status, AckStatus::Committed { seq });
    }

    // Reopen exact same SQLite file: state, receipt, outbox, AND timer survive!
    let reopened =
        SqliteDurableHost::open_with_clock(&db_path, clock.clone()).expect("reopen sqlite");
    let recovered_actor = reopened
        .actor(addr)
        .expect("actor")
        .expect("actor persisted");
    assert_eq!(recovered_actor.snapshot, b"snap-sqlite-v1");
    assert_eq!(reopened.outbox_for(addr).expect("outbox").len(), 1);
    assert_eq!(
        reopened.list_pending_schedules().expect("schedules").len(),
        1
    );
    assert!(
        reopened
            .receipt("a03:sqlite:rcpt:1")
            .expect("receipt")
            .is_some()
    );

    // Advance past TTL: pinned until confirmed source offset > 7, then pruned cleanly.
    clock.advance(Duration::from_secs(6));
    assert_eq!(reopened.prune_completed_receipts().expect("prune"), 0);
    reopened
        .confirm_source_offset("ingress-main", 8)
        .expect("confirm offset");
    assert_eq!(reopened.prune_completed_receipts().expect("prune"), 1);
    assert!(
        reopened
            .receipt("a03:sqlite:rcpt:1")
            .expect("receipt")
            .is_none()
    );

    #[cfg(feature = "tokio")]
    {
        use relega_sqlite::{AsyncSqliteDurableHost, GroupCommitConfig};
        use relega_storage::DurableHost as _;
        drop(reopened);
        let async_host = AsyncSqliteDurableHost::open_with_clock_and_config(
            &db_path,
            clock,
            GroupCommitConfig::default(),
        )
        .expect("open async");
        assert_eq!(
            async_host
                .actor(addr)
                .await
                .expect("async actor")
                .expect("persisted")
                .snapshot,
            b"snap-sqlite-v1"
        );
        assert_eq!(async_host.outbox_for(addr).await.expect("outbox").len(), 1);
        assert_eq!(
            async_host
                .list_pending_schedules()
                .await
                .expect("schedules")
                .len(),
            1
        );
    }
}
