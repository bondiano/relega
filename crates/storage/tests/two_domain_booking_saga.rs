//! `X08`: Two-domain durable saga coordinating `booking.room` (`room:<id>`) and
//! `billing.order` (`order:<id>`) across separate entity keys using `WorkflowMachine`
//! + `WorkflowState` over `DurableHost`, verifying:
//! 1. Happy path commits hold -> confirms order -> confirms hold (1 confirmed order);
//! 2. Failure between steps (`OrderRejected`) triggers idempotent compensation releasing the
//!    room hold at most once even under duplicate rejection/compensation replays;
//! 3. Timeout between steps fires persisted `ScheduleOp` and compensates the room hold once;
//! 4. Ambiguous reply loss (`ExternalSendStatus::Unknown`) stays explicitly visible until
//!    reconciled into either 1 confirmed order OR 1 idempotent room release.

use std::time::Duration;

use relega_core::messaging::DeliveryPolicy;
use relega_storage::{
    AdmitOutcome, AdmitRequest, Clock as _, CompensationOutcome, CompensationRecord, DurableHost,
    ExternalSendRecord, ExternalSendStatus, ManualClock, MemoryDurableHost, PendingCommand,
    ScheduleOp, ScheduleSpec, TurnCommit, TurnCommitKind, WorkflowDecision, WorkflowMachine,
    WorkflowState, WorkflowStatus,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct BookingOrderData {
    room_key: String,
    order_key: String,
    reservation_id: String,
    order_id: String,
    hold_confirmed: bool,
    order_confirmed: bool,
    hold_released_count: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum BookingSagaInput {
    Start {
        timeout_ms: u64,
    },
    HoldPlaced {
        correlation_id: String,
    },
    OrderConfirmed {
        correlation_id: String,
    },
    OrderRejected {
        correlation_id: String,
        reason: String,
    },
    OrderSendAmbiguous {
        correlation_id: String,
        cause: String,
    },
    ReconcileOrderConfirmed {
        correlation_id: String,
    },
    ReconcileOrderAbsent {
        correlation_id: String,
    },
    TimeoutExpired {
        schedule_id: String,
    },
    HoldReleasedAck {
        compensation_id: String,
    },
}

struct BookingOrderSaga;

impl BookingOrderSaga {
    fn trigger_compensation_once(
        next: &mut WorkflowState<BookingOrderData>,
        emit: &mut Vec<PendingCommand>,
        schedule_ops: &mut Vec<ScheduleOp>,
        reason: &str,
    ) {
        if let Some(sched) = next.active_timeout_schedule.take() {
            schedule_ops.push(ScheduleOp::Cancel { schedule_id: sched });
        }
        next.outstanding_commands.clear();
        let comp_id = format!("comp:{}:release_hold", next.workflow_id);
        if next
            .compensations
            .iter()
            .any(|c| c.compensation_id == comp_id)
        {
            return;
        }
        next.status = WorkflowStatus::Compensating;
        next.step = String::from("compensating_release_hold");
        next.compensations.push(CompensationRecord {
            compensation_id: comp_id.clone(),
            target_owner: next.data.room_key.clone(),
            action: String::from("CancelHold"),
            outcome: CompensationOutcome::Pending,
        });
        let cmd = PendingCommand {
            command_id: comp_id.clone(),
            target_owner: next.data.room_key.clone(),
            action: String::from("CancelHold"),
            payload: format!(
                r#"{{"reservation_id":"{}","reason":"{reason}"}}"#,
                next.data.reservation_id
            )
            .into_bytes(),
            idempotent: true,
            correlation_id: comp_id,
        };
        next.outstanding_commands.push(cmd.clone());
        emit.push(cmd);
    }
}

impl WorkflowMachine for BookingOrderSaga {
    type Data = BookingOrderData;
    type Input = BookingSagaInput;

    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive deterministic saga transition table covering start, replies, timeout, ambiguity, reconciliation, and single-shot compensation"
    )]
    fn step(
        state: &WorkflowState<Self::Data>,
        input: &Self::Input,
        now_ms: u64,
    ) -> WorkflowDecision<Self::Data> {
        let mut next = state.clone();
        let mut emit = Vec::new();
        let mut schedule_ops = Vec::new();

        match input {
            BookingSagaInput::Start { timeout_ms } => {
                if !next.processed_keys.insert(String::from("start")) {
                    return WorkflowDecision {
                        next_state: next,
                        emit_commands: emit,
                        schedule_ops,
                        release_worker: true,
                    };
                }
                let corr = format!("corr:{}:hold", next.workflow_id);
                let timeout_id = format!("timeout:{}", next.workflow_id);
                let hold_cmd = PendingCommand {
                    command_id: format!("cmd:{}:place_hold", next.workflow_id),
                    target_owner: next.data.room_key.clone(),
                    action: String::from("PlaceHold"),
                    payload: format!(r#"{{"reservation_id":"{}"}}"#, next.data.reservation_id)
                        .into_bytes(),
                    idempotent: true,
                    correlation_id: corr,
                };
                next.status = WorkflowStatus::Waiting;
                next.step = String::from("awaiting_room_hold");
                next.outstanding_commands = vec![hold_cmd.clone()];
                next.active_timeout_schedule = Some(timeout_id.clone());
                emit.push(hold_cmd);
                schedule_ops.push(ScheduleOp::Upsert(ScheduleSpec::one_shot(
                    timeout_id,
                    next.workflow_id.clone(),
                    "saga.timeout",
                    b"{}".to_vec(),
                    now_ms.saturating_add(*timeout_ms),
                )));
            }
            BookingSagaInput::HoldPlaced { correlation_id } => {
                if next.step != "awaiting_room_hold"
                    || !next.processed_keys.insert(format!("hold:{correlation_id}"))
                {
                    return WorkflowDecision {
                        next_state: next,
                        emit_commands: emit,
                        schedule_ops,
                        release_worker: true,
                    };
                }
                let order_corr = format!("corr:{}:order", next.workflow_id);
                let order_cmd = PendingCommand {
                    command_id: format!("cmd:{}:confirm_order", next.workflow_id),
                    target_owner: next.data.order_key.clone(),
                    action: String::from("ConfirmOrder"),
                    payload: format!(r#"{{"order_id":"{}"}}"#, next.data.order_id).into_bytes(),
                    idempotent: false,
                    correlation_id: order_corr.clone(),
                };
                next.status = WorkflowStatus::Waiting;
                next.step = String::from("awaiting_order_confirm");
                next.outstanding_commands = vec![order_cmd.clone()];
                next.external_sends.push(ExternalSendRecord {
                    effect_id: order_corr,
                    target: next.data.order_key.clone(),
                    status: ExternalSendStatus::Pending,
                });
                emit.push(order_cmd);
            }
            BookingSagaInput::OrderConfirmed { correlation_id }
            | BookingSagaInput::ReconcileOrderConfirmed { correlation_id } => {
                if matches!(
                    next.status,
                    WorkflowStatus::Completed | WorkflowStatus::Compensated
                ) || !next
                    .processed_keys
                    .insert(format!("order_ok:{correlation_id}"))
                {
                    return WorkflowDecision {
                        next_state: next,
                        emit_commands: emit,
                        schedule_ops,
                        release_worker: true,
                    };
                }
                if let Some(sched) = next.active_timeout_schedule.take() {
                    schedule_ops.push(ScheduleOp::Cancel { schedule_id: sched });
                }
                if let Some(send) = next
                    .external_sends
                    .iter_mut()
                    .find(|s| s.effect_id == *correlation_id)
                {
                    send.status = ExternalSendStatus::Delivered;
                }
                next.data.order_confirmed = true;
                next.data.hold_confirmed = true;
                next.outstanding_commands.clear();
                next.status = WorkflowStatus::Completed;
                next.step = String::from("completed");
                next.terminal_result = Some(format!("order {} confirmed", next.data.order_id));
            }
            BookingSagaInput::OrderSendAmbiguous {
                correlation_id,
                cause,
            } => {
                if let Some(send) = next
                    .external_sends
                    .iter_mut()
                    .find(|s| s.effect_id == *correlation_id)
                {
                    send.status = ExternalSendStatus::Unknown(cause.clone());
                }
                next.status = WorkflowStatus::Waiting;
                next.step = String::from("awaiting_order_reconciliation");
            }
            BookingSagaInput::OrderRejected {
                correlation_id,
                reason,
            } => {
                if next
                    .processed_keys
                    .contains(&format!("order_ok:{correlation_id}"))
                {
                    return WorkflowDecision {
                        next_state: next,
                        emit_commands: emit,
                        schedule_ops,
                        release_worker: true,
                    };
                }
                Self::trigger_compensation_once(&mut next, &mut emit, &mut schedule_ops, reason);
            }
            BookingSagaInput::ReconcileOrderAbsent { correlation_id } => {
                if let Some(send) = next
                    .external_sends
                    .iter_mut()
                    .find(|s| s.effect_id == *correlation_id)
                {
                    send.status = ExternalSendStatus::Delivered;
                }
                Self::trigger_compensation_once(
                    &mut next,
                    &mut emit,
                    &mut schedule_ops,
                    "reconciled_order_absent",
                );
            }
            BookingSagaInput::TimeoutExpired { .. } => {
                if next.status == WorkflowStatus::Waiting && !next.has_unresolved_external_send() {
                    Self::trigger_compensation_once(
                        &mut next,
                        &mut emit,
                        &mut schedule_ops,
                        "saga_timeout",
                    );
                }
            }
            BookingSagaInput::HoldReleasedAck { compensation_id } => {
                if !next
                    .processed_keys
                    .insert(format!("comp_ack:{compensation_id}"))
                {
                    return WorkflowDecision {
                        next_state: next,
                        emit_commands: emit,
                        schedule_ops,
                        release_worker: true,
                    };
                }
                if let Some(comp) = next
                    .compensations
                    .iter_mut()
                    .find(|c| c.compensation_id == *compensation_id)
                {
                    comp.outcome = CompensationOutcome::Succeeded(b"released".to_vec());
                    next.data.hold_released_count += 1;
                }
                next.outstanding_commands.clear();
                next.status = WorkflowStatus::Compensated;
                next.step = String::from("compensated");
                next.terminal_result = Some(String::from("hold released cleanly"));
            }
        }

        let release_worker = next.should_release_worker();
        WorkflowDecision {
            next_state: next,
            emit_commands: emit,
            schedule_ops,
            release_worker,
        }
    }
}

fn apply_saga_turn(
    host: &MemoryDurableHost<ManualClock>,
    clock: &ManualClock,
    saga_key: &str,
    receipt_key: &str,
    input: &BookingSagaInput,
) -> (WorkflowState<BookingOrderData>, Vec<PendingCommand>) {
    let actor = host.actor(saga_key).expect("actor exists");
    let state = WorkflowState::<BookingOrderData>::decode_bytes(&actor.snapshot).expect("decode");
    let decision = BookingOrderSaga::step(&state, input, clock.now_ms());
    let admit = host
        .admit(&AdmitRequest {
            address: saga_key.to_owned(),
            receipt_key: receipt_key.to_owned(),
            codec: String::from("saga/v1"),
            payload: serde_json::to_vec(input).expect("enc"),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit");
    let AdmitOutcome::Accepted { seq, .. } = admit else {
        panic!("expected fresh admit");
    };
    host.complete_turn_guarded(
        TurnCommit {
            address: saga_key.to_owned(),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: String::from("saga-w1"),
            owner_epoch: actor.owner_epoch,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: decision.next_state.encode_bytes().expect("enc snap"),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        },
        &decision.schedule_ops,
        None,
    )
    .expect("commit");
    (decision.next_state, decision.emit_commands)
}

fn init_saga(
    host: &MemoryDurableHost<ManualClock>,
    saga_id: &str,
    room_key: &str,
    order_key: &str,
) {
    let initial = WorkflowState::new(
        saga_id,
        1,
        "init",
        BookingOrderData {
            room_key: room_key.to_owned(),
            order_key: order_key.to_owned(),
            reservation_id: format!("res-{saga_id}"),
            order_id: format!("ord-{saga_id}"),
            hold_confirmed: false,
            order_confirmed: false,
            hold_released_count: 0,
        },
    );
    host.claim_owner(saga_id, "saga-w1", 1).expect("claim");
    let AdmitOutcome::Accepted { seq, .. } = host
        .admit(&AdmitRequest {
            address: saga_id.to_owned(),
            receipt_key: format!("seed:{saga_id}"),
            codec: String::from("seed"),
            payload: b"seed".to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("seed admit")
    else {
        panic!("expected seed accept");
    };
    host.complete_turn(TurnCommit {
        address: saga_id.to_owned(),
        expected_seq: seq,
        expected_revision: 0,
        owner_id: String::from("saga-w1"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: initial.encode_bytes().expect("enc"),
            cached_reply: None,
            operation_key: None,
            facts: Vec::new(),
            effects: Vec::new(),
        },
        receipt_ttl: None,
    })
    .expect("seed commit");
}

#[test]
fn x08_happy_path_commits_room_and_order_across_two_keys() {
    let clock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(clock.clone());

    let s1 = "saga:happy";
    init_saga(&host, s1, "room:atlas-1", "order:ord-1");
    let (st, emit) = apply_saga_turn(
        &host,
        &clock,
        s1,
        "s1:start",
        &BookingSagaInput::Start { timeout_ms: 5_000 },
    );
    assert_eq!(st.status, WorkflowStatus::Waiting);
    assert_eq!(emit[0].target_owner, "room:atlas-1");
    let (_st, emit) = apply_saga_turn(
        &host,
        &clock,
        s1,
        "s1:hold",
        &BookingSagaInput::HoldPlaced {
            correlation_id: emit[0].correlation_id.clone(),
        },
    );
    assert_eq!(emit[0].target_owner, "order:ord-1");
    let (st, _) = apply_saga_turn(
        &host,
        &clock,
        s1,
        "s1:order",
        &BookingSagaInput::OrderConfirmed {
            correlation_id: emit[0].correlation_id.clone(),
        },
    );
    assert_eq!(st.status, WorkflowStatus::Completed);
    assert!(st.data.order_confirmed && st.data.hold_confirmed);
    assert_eq!(st.data.hold_released_count, 0);
    assert!(host.list_pending_schedules().is_empty());
}

#[test]
fn x08_rejection_and_duplicate_acks_compensate_room_hold_exactly_once() {
    let clock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(clock.clone());

    let s2 = "saga:reject";
    init_saga(&host, s2, "room:atlas-2", "order:ord-2");
    let (_, emit) = apply_saga_turn(
        &host,
        &clock,
        s2,
        "s2:start",
        &BookingSagaInput::Start { timeout_ms: 5_000 },
    );
    let (_, emit) = apply_saga_turn(
        &host,
        &clock,
        s2,
        "s2:hold",
        &BookingSagaInput::HoldPlaced {
            correlation_id: emit[0].correlation_id.clone(),
        },
    );
    let order_corr = emit[0].correlation_id.clone();
    let (st, comp_emit_1) = apply_saga_turn(
        &host,
        &clock,
        s2,
        "s2:reject-1",
        &BookingSagaInput::OrderRejected {
            correlation_id: order_corr.clone(),
            reason: String::from("card_declined"),
        },
    );
    assert_eq!(st.status, WorkflowStatus::Compensating);
    assert_eq!(comp_emit_1.len(), 1);
    let comp_id = comp_emit_1[0].command_id.clone();

    // Duplicate OrderRejected emits ZERO second compensation!
    let (st, comp_emit_2) = apply_saga_turn(
        &host,
        &clock,
        s2,
        "s2:reject-2",
        &BookingSagaInput::OrderRejected {
            correlation_id: order_corr,
            reason: String::from("card_declined"),
        },
    );
    assert!(comp_emit_2.is_empty());
    assert_eq!(st.compensations.len(), 1);

    // Duplicate HoldReleasedAck releases the room hold AT MOST ONCE!
    let (st, _) = apply_saga_turn(
        &host,
        &clock,
        s2,
        "s2:ack-1",
        &BookingSagaInput::HoldReleasedAck {
            compensation_id: comp_id.clone(),
        },
    );
    assert_eq!(st.status, WorkflowStatus::Compensated);
    assert_eq!(st.data.hold_released_count, 1);
    let (st, _) = apply_saga_turn(
        &host,
        &clock,
        s2,
        "s2:ack-2",
        &BookingSagaInput::HoldReleasedAck {
            compensation_id: comp_id,
        },
    );
    assert_eq!(st.data.hold_released_count, 1);
}

#[tokio::test]
async fn x08_persisted_timeout_compensates_once() {
    let clock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(clock.clone());

    let s3 = "saga:timeout";
    init_saga(&host, s3, "room:atlas-3", "order:ord-3");
    let (_, emit) = apply_saga_turn(
        &host,
        &clock,
        s3,
        "s3:start",
        &BookingSagaInput::Start { timeout_ms: 5_000 },
    );
    let _ = apply_saga_turn(
        &host,
        &clock,
        s3,
        "s3:hold",
        &BookingSagaInput::HoldPlaced {
            correlation_id: emit[0].correlation_id.clone(),
        },
    );
    clock.advance(Duration::from_secs(6));
    let due = DurableHost::admit_due_msg5(&host, None)
        .await
        .expect("admit due");
    assert_eq!(due.admitted.len(), 1);
    let head = host.peek_head(s3).expect("admitted timer head");
    assert_eq!(due.admitted[0].target_address, s3);
    let actor = host.actor(s3).expect("actor");
    let state = WorkflowState::<BookingOrderData>::decode_bytes(&actor.snapshot).expect("decode");
    let timeout_decision = BookingOrderSaga::step(
        &state,
        &BookingSagaInput::TimeoutExpired {
            schedule_id: due.admitted[0].schedule_id.clone(),
        },
        clock.now_ms(),
    );
    host.complete_turn_guarded(
        TurnCommit {
            address: s3.to_owned(),
            expected_seq: head.seq,
            expected_revision: actor.revision,
            owner_id: String::from("saga-w1"),
            owner_epoch: actor.owner_epoch,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: timeout_decision.next_state.encode_bytes().expect("enc"),
                cached_reply: None,
                operation_key: None,
                facts: Vec::new(),
                effects: Vec::new(),
            },
            receipt_ttl: None,
        },
        &timeout_decision.schedule_ops,
        None,
    )
    .expect("commit admitted timer turn");
    assert_eq!(
        timeout_decision.next_state.status,
        WorkflowStatus::Compensating
    );
    assert_eq!(timeout_decision.emit_commands.len(), 1);
}

#[test]
fn x08_ambiguous_send_remains_visible_until_reconciled() {
    let clock = ManualClock::new(10_000);
    let host = MemoryDurableHost::new(clock.clone());

    let s4 = "saga:ambiguous";
    init_saga(&host, s4, "room:atlas-4", "order:ord-4");
    let (_, emit) = apply_saga_turn(
        &host,
        &clock,
        s4,
        "s4:start",
        &BookingSagaInput::Start { timeout_ms: 5_000 },
    );
    let (_, emit) = apply_saga_turn(
        &host,
        &clock,
        s4,
        "s4:hold",
        &BookingSagaInput::HoldPlaced {
            correlation_id: emit[0].correlation_id.clone(),
        },
    );
    let order_corr = emit[0].correlation_id.clone();
    let (st, _) = apply_saga_turn(
        &host,
        &clock,
        s4,
        "s4:ambig",
        &BookingSagaInput::OrderSendAmbiguous {
            correlation_id: order_corr.clone(),
            cause: String::from("http connection reset after POST /orders/confirm"),
        },
    );
    assert!(
        st.has_unresolved_external_send(),
        "ambiguous order confirmation must stay explicitly visible before reconciliation"
    );
    assert_eq!(st.status, WorkflowStatus::Waiting);
    assert!(!st.data.order_confirmed && st.compensations.is_empty());

    // Reconcile as absent -> triggers single idempotent compensation releasing room hold!
    let (st, comp_emit) = apply_saga_turn(
        &host,
        &clock,
        s4,
        "s4:reconcile",
        &BookingSagaInput::ReconcileOrderAbsent {
            correlation_id: order_corr,
        },
    );
    assert!(!st.has_unresolved_external_send());
    assert_eq!(st.status, WorkflowStatus::Compensating);
    assert_eq!(comp_emit.len(), 1);
    let (st, _) = apply_saga_turn(
        &host,
        &clock,
        s4,
        "s4:comp-ack",
        &BookingSagaInput::HoldReleasedAck {
            compensation_id: comp_emit[0].command_id.clone(),
        },
    );
    assert_eq!(st.status, WorkflowStatus::Compensated);
    assert_eq!(st.data.hold_released_count, 1);
}
