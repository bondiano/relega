//! Concurrent dispatch through independent runtimes sharing a durable host.

use std::sync::Arc;

use relega_core::messaging::DeliveryPolicy;
use relega_omni::{ChannelPeer, OmniActor, OmniCtx, OmniError, OmniEvent, OmniRuntime};
use relega_storage::{
    AdmitRequest, DurableError, DurableHost, DynDurableHost, FaultSchedule, FaultyStore,
    KeyValueStore, MemoryDurableHost, MemoryStore,
};
use tokio::sync::Notify;

#[derive(Default)]
struct Counter {
    started: Notify,
    resume: Notify,
}

impl OmniActor for Counter {
    type State = u64;
    type Deps = ();

    fn deps(&self) -> Arc<()> {
        Arc::new(())
    }

    async fn handle(&self, state: &mut u64, ctx: &OmniCtx<()>, event: OmniEvent) {
        if matches!(event, OmniEvent::Text { text } if text == "pause") {
            self.started.notify_one();
            self.resume.notified().await;
        }
        *state += 1;
        ctx.reply(state.to_string());
    }
}

#[tokio::test]
async fn stale_omni_turn_must_not_overwrite_another_runtime() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let cache_a = MemoryStore::default();
    let a = OmniRuntime::new(Counter::default(), cache_a.clone()).with_durable_host(
        host.clone(),
        "A",
        1,
    );
    let b = OmniRuntime::new(Counter::default(), MemoryStore::default()).with_durable_host(
        host.clone(),
        "B",
        1,
    );
    let peer = ChannelPeer::web("room", "alice");
    let key = a.resolve_key(&peer).await.expect("resolve peer");
    let address = key.storage_key();

    // A has already loaded zero when B increments the same counter.
    let paused = a.dispatch(peer.clone(), OmniEvent::from_text("pause"), None);
    let other = async {
        a.actor().started.notified().await;
        let result = b
            .dispatch(peer.clone(), OmniEvent::from_text("add"), None)
            .await
            .expect("commit B");
        assert_eq!(result.state, 1);
        a.actor().resume.notify_one();
    };
    let (result, ()) = tokio::join!(paused, other);
    assert!(
        matches!(
            result,
            Err(OmniError::Durable(
                DurableError::SequenceMismatch | DurableError::StaleOwner | DurableError::Conflict
            ))
        ),
        "expected the stale turn to fail, got {result:?}"
    );
    assert_eq!(cache_a.get(&address).await.expect("get A cache"), None);
    assert_eq!(
        host.actor(&address)
            .await
            .expect("load actor")
            .expect("actor exists")
            .revision,
        1
    );
    assert_eq!(
        host.outbox_for(&address).await.expect("read outbox").len(),
        1
    );
    assert!(
        host.peek_head(&address)
            .await
            .expect("check inbox")
            .is_none()
    );

    // Only an explicit retry can safely run the application handler again.
    let retry = a
        .dispatch(peer, OmniEvent::from_text("add"), None)
        .await
        .expect("retry A");
    assert_eq!(retry.state, 2);
    assert_eq!(b.load_state(&key).await.expect("read final state"), 2);
}

#[tokio::test]
async fn failed_kv_mirror_does_not_fail_a_committed_omni_turn() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let cache = FaultyStore::new(MemoryStore::default(), FaultSchedule::default());
    let runtime =
        OmniRuntime::new(Counter::default(), cache.clone()).with_durable_host(host, "A", 1);
    let peer = ChannelPeer::web("room", "alice");
    let paused = runtime.dispatch(peer, OmniEvent::from_text("pause"), None);
    let fail_mirror = async {
        runtime.actor().started.notified().await;
        cache.set_schedule(FaultSchedule {
            fail_all: true,
            ..FaultSchedule::default()
        });
        runtime.actor().resume.notify_one();
    };
    let (result, ()) = tokio::join!(paused, fail_mirror);
    let key = result.expect("durable turn committed").key;
    assert_eq!(
        runtime.load_state(&key).await.expect("read durable state"),
        1
    );
    assert_eq!(
        cache
            .inner()
            .get(&key.storage_key())
            .await
            .expect("read cache"),
        None
    );
}

fn pending_turn(address: &str) -> AdmitRequest {
    AdmitRequest {
        address: address.to_owned(),
        receipt_key: format!("omni:{address}:0:1"),
        codec: String::from("relega.omni.turn.v2"),
        payload: Vec::new(),
        policy: DeliveryPolicy::AtLeastOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 512,
    }
}

#[tokio::test]
async fn restart_reuses_legacy_omni_inbox_head() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let runtime = OmniRuntime::new(Counter::default(), MemoryStore::default()).with_durable_host(
        host.clone(),
        "new",
        1,
    );
    let peer = ChannelPeer::web("room", "alice");
    let address = runtime
        .resolve_key(&peer)
        .await
        .expect("resolve")
        .storage_key();
    host.claim_owner(&address, "old", 1)
        .await
        .expect("old owner");
    host.admit(&pending_turn(&address))
        .await
        .expect("legacy Tx1");

    for expected in [1, 2] {
        let turn = runtime
            .dispatch(peer.clone(), OmniEvent::from_text("add"), None)
            .await
            .expect("dispatch after restart");
        assert_eq!(turn.state, expected);
        assert!(host.peek_head(&address).await.expect("head").is_none());
    }
    assert_eq!(host.outbox_for(&address).await.expect("effects").len(), 2);

    // A delayed contender can reserve an older revision once its receipt
    // has expired. Its empty slot must not block a fresh decision.
    let mut late = pending_turn(&address);
    late.receipt_key = format!("omni:{address}:0");
    host.admit(&late).await.expect("late reservation");
    let turn = runtime
        .dispatch(peer, OmniEvent::from_text("add"), None)
        .await
        .expect("commit with a stale reservation");
    assert_eq!(turn.state, 3);
    assert!(host.peek_head(&address).await.expect("head").is_none());
}

#[tokio::test]
async fn omni_does_not_consume_or_queue_behind_foreign_inbox_head() {
    let host = DynDurableHost::new(MemoryDurableHost::default());
    let runtime = OmniRuntime::new(Counter::default(), MemoryStore::default()).with_durable_host(
        host.clone(),
        "A",
        1,
    );
    let peer = ChannelPeer::web("room", "alice");
    let address = runtime
        .resolve_key(&peer)
        .await
        .expect("resolve")
        .storage_key();
    let mut request = pending_turn(&address);
    request.codec = String::from("foreign");
    request.payload = vec![42];
    host.admit(&request).await.expect("admit foreign command");
    let result = runtime
        .dispatch(peer, OmniEvent::from_text("add"), None)
        .await;
    assert!(matches!(result, Err(OmniError::Durable(_))));
    let head = host
        .peek_head(&address)
        .await
        .expect("head")
        .expect("foreign command");
    assert_eq!(head.payload, request.payload);
    assert!(
        host.receipt(&format!("omni:{address}:0"))
            .await
            .expect("receipt")
            .is_none()
    );
}
