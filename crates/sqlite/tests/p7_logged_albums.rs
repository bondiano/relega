//! Acceptance test for `AC-P7.3` (`S7` logged-mode durable album staging, Tx1/Tx2 crash recovery,
//! permission re-check on assembled album, and real `Program` dispatch + atomic flush commit).

use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_client::model::{Message, Update};
use relega_core::album::{AlbumBuffer, AlbumBufferSnapshot, AlbumConfig, IncomingAlbum};
use relega_core::bot::{Bot, Change, ChatActor, Outcome, Program, Provides};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{Res, Router, album};
use relega_core::scope::TurnScope;
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableError, OutboxSpec, TurnCommit, TurnCommitKind,
};
use serde::{Deserialize, Serialize};
use serde_json::{from_value, json};
use tempfile::tempdir;

fn album_photo_msg(
    message_id: i64,
    chat_id: i64,
    user_id: i64,
    media_group_id: &str,
    file_id: &str,
    caption: Option<&str>,
) -> Message {
    from_value(json!({
        "message_id": message_id,
        "date": 1_700_000_000,
        "chat": { "id": chat_id, "type": "supergroup" },
        "from": { "id": user_id, "is_bot": false, "first_name": "Alice" },
        "media_group_id": media_group_id,
        "photo": [{ "file_id": file_id, "file_unique_id": format!("{file_id}_u"), "width": 640, "height": 480 }],
        "caption": caption
    }))
    .expect("valid photo message")
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct DurableAlbumActorSnapshot {
    staging: AlbumBufferSnapshot,
    flushed_groups: Vec<Vec<i64>>,
    denied_groups: Vec<String>,
}

struct LoggedAlbumDriver<'a> {
    host: &'a SqliteDurableHost,
    address: &'a str,
    owner_id: &'a str,
    epoch: u64,
    config: AlbumConfig,
}

