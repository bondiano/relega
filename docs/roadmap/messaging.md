# Messaging and delivery roadmap

[Framework roadmap](../roadmap.md#priorities) · [Messaging reference](../messaging.md) · [Domain commands](domains.md) · [Storage](storage.md) · [Test harness](testing.md#t2)

The names below identify proposed capabilities. They are not exported Rust methods or configuration switches. Preserve the [current Telegram API](../../README.md#telegram-bot-api), standalone execution without Telegram and [device builds](esp32.md#h0) at every step. A transport can implement the subset it advertises.

| Work | Starting evidence | Exit check |
| --- | --- | --- |
| [MSG1](#msg1) · identity and operations | Local entity, per-key mailbox, simulated receipts | Two producers can reuse a counter value safely |
| [MSG2](#msg2) · delivery and result recovery | Ordered simulated intents and typed local rejections | A real process restarts at each write boundary and the receiver sees a traceable outcome |
| [MSG3](#msg3) · publication and subscriptions | One pending fact locally | Two consumers recover independently, including after history expires |
| [MSG4](#msg4) · wire profiles | Local text frames and deterministic test packets | Independent peers pass version, bounds, reconnect and malformed-input tests |
| [MSG5](#msg5) · schedules and workflows | Scene steps and explicit commands | A timer race and a crash between services produce one recorded business outcome |

<a id="msg1"></a>

## MSG1. Operations and producer identity

**Implemented on top of [A1](agents.md#a1) and [DM1–DM2](domains.md#dm1).** Portable `#![no_std]` operation contracts, `ProducerId`, `ProducerCounter`, `MessageEnvelope`, `ReceiptScopeMigration`, `SignalQueue`, and deterministic `MessageHost` live in [`crates/core/src/messaging.rs`](../../crates/core/src/messaging.rs) with full coverage in [`crates/core/tests/messaging.rs`](../../crates/core/tests/messaging.rs).

1. Address a room from two producers that both issue command 1. Both visits count. Retry one under the original identity and compare the stored outcome. Changed immutable content conflicts. Keep a second room independent even if its key or producer matches in another namespace.
2. Keep the existing single-stream `Envelope`, Telegram bot-wide update IDs and entity-partition receipts usable. Test an explicit version migration before mixing receipt scopes. Reject source spoofing, ambiguous upgrades, exhausted counters and invalid targets.
3. For `Tell`, expose the declared admission level. For `Ask`, lose the reply after success and after a typed rejection. A timeout ends the wait, a status lookup resolves the same operation, and no retry creates another turn. Separate correlation and causation from identity.
4. For `Query`, verify no mutation or publication. Reject an unavailable minimum revision within the deadline. Identify a stale read as such. For `Signal`, overload a bounded queue and observe coalescing or loss without replaying stale signals.
5. Check admission order within one address and independent progress across addresses. Preserve the same identity when a connection, gateway or owner changes. A retry that finds a receipt must work even when no new input slots remain.

<a id="msg2"></a>

## MSG2. Reliable commands and external delivery

**Implemented (memory/SQLite durable host, outbox `Unknown` + reconciliation, backoff/isolation, durable Telegram polling, [A4](agents.md#a4) browser recovery, and [R4](runtime.md#r4) durable webhook) · requires [MSG1](#msg1), [S2](storage.md#s2), [S3](storage.md#s3) and [S7](storage.md#s7).** Implemented in [`crates/storage/src/durable.rs`](../../crates/storage/src/durable.rs), [`crates/sqlite/src/durable.rs`](../../crates/sqlite/src/durable.rs), [`crates/tokio/src/webhook.rs`](../../crates/tokio/src/webhook.rs), [`crates/axum/src/lib.rs`](../../crates/axum/src/lib.rs), and [`examples/webrooms/src/persistence.rs`](../../examples/webrooms/src/persistence.rs), verified by real child-process crash tests in [`durable_s7_msg2_msg3.rs`](../../crates/sqlite/tests/durable_s7_msg2_msg3.rs), [`r4_webhook_durable.rs`](../../crates/sqlite/tests/r4_webhook_durable.rs), [`r4_webhook.rs`](../../crates/axum/tests/r4_webhook.rs), and [`examples/webrooms/src/tests.rs`](../../examples/webrooms/src/tests.rs).

1. Run the same command against a memory host and a disk host. Refuse an unsupported [delivery policy](../messaging.md#delivery) explicitly. Keep `BestEffort` signals out of the durable backlog. Show where an `AtLeastOnce` consumer can observe duplicates.
2. Kill the process before and after each commit. Repeat both valid and rejected commands during recovery. For `EffectivelyOnce`, verify one durable transition, the original sequence and the same result inside the promised window. Exercise expiry, source gaps, storage errors, a full inbox and an epoch change.
3. Observe [admission, completion and effect status](../messaging.md#acknowledgments) separately. Drop a response after the receiver accepts an effect. Redeliver to a deduplicating sink with the original ID. For an ambiguous non-idempotent call, persist `Unknown`, block dependent sends and require reconciliation. A lost delivery response cannot undo the decision.
4. Record attempt counts, deadlines, retry delays, terminal refusal and exhausted work. Exercise bounded backoff and manual recovery under current permissions. Verify a stuck key leaves other keys responsive. Log IDs and causes without secrets or unbounded payloads.
5. Repeat the source tests for [polling](runtime.md#ack), [webhooks](runtime.md#r4) and a [recovering browser](agents.md#a4) as each adapter gains durable support. Today a local ticket, a socket write and a Bot API response each prove something different.

<a id="msg3"></a>

## MSG3. Publication, subscription and resumption

**Implemented · builds on [MSG2](#msg2).** Committed fact streams, independent subscriptions with bounded in-flight backpressure, strict contiguous-prefix acknowledgments, and compaction with explicit `Gap` + compatible `StreamCheckpoint` resync live in [`crates/storage/src/durable.rs`](../../crates/storage/src/durable.rs) and [`crates/sqlite/src/durable.rs`](../../crates/sqlite/src/durable.rs) (`ac_msg3_committed_facts_independent_consumers_prefix_ack_and_compaction_gap_resync`).

1. Publish only committed, versioned facts with stable positions. Reject a command and verify it contributes no successful visit fact. An inbox sequence can therefore differ from a stream position.
2. Subscribe two independent consumers to one room. Stop the first after its projection commits but before its acknowledgment. Restart and deliver the same fact again. A transactional projection or idempotent sink applies it once. The second consumer continues from its own cursor.
3. Bound in-flight deliveries and storage. Exercise a slow subscriber, dropped acknowledgments, cancellation and reconnection. Acknowledge only a processed contiguous prefix. An out-of-order acknowledgment cannot skip an earlier gap.
4. Compact history with a lagging reader. Retain the required suffix or return an explicit gap with a compatible snapshot and resume position. Verify catch-up without a missing or duplicated change across the snapshot boundary. Never derive subscriber progress from the publisher's send status.

<a id="msg4"></a>

## MSG4. Transport and codec interoperability

**Partial (JSON HTTP/WS, Bounded CBOR `RLCB`, Peer TCP+mTLS, and `AC-MSG4.5` certified; MQTT 5 QoS 1 host protocol + flash simulation certified on host & cross-built for ESP32-C3/C6, pending physical H5 board run) · requires [MSG1](#msg1) for the formats.** First specify versioned formats, resource limits and shared test vectors. These fixtures let an adapter start independently. The public protocol, peer protocol, storage format and domain schema evolve independently. Direct actors and aggregates continue to work without a transport.

<a id="profiles"></a>

### Certifying each transport

Run these checks per [transport profile](../messaging.md#transports) once its adapter exists. A device profile uses the corresponding hardware test for certification. Completing every profile is never a prerequisite for implementing one.

| Profile | Acceptance test |
| --- | --- |
| JSON over HTTP and WebSocket | **Certified** (`examples/webrooms/src/{protocol,ws,persistence,tests}.rs`): authenticated producer (`HttpOnly` cookie / `Bearer`), bounded frame/message sizes, reconnect across two gateways (`ac_a4_4`), large `>2^53` string IDs preserved verbatim (`9007199254740993`), and ping/socket write/HTTP upgrade never complete a command |
| Bounded binary frames | **Certified** (`crates/core/src/cbor.rs`, `crates/core/tests/cbor_wire.rs`, `examples/room/tests/cbor_device.rs`): `cbor4ii` (`no_std`) + 10-byte `RLCB` header checking bounds before body allocation, canonical RFC 8949 §4.2.1 bytes, integer ranges, nesting limits, unknown versions, truncated frames, and ESP32-C3/C6 cross-builds |
| [MQTT 5 QoS 1](esp32.md#h5) | **Host-certified, pending H5 hardware run** (`crates/device/src/{flash,mqtt5}.rs`, `crates/device/tests/mqtt5_and_cross_version.rs`): `#![no_std]` Sans-I/O MQTT 5 QoS 1 + two-slot checksummed `FlashStore` verified under independent `PUBACK`/app-ack drops, power-cycle recovery with preserved app ID, single visit, and ESP32-C3/C6 cross-builds |
| [Peer TCP with mutual TLS](../decisions/proposed/architecture/distributed-chats.md#wire) | **Certified** (`crates/cluster-net/src/{wire,tls}.rs`, `r5_r6_network_and_handoff.rs`, `s6_disk_and_quorum.rs`): rejects foreign clusters, cert/ID spoofing, and incompatible versions; handles split, coalesced, truncated, and oversized frames before body allocation; minority cannot admit work |

Test backpressure and input validation with independent implementations or fixed fixtures. A version upgrade must either interoperate or fail explicitly before mutation. Require [MSG2](#msg2) for durable claims and [MSG3](#msg3) for resumable streams. The existing text demo stays a small example.

<a id="msg5"></a>

## MSG5. Durable schedules and workflows

**Implemented · builds on [S4](storage.md#s4) and [MSG2](#msg2).** Implemented in [`crates/storage/src/{schedule,workflow}.rs`](../../crates/storage/src/workflow.rs) and [`crates/sqlite/src/durable.rs`](../../crates/sqlite/src/durable.rs), verified by [`s4_msg5_schedules.rs`](../../crates/sqlite/tests/s4_msg5_schedules.rs) and [`msg5_workflows_and_handoff.rs`](../../crates/cluster-net/tests/msg5_workflows_and_handoff.rs). Route due work through ordinary command admission. Persist named steps and data. A waiting workflow releases its worker and can resume in a fresh process. A job that advances its schedule before execution belongs to the simpler baseline described in S4.

1. Race cancellation, replacement and firing under a controlled clock. Atomically admit a due occurrence and advance its schedule. Crash on either side. Each stable occurrence ID gets at most one effective transition within the receipt window.
2. Specify late, recurring and missed-run policies. Reboot after ten missed intervals and verify the configured behavior without an unbounded burst. Retain unknown handler data for a compatible deployment.
3. Exercise a [booking](parity.md#restaurant) across two owners. Deduplicate confirmations, correlate replies, and resume after a timeout or external failure. If a later step fails, issue a separate idempotent compensation and retain its outcome. An unresolved send must remain visible.
4. Compare a local restart with a [handoff](runtime.md#r6) when distributed execution is available. Verify the same step, outstanding command IDs and terminal result. Never imply a single atomic transaction across independent services.