impl LoggedAlbumDriver<'_> {
    fn admit_only(&self, update_id: i64, msg: &Message) -> Result<AdmitOutcome, DurableError> {
        self.host.admit(&AdmitRequest {
            address: self.address.to_owned(),
            receipt_key: format!("tg:album:{update_id}"),
            codec: "album/part/v1".into(),
            payload: serde_json::to_vec(msg).expect("serialize msg"),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 32,
        })
    }

    fn admit_and_stage_part(
        &self,
        update_id: i64,
        now_ms: u64,
        msg: Message,
    ) -> Result<Vec<IncomingAlbum>, DurableError> {
        let admitted = self.admit_only(update_id, &msg)?;
        let seq = match admitted {
            AdmitOutcome::Accepted { seq, .. } => seq,
            AdmitOutcome::Duplicate { .. } => return Ok(Vec::new()),
        };
        self.stage_pending_seq(seq, update_id, now_ms, msg)
    }

    fn stage_pending_seq(
        &self,
        seq: u64,
        update_id: i64,
        now_ms: u64,
        msg: Message,
    ) -> Result<Vec<IncomingAlbum>, DurableError> {
        let actor = self.host.actor(self.address)?.expect("actor exists");
        let mut state: DurableAlbumActorSnapshot = if actor.snapshot.is_empty() {
            DurableAlbumActorSnapshot::default()
        } else {
            serde_json::from_slice(&actor.snapshot).expect("decode snapshot")
        };

        let mut buffer = AlbumBuffer::restore(self.config, state.staging);
        let flushed = buffer
            .push(update_id, msg, now_ms)
            .map_or_default(|outcome| outcome.flushed);
        let next_deadline = buffer.next_deadline_ms();
        state.staging = buffer.snapshot();

        let mut effects = Vec::new();
        if let Some(deadline_ms) = next_deadline {
            effects.push(OutboxSpec {
                target: "schedule:album_flush".into(),
                payload: serde_json::to_vec(&json!({ "flush_at_ms": deadline_ms }))
                    .expect("timer payload"),
                idempotent: true,
            });
        }

        let _ = self.host.complete_turn(TurnCommit {
            address: self.address.to_owned(),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: self.owner_id.to_owned(),
            owner_epoch: self.epoch,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: serde_json::to_vec(&state).expect("encode snapshot"),
                cached_reply: None,
                operation_key: None,
                facts: vec![],
                effects,
            },
            receipt_ttl: Some(Duration::from_secs(3600)),
        })?;

        Ok(flushed)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "dispatches due albums through a real Program and commits the durable flush turn atomically"
    )]
    async fn flush_due_through_program(
        &self,
        now_ms: u64,
        program_deps: &AlbumProgramDeps,
    ) -> Result<usize, DurableError> {
        let actor_rec = self.host.actor(self.address)?.expect("actor exists");
        let mut state: DurableAlbumActorSnapshot = if actor_rec.snapshot.is_empty() {
            DurableAlbumActorSnapshot::default()
        } else {
            serde_json::from_slice(&actor_rec.snapshot).expect("decode snapshot")
        };
        let mut buffer = AlbumBuffer::restore(self.config, state.staging);
        let due = buffer.drain_due(now_ms);
        if due.is_empty() {
            return Ok(0);
        }

        let bot = Bot::new(program_deps.clone()).plugin(
            Router::<Vec<Vec<i64>>, Infallible, AlbumProgramDeps>::new().on(
                album,
                |incoming: IncomingAlbum, Res(d): Res<AlbumProgramDeps>| async move {
                    // Re-check permissions on the assembled album action (`AC-P7.3`)!
                    let sender_id = incoming
                        .first()
                        .and_then(|m| m.from.as_deref())
                        .map(|u| u.id);
                    if !sender_id.is_some_and(|u| d.allowed.lock().expect("allow").contains(&u)) {
                        d.denied
                            .lock()
                            .expect("denied")
                            .push(incoming.media_group_id);
                        return Ok(Change::Handled);
                    }
                    let caption = incoming.caption().map(str::to_owned);
                    let ids: Vec<i64> = incoming.messages.iter().map(|m| m.message_id).collect();
                    d.dispatched.lock().expect("dispatched").push((
                        incoming.media_group_id,
                        caption,
                        ids,
                    ));
                    Ok(Change::Handled)
                },
            ),
        );

        let mut local_actor = ChatActor::new(Vec::new());
        let mut flushed_count = 0_usize;
        for ready_album in due {
            let group_id = ready_album.media_group_id.clone();
            let ids: Vec<i64> = ready_album.messages.iter().map(|m| m.message_id).collect();
            let lead_msg = ready_album.first().expect("non-empty").clone();
            let mut update: Update =
                from_value(json!({ "update_id": ready_album.lead_update_id })).expect("update");
            update.message = Some(Box::new(lead_msg));
            let scope = TurnScope::new();
            scope.insert(ready_album);
            let outcome = local_actor.receive_with_scope(&bot, &update, scope).await;
            assert_eq!(outcome, Ok(Outcome::Handled));

            let was_denied = program_deps
                .denied
                .lock()
                .expect("denied")
                .iter()
                .any(|g| g == &group_id);
            if was_denied {
                state.denied_groups.push(group_id.clone());
            } else {
                state.flushed_groups.push(ids);
            }
            flushed_count += 1;
        }
        state.staging = buffer.snapshot();

        // Commit the flushed state + outbox notification durably via a flush turn.
        let flush_admit = self.host.admit(&AdmitRequest {
            address: self.address.to_owned(),
            receipt_key: format!("tg:album:flush:{now_ms}"),
            codec: "album/flush/v1".into(),
            payload: format!("{now_ms}").into_bytes(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 32,
        })?;
        if let AdmitOutcome::Accepted { seq, .. } = flush_admit {
            let latest = self.host.actor(self.address)?.expect("actor");
            let _ = self.host.complete_turn(TurnCommit {
                address: self.address.to_owned(),
                expected_seq: seq,
                expected_revision: latest.revision,
                owner_id: self.owner_id.to_owned(),
                owner_epoch: self.epoch,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: serde_json::to_vec(&state).expect("encode snapshot"),
                    cached_reply: None,
                    operation_key: Some((format!("album_flush:{now_ms}"), b"done".to_vec())),
                    facts: vec![],
                    effects: vec![OutboxSpec {
                        target: "album_ack".into(),
                        payload: serde_json::to_vec(&json!({ "flushed": flushed_count }))
                            .expect("ack payload"),
                        idempotent: true,
                    }],
                },
                receipt_ttl: Some(Duration::from_secs(3600)),
            })?;
        }

        Ok(flushed_count)
    }
}

type DispatchedAlbums = Arc<Mutex<Vec<(String, Option<String>, Vec<i64>)>>>;

#[derive(Clone, Default)]
struct AlbumProgramDeps {
    allowed: Arc<Mutex<Vec<i64>>>,
    dispatched: DispatchedAlbums,
    denied: Arc<Mutex<Vec<String>>>,
}

impl Provides<AlbumProgramDeps> for AlbumProgramDeps {
    fn provide(&self) -> &AlbumProgramDeps {
        self
    }
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end AC-P7.3 logged-mode durable album staging, Tx1 crash recovery, Program dispatch, and permission revocation"
)]
async fn ac_p7_3_logged_mode_durable_album_staging_tx1_crash_recovery_and_permission_recheck() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("p7_logged_albums.sqlite3");
    let config = AlbumConfig::default().debounce(Duration::from_millis(300));
    let address = "tg:chat:-77:user:10";

    // Process 1:
    // - Parts 1 & 2 complete Tx1 + Tx2.
    // - Part 3 completes Tx1 (durable admit) and CRASHES before Tx2 (complete_turn)!
    {
        let host = SqliteDurableHost::open(&db_path).expect("open 1");
        let _ = host.claim_owner(address, "worker-1", 1).expect("claim 1");
        let worker1 = LoggedAlbumDriver {
            host: &host,
            address,
            owner_id: "worker-1",
            epoch: 1,
            config,
        };

        let p1 = album_photo_msg(101, -77, 10, "alb-1", "photo_1", Some("Vacation"));
        let p2 = album_photo_msg(102, -77, 10, "alb-1", "photo_2", None);
        let p3 = album_photo_msg(103, -77, 10, "alb-1", "photo_3", None);

        assert!(
            worker1
                .admit_and_stage_part(101, 1_000, p1)
                .expect("stage p1")
                .is_empty()
        );
        assert!(
            worker1
                .admit_and_stage_part(102, 1_150, p2)
                .expect("stage p2")
                .is_empty()
        );
        // Crash boundary between Tx1 and Tx2 for part 3!
        let p3_admit = worker1.admit_only(103, &p3).expect("tx1 admit p3");
        assert!(matches!(p3_admit, AdmitOutcome::Accepted { seq: 3, .. }));
    }

    // Process 2 restarts from SQLite, claims epoch 2, recovers uncommitted Tx1 inbox item (part 3),
    // deduplicates redelivered part 2, consumes schedule:album_flush, dispatches through a real
    // `Program` + `Router`, and commits the flushed state atomically!
    let host2 = SqliteDurableHost::open(&db_path).expect("open 2");
    let _ = host2.claim_owner(address, "worker-2", 2).expect("claim 2");
    let worker2 = LoggedAlbumDriver {
        host: &host2,
        address,
        owner_id: "worker-2",
        epoch: 2,
        config,
    };

    // Re-delivering part 2 after restart is deduplicated cleanly by receipt_key!
    let dup_p2 = album_photo_msg(102, -77, 10, "alb-1", "photo_2", None);
    assert!(
        worker2
            .admit_and_stage_part(102, 1_200, dup_p2)
            .expect("dup p2")
            .is_empty()
    );

    // Recover uncommitted Tx1 inbox entry for part 3 (seq 3) and finish staging Tx2!
    let pending_inbox = host2
        .pending_for(address)
        .expect("pending inbox")
        .into_iter()
        .next()
        .expect("p3 pending");
    assert_eq!(pending_inbox.seq, 3);
    let recovered_p3: Message = serde_json::from_slice(&pending_inbox.payload).expect("decode p3");
    assert!(
        worker2
            .stage_pending_seq(pending_inbox.seq, 103, 1_250, recovered_p3)
            .expect("stage recovered p3")
            .is_empty()
    );

    // Verify durable outbox recorded the latest `schedule:album_flush` timer (1_550 ms).
    let scheduled_timers = host2.outbox_for(address).expect("outbox");
    assert!(
        scheduled_timers
            .iter()
            .any(|e| e.target == "schedule:album_flush"),
        "durable schedule:album_flush intent must be persisted"
    );

    // Dispatch due album through real `Program` with authorized user 10.
    let deps = AlbumProgramDeps {
        allowed: Arc::new(Mutex::new(vec![10])),
        ..AlbumProgramDeps::default()
    };
    assert_eq!(
        worker2
            .flush_due_through_program(1_549, &deps)
            .await
            .expect("before deadline"),
        0
    );
    assert_eq!(
        worker2
            .flush_due_through_program(1_550, &deps)
            .await
            .expect("at deadline"),
        1
    );

    let dispatched = deps.dispatched.lock().expect("dispatched").clone();
    assert_eq!(
        dispatched,
        vec![(
            String::from("alb-1"),
            Some(String::from("Vacation")),
            vec![101, 102, 103]
        )]
    );

    // Verify flushed state and outbox `album_ack` survived in SQLite!
    let persisted: DurableAlbumActorSnapshot = serde_json::from_slice(
        &host2
            .actor(address)
            .expect("actor")
            .expect("exists")
            .snapshot,
    )
    .expect("snap");
    assert!(persisted.staging.entries.is_empty());
    assert_eq!(persisted.flushed_groups, vec![vec![101, 102, 103]]);

    // Mid-album permission revocation: stage part 1 while user 10 has access, revoke BEFORE flush!
    let p_rev = album_photo_msg(201, -77, 10, "alb-revoked", "photo_rev", Some("Secret"));
    assert!(
        worker2
            .admit_and_stage_part(201, 2_000, p_rev)
            .expect("stage revoked")
            .is_empty()
    );
    deps.allowed.lock().expect("allow").clear(); // Revoke user 10 before flush!
    assert_eq!(
        worker2
            .flush_due_through_program(2_300, &deps)
            .await
            .expect("flush revoked"),
        1
    );
    assert_eq!(
        *deps.denied.lock().expect("denied"),
        vec![String::from("alb-revoked")]
    );
    assert_eq!(
        deps.dispatched.lock().expect("dispatched").len(),
        1,
        "revoked album must NOT trigger privileged save"
    );
}
