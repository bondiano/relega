//! Durable two-owner restaurant booking workflows, compensation, unresolved send visibility
//! (`AC-MSG5.3`), and equivalence between local SQLite restarts and live 3-voter `R6` handoffs
//! (`AC-MSG5.4`).

mod common;

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::generate_cluster_pki;
use pretty_assertions::assert_eq;
use relega_cluster::{ChatKey, Command as ClusterCommand, NodeId, Outcome, Owner, Worker};
use relega_cluster_net::{ClusterNode, NodeConfig, NodeTlsMaterial};
use relega_core::messaging::DeliveryPolicy;
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, CompensationOutcome, DurableError, EffectStatus,
    ExternalSendStatus, ManualClock, OutboxSpec, PendingCommand, SCHEDULE_INBOX_CODEC,
    ScheduledCommandEnvelope, TurnCommit, TurnCommitKind, WorkflowMachine as _, WorkflowState,
    WorkflowStatus,
};
use tempfile::TempDir;

/// Reference two-owner restaurant booking saga exercising `AC-MSG5.3` and `AC-MSG5.4`.
///
/// Lives in the acceptance test suite rather than `relega-storage` so the core
/// storage crate remains strictly domain-agnostic.
mod booking {
    use std::collections::BTreeMap;

    use relega_storage::{
        CompensationOutcome, CompensationRecord, ExternalSendRecord, ExternalSendStatus,
        PendingCommand, ScheduleOp, ScheduleSpec, WorkflowDecision, WorkflowMachine, WorkflowState,
        WorkflowStatus,
    };
    use serde::{Deserialize, Serialize};

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) struct BookingData {
        pub(super) guest_id: String,
        pub(super) slot: String,
        pub(super) guests: u16,
        pub(super) deposit_cents: u64,
        pub(super) table_hold_token: Option<String>,
        pub(super) step_timeout_ms: u64,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) enum BookingInput {
        ConfirmBooking {
            confirmation_key: String,
            guest_id: String,
            slot: String,
            guests: u16,
            deposit_cents: u64,
            step_timeout_ms: u64,
        },
        TableHoldReply {
            correlation_id: String,
            ok: bool,
            detail: String,
        },
        DepositReply {
            correlation_id: String,
            ok: bool,
            detail: String,
        },
        StepTimeout {
            step: String,
        },
        CompensationReply {
            correlation_id: String,
            ok: bool,
            detail: String,
        },
        NotificationOutcome {
            effect_id: String,
            status: ExternalSendStatus,
        },
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) struct TableInventory {
        pub(super) available_seats: u16,
        pub(super) holds: BTreeMap<String, u16>,
        pub(super) receipts: BTreeMap<String, (bool, String)>,
    }

    impl TableInventory {
        pub(super) fn new(available_seats: u16) -> Self {
            Self {
                available_seats,
                holds: BTreeMap::new(),
                receipts: BTreeMap::new(),
            }
        }

        pub(super) fn handle_command(
            &mut self,
            cmd: &PendingCommand,
            booking_id: &str,
            guests: u16,
        ) -> (bool, String) {
            if let Some(cached) = self.receipts.get(&cmd.command_id) {
                return cached.clone();
            }
            let outcome = match cmd.action.as_str() {
                "reserve_table" => {
                    if self.available_seats >= guests {
                        self.available_seats -= guests;
                        self.holds.insert(booking_id.to_owned(), guests);
                        (true, format!("hold:{booking_id}"))
                    } else {
                        (false, String::from("insufficient_seats"))
                    }
                }
                "release_table" => {
                    if let Some(seats) = self.holds.remove(booking_id) {
                        self.available_seats = self.available_seats.saturating_add(seats);
                    }
                    (true, format!("released:{booking_id}"))
                }
                other => (false, format!("unknown_action:{other}")),
            };
            self.receipts
                .insert(cmd.command_id.clone(), outcome.clone());
            outcome
        }
    }

    pub(super) struct BookingCoordinator;

    impl BookingCoordinator {
        pub(super) fn initial_state(workflow_id: impl Into<String>) -> WorkflowState<BookingData> {
            WorkflowState::new(workflow_id, 1, "idle", BookingData::default())
        }
    }

    impl WorkflowMachine for BookingCoordinator {
        type Data = BookingData;
        type Input = BookingInput;

        fn step(
            state: &WorkflowState<Self::Data>,
            input: &Self::Input,
            now_ms: u64,
        ) -> WorkflowDecision<Self::Data> {
            match input {
                BookingInput::ConfirmBooking {
                    confirmation_key,
                    guest_id,
                    slot,
                    guests,
                    deposit_cents,
                    step_timeout_ms,
                } => step_confirm(
                    state,
                    confirmation_key,
                    guest_id,
                    slot,
                    *guests,
                    *deposit_cents,
                    *step_timeout_ms,
                    now_ms,
                ),
                BookingInput::TableHoldReply {
                    correlation_id,
                    ok,
                    detail,
                } => step_table_hold_reply(state, correlation_id, *ok, detail, now_ms),
                BookingInput::DepositReply {
                    correlation_id,
                    ok,
                    detail,
                } => step_deposit_reply(state, correlation_id, *ok, detail),
                BookingInput::StepTimeout { step } => step_timeout(state, step, now_ms),
                BookingInput::CompensationReply {
                    correlation_id,
                    ok,
                    detail,
                } => step_compensation_reply(state, correlation_id, *ok, detail),
                BookingInput::NotificationOutcome { effect_id, status } => {
                    step_notification_outcome(state, effect_id, status)
                }
            }
        }
    }

    fn noop<D: Clone>(state: &WorkflowState<D>) -> WorkflowDecision<D> {
        let next = state.clone();
        let release_worker = next.should_release_worker();
        WorkflowDecision {
            next_state: next,
            emit_commands: Vec::new(),
            schedule_ops: Vec::new(),
            release_worker,
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "pure workflow transition helper unpacks ConfirmBooking fields"
    )]
    fn step_confirm(
        state: &WorkflowState<BookingData>,
        confirmation_key: &str,
        guest_id: &str,
        slot: &str,
        guests: u16,
        deposit_cents: u64,
        step_timeout_ms: u64,
        now_ms: u64,
    ) -> WorkflowDecision<BookingData> {
        if state.step != "idle" || state.processed_keys.contains(confirmation_key) {
            return noop(state);
        }
        let mut next = state.clone();
        next.processed_keys.insert(confirmation_key.to_owned());
        next.data = BookingData {
            guest_id: guest_id.to_owned(),
            slot: slot.to_owned(),
            guests,
            deposit_cents,
            table_hold_token: None,
            step_timeout_ms: step_timeout_ms.max(1),
        };
        let cmd = PendingCommand {
            command_id: format!("booking:{}:reserve-table", next.workflow_id),
            target_owner: format!("inventory:{slot}"),
            action: String::from("reserve_table"),
            payload: guests.to_be_bytes().to_vec(),
            idempotent: true,
            correlation_id: format!("corr:{}:table", next.workflow_id),
        };
        let timeout_id = format!("wf-timeout:{}:table", next.workflow_id);
        let timeout_payload = serde_json::to_vec(&BookingInput::StepTimeout {
            step: String::from("awaiting_table_hold"),
        })
        .unwrap_or_default();
        let timer = ScheduleSpec::one_shot(
            timeout_id.clone(),
            format!("booking:{}", next.workflow_id),
            "workflow_timeout",
            timeout_payload,
            now_ms.saturating_add(next.data.step_timeout_ms),
        );
        next.step = String::from("awaiting_table_hold");
        next.status = WorkflowStatus::Waiting;
        next.outstanding_commands = vec![cmd.clone()];
        next.active_timeout_schedule = Some(timeout_id);
        WorkflowDecision {
            next_state: next,
            emit_commands: vec![cmd],
            schedule_ops: vec![ScheduleOp::Upsert(timer)],
            release_worker: true,
        }
    }

    fn step_table_hold_reply(
        state: &WorkflowState<BookingData>,
        correlation_id: &str,
        ok: bool,
        detail: &str,
        now_ms: u64,
    ) -> WorkflowDecision<BookingData> {
        let expected_corr = format!("corr:{}:table", state.workflow_id);
        if state.step != "awaiting_table_hold" || correlation_id != expected_corr {
            return noop(state);
        }
        let mut next = state.clone();
        next.processed_keys.insert(correlation_id.to_owned());
        let mut schedule_ops = Vec::new();
        if let Some(tid) = next.active_timeout_schedule.take() {
            schedule_ops.push(ScheduleOp::Cancel { schedule_id: tid });
        }
        if !ok {
            next.step = String::from("rejected_no_table");
            next.status = WorkflowStatus::Failed;
            next.outstanding_commands.clear();
            next.terminal_result = Some(format!("rejected:{detail}"));
            return WorkflowDecision {
                next_state: next,
                emit_commands: Vec::new(),
                schedule_ops,
                release_worker: true,
            };
        }
        next.data.table_hold_token = Some(detail.to_owned());
        let deposit_cmd = PendingCommand {
            command_id: format!("booking:{}:charge-deposit", next.workflow_id),
            target_owner: String::from("payments:ledger"),
            action: String::from("charge_deposit"),
            payload: next.data.deposit_cents.to_be_bytes().to_vec(),
            idempotent: true,
            correlation_id: format!("corr:{}:deposit", next.workflow_id),
        };
        let timeout_id = format!("wf-timeout:{}:deposit", next.workflow_id);
        let timeout_payload = serde_json::to_vec(&BookingInput::StepTimeout {
            step: String::from("awaiting_deposit"),
        })
        .unwrap_or_default();
        schedule_ops.push(ScheduleOp::Upsert(ScheduleSpec::one_shot(
            timeout_id.clone(),
            format!("booking:{}", next.workflow_id),
            "workflow_timeout",
            timeout_payload,
            now_ms.saturating_add(next.data.step_timeout_ms),
        )));
        next.step = String::from("awaiting_deposit");
        next.status = WorkflowStatus::Waiting;
        next.outstanding_commands = vec![deposit_cmd.clone()];
        next.active_timeout_schedule = Some(timeout_id);
        WorkflowDecision {
            next_state: next,
            emit_commands: vec![deposit_cmd],
            schedule_ops,
            release_worker: true,
        }
    }

    fn step_deposit_reply(
        state: &WorkflowState<BookingData>,
        correlation_id: &str,
        ok: bool,
        detail: &str,
    ) -> WorkflowDecision<BookingData> {
        let expected_corr = format!("corr:{}:deposit", state.workflow_id);
        if state.step != "awaiting_deposit" || correlation_id != expected_corr {
            return noop(state);
        }
        let mut next = state.clone();
        next.processed_keys.insert(correlation_id.to_owned());
        let mut schedule_ops = Vec::new();
        if let Some(tid) = next.active_timeout_schedule.take() {
            schedule_ops.push(ScheduleOp::Cancel { schedule_id: tid });
        }

        if ok {
            let effect_id = format!("booking:{}:notify", next.workflow_id);
            let notify_cmd = PendingCommand {
                command_id: effect_id.clone(),
                target_owner: format!("notify:{}", next.data.guest_id),
                action: String::from("send_confirmation"),
                payload: format!("confirmed:{}:{}", next.workflow_id, next.data.slot).into_bytes(),
                idempotent: false,
                correlation_id: format!("corr:{}:notify", next.workflow_id),
            };
            next.step = String::from("awaiting_notification");
            next.status = WorkflowStatus::Waiting;
            next.outstanding_commands = vec![notify_cmd.clone()];
            next.external_sends.push(ExternalSendRecord {
                effect_id,
                target: notify_cmd.target_owner.clone(),
                status: ExternalSendStatus::Pending,
            });
            return WorkflowDecision {
                next_state: next,
                emit_commands: vec![notify_cmd],
                schedule_ops,
                release_worker: true,
            };
        }

        begin_table_compensation(next, schedule_ops, &format!("deposit_failed:{detail}"))
    }

    fn step_timeout(
        state: &WorkflowState<BookingData>,
        timed_out_step: &str,
        now_ms: u64,
    ) -> WorkflowDecision<BookingData> {
        if state.step != timed_out_step {
            return noop(state);
        }
        let mut next = state.clone();
        next.active_timeout_schedule = None;
        match timed_out_step {
            "awaiting_table_hold" => {
                let retry_key = format!("retry:{}:table", next.workflow_id);
                if next.processed_keys.insert(retry_key) {
                    let retry_cmd = PendingCommand {
                        command_id: format!("booking:{}:reserve-table", next.workflow_id),
                        target_owner: format!("inventory:{}", next.data.slot),
                        action: String::from("reserve_table"),
                        payload: next.data.guests.to_be_bytes().to_vec(),
                        idempotent: true,
                        correlation_id: format!("corr:{}:table", next.workflow_id),
                    };
                    // Schedule the second (final) timeout so unreachable Owner 2 cannot hang forever.
                    let timeout_id = format!("wf-timeout:{}:table-retry", next.workflow_id);
                    let timeout_payload = serde_json::to_vec(&BookingInput::StepTimeout {
                        step: String::from("awaiting_table_hold"),
                    })
                    .unwrap_or_default();
                    let retry_timer = ScheduleSpec::one_shot(
                        timeout_id.clone(),
                        format!("booking:{}", next.workflow_id),
                        "workflow_timeout",
                        timeout_payload,
                        now_ms.saturating_add(next.data.step_timeout_ms),
                    );
                    next.outstanding_commands = vec![retry_cmd.clone()];
                    next.active_timeout_schedule = Some(timeout_id);
                    WorkflowDecision {
                        next_state: next,
                        emit_commands: vec![retry_cmd],
                        schedule_ops: vec![ScheduleOp::Upsert(retry_timer)],
                        release_worker: true,
                    }
                } else {
                    next.step = String::from("timed_out");
                    next.status = WorkflowStatus::Failed;
                    next.outstanding_commands.clear();
                    next.terminal_result = Some(String::from("failed:table_hold_timeout"));
                    WorkflowDecision {
                        next_state: next,
                        emit_commands: Vec::new(),
                        schedule_ops: Vec::new(),
                        release_worker: true,
                    }
                }
            }
            "awaiting_deposit" => begin_table_compensation(next, Vec::new(), "deposit_timeout"),
            _ => noop(state),
        }
    }

    fn begin_table_compensation(
        mut next: WorkflowState<BookingData>,
        schedule_ops: Vec<ScheduleOp>,
        reason: &str,
    ) -> WorkflowDecision<BookingData> {
        let comp_id = format!("booking:{}:compensate-release-table", next.workflow_id);
        let comp_cmd = PendingCommand {
            command_id: comp_id.clone(),
            target_owner: format!("inventory:{}", next.data.slot),
            action: String::from("release_table"),
            payload: next.data.guests.to_be_bytes().to_vec(),
            idempotent: true,
            correlation_id: format!("corr:{}:comp-table", next.workflow_id),
        };
        next.step = String::from("compensating_table_hold");
        next.status = WorkflowStatus::Compensating;
        next.outstanding_commands = vec![comp_cmd.clone()];
        next.compensations.push(CompensationRecord {
            compensation_id: comp_id,
            target_owner: comp_cmd.target_owner.clone(),
            action: String::from("release_table"),
            outcome: CompensationOutcome::Pending,
        });
        next.terminal_result = Some(format!("compensating:{reason}"));
        WorkflowDecision {
            next_state: next,
            emit_commands: vec![comp_cmd],
            schedule_ops,
            release_worker: true,
        }
    }

    fn step_compensation_reply(
        state: &WorkflowState<BookingData>,
        correlation_id: &str,
        ok: bool,
        detail: &str,
    ) -> WorkflowDecision<BookingData> {
        let expected_corr = format!("corr:{}:comp-table", state.workflow_id);
        if state.step != "compensating_table_hold" || correlation_id != expected_corr {
            return noop(state);
        }
        let mut next = state.clone();
        next.processed_keys.insert(correlation_id.to_owned());
        if let Some(rec) = next.compensations.last_mut() {
            rec.outcome = if ok {
                CompensationOutcome::Succeeded(detail.as_bytes().to_vec())
            } else {
                CompensationOutcome::Failed(detail.to_owned())
            };
        }
        let cause = next
            .terminal_result
            .as_deref()
            .and_then(|s| s.strip_prefix("compensating:"))
            .unwrap_or("unknown")
            .to_owned();
        next.outstanding_commands.clear();
        if ok {
            next.step = String::from("compensated");
            next.status = WorkflowStatus::Compensated;
            next.terminal_result = Some(format!("compensated:{cause}"));
        } else {
            next.step = String::from("compensation_failed");
            next.status = WorkflowStatus::Failed;
            next.terminal_result = Some(format!("compensation_failed:{cause}:{detail}"));
        }
        WorkflowDecision {
            next_state: next,
            emit_commands: Vec::new(),
            schedule_ops: Vec::new(),
            release_worker: true,
        }
    }

    fn step_notification_outcome(
        state: &WorkflowState<BookingData>,
        effect_id: &str,
        status: &ExternalSendStatus,
    ) -> WorkflowDecision<BookingData> {
        // Accept both initial outcome and post-Unknown reconciliation!
        if state.step != "awaiting_notification" && state.step != "confirmed_notification_unknown" {
            return noop(state);
        }
        let mut next = state.clone();
        if let Some(rec) = next
            .external_sends
            .iter_mut()
            .find(|s| s.effect_id == effect_id)
        {
            rec.status = status.clone();
        }
        match status {
            ExternalSendStatus::Delivered => {
                next.step = String::from("confirmed");
                next.status = WorkflowStatus::Completed;
                next.outstanding_commands.clear();
                next.terminal_result = Some(String::from("confirmed"));
            }
            ExternalSendStatus::Unknown(_) => {
                next.step = String::from("confirmed_notification_unknown");
                next.status = WorkflowStatus::Completed;
                next.terminal_result = Some(String::from("confirmed:notification_unknown"));
            }
            ExternalSendStatus::Pending => {}
        }
        WorkflowDecision {
            next_state: next,
            emit_commands: Vec::new(),
            schedule_ops: Vec::new(),
            release_worker: true,
        }
    }
}

use booking::{BookingCoordinator, BookingData, BookingInput, TableInventory};

const VOTERS: [NodeId; 3] = [1, 2, 3];
const DEADLINE: Duration = Duration::from_secs(3);

fn step_sqlite_workflow(
    host: &SqliteDurableHost<ManualClock>,
    address: &str,
    owner_id: &str,
    owner_epoch: u64,
    receipt_key: &str,
    input: &BookingInput,
    now_ms: u64,
) -> (WorkflowState<BookingData>, Vec<PendingCommand>, bool) {
    let payload = serde_json::to_vec(input).expect("encode input");
    let admitted = host
        .admit(&AdmitRequest {
            address: address.to_owned(),
            receipt_key: receipt_key.to_owned(),
            codec: String::from("booking-json-v1"),
            payload,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit workflow input");
    let seq = match admitted {
        AdmitOutcome::Accepted { seq, .. } => seq,
        AdmitOutcome::Duplicate { .. } => {
            let actor = host.actor(address).expect("actor").expect("exists");
            let current = WorkflowState::<BookingData>::decode_bytes(&actor.snapshot)
                .expect("decode current");
            return (current, Vec::new(), true);
        }
    };
    let actor = host.actor(address).expect("actor").expect("exists");
    let current = if actor.snapshot.is_empty() {
        let wf_id = address.strip_prefix("booking:").unwrap_or(address);
        BookingCoordinator::initial_state(wf_id)
    } else {
        WorkflowState::<BookingData>::decode_bytes(&actor.snapshot).expect("decode snapshot")
    };
    let decision = BookingCoordinator::step(&current, input, now_ms);
    let effects: Vec<OutboxSpec> = decision
        .emit_commands
        .iter()
        .map(|cmd| OutboxSpec {
            target: cmd.target_owner.clone(),
            payload: serde_json::to_vec(cmd).expect("encode cmd"),
            idempotent: cmd.idempotent,
        })
        .collect();
    host.complete_turn_with_schedules(
        TurnCommit {
            address: address.to_owned(),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: owner_id.to_owned(),
            owner_epoch,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: decision.next_state.encode_bytes().expect("encode state"),
                cached_reply: None,
                operation_key: None,
                facts: vec![],
                effects,
            },
            receipt_ttl: None,
        },
        &decision.schedule_ops,
    )
    .expect("commit workflow turn + schedules");
    (
        decision.next_state,
        decision.emit_commands,
        decision.release_worker,
    )
}

fn step_sqlite_inventory(
    host: &SqliteDurableHost<ManualClock>,
    inv_addr: &str,
    owner_id: &str,
    owner_epoch: u64,
    cmd: &PendingCommand,
    booking_id: &str,
    guests: u16,
) -> (bool, String, TableInventory) {
    let payload = serde_json::to_vec(cmd).expect("encode cmd");
    let admitted = host
        .admit(&AdmitRequest {
            address: inv_addr.to_owned(),
            receipt_key: cmd.command_id.clone(),
            codec: String::from("inv-cmd-v1"),
            payload,
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        })
        .expect("admit inv command");
    let actor = host.actor(inv_addr).expect("actor").expect("exists");
    let mut inv: TableInventory = if actor.snapshot.is_empty() {
        TableInventory::new(10)
    } else {
        serde_json::from_slice(&actor.snapshot).expect("decode inv")
    };
    let seq = match admitted {
        AdmitOutcome::Accepted { seq, .. } => seq,
        AdmitOutcome::Duplicate { cached_outcome, .. } => {
            let (ok, detail): (bool, String) =
                serde_json::from_slice(&cached_outcome.expect("cached")).expect("decode cached");
            return (ok, detail, inv);
        }
    };
    let (ok, detail) = inv.handle_command(cmd, booking_id, guests);
    let reply_bytes = serde_json::to_vec(&(ok, detail.clone())).expect("encode reply");
    host.complete_turn(TurnCommit {
        address: inv_addr.to_owned(),
        expected_seq: seq,
        expected_revision: actor.revision,
        owner_id: owner_id.to_owned(),
        owner_epoch,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: serde_json::to_vec(&inv).expect("encode inv"),
            cached_reply: Some(reply_bytes),
            operation_key: None,
            facts: vec![],
            effects: vec![],
        },
        receipt_ttl: None,
    })
    .expect("commit inv turn");
    (ok, detail, inv)
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies real fresh OS process resumption, inbox handler_name dispatch, retry-timeout terminal failure, and idempotent compensation"
)]
#[test]
fn ac_msg5_3_two_owner_booking_dedup_timeout_and_idempotent_compensation() {
    if let Ok(mode) = env::var("RELEGA_MSG5_WF_CHILD") {
        let db = env::var("RELEGA_MSG5_WF_DB").expect("db");
        run_wf_resume_child(&mode, Path::new(&db));
        return;
    }

    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("booking_msg5_3.sqlite");
    let clock = ManualClock::new(10_000);

    let booking_addr = "booking:bk-1";
    let inv_addr = "inventory:patio-19:00";

    // Process 1: confirm booking twice (deduplicated!), release worker while waiting on Owner 2.
    let reserve_cmd = {
        let host = SqliteDurableHost::open_with_clock(&db_path, clock.clone()).expect("open p1");
        host.claim_owner(booking_addr, "proc-1", 1)
            .expect("claim b");
        host.claim_owner(inv_addr, "inv-1", 1).expect("claim i");

        let confirm = BookingInput::ConfirmBooking {
            confirmation_key: String::from("guest-confirm-1"),
            guest_id: String::from("anya"),
            slot: String::from("patio-19:00"),
            guests: 4,
            deposit_cents: 5_000,
            step_timeout_ms: 5_000,
        };
        let (st1, cmds1, released) = step_sqlite_workflow(
            &host,
            booking_addr,
            "proc-1",
            1,
            "confirm:1",
            &confirm,
            10_000,
        );
        assert_eq!(st1.step, "awaiting_table_hold");
        assert_eq!(st1.status, WorkflowStatus::Waiting);
        assert!(released);
        assert_eq!(cmds1.len(), 1);

        // Duplicate confirmation with a DIFFERENT receipt key but SAME confirmation_key -> zero 2nd command.
        let (st_dup, cmds_dup, _) = step_sqlite_workflow(
            &host,
            booking_addr,
            "proc-1",
            1,
            "confirm:1-retry-new-key",
            &confirm,
            10_100,
        );
        assert_eq!(st_dup.step, "awaiting_table_hold");
        assert!(cmds_dup.is_empty());
        cmds1[0].clone()
    };

    // Process 2: Owner 2 (`TableInventory`) executes reserve_table (dedup 10->6 seats),
    // Owner 1 ignores wrong correlation ID, accepts matching reply -> enters `awaiting_deposit`.
    {
        let host = SqliteDurableHost::open_with_clock(&db_path, clock.clone()).expect("open p2");
        host.claim_owner(booking_addr, "proc-2", 2)
            .expect("claim b2");
        host.claim_owner(inv_addr, "inv-2", 2).expect("claim i2");

        let (ok1, hold_tok, inv_after_1) =
            step_sqlite_inventory(&host, inv_addr, "inv-2", 2, &reserve_cmd, "bk-1", 4);
        let (ok2, hold_tok_dup, inv_after_2) =
            step_sqlite_inventory(&host, inv_addr, "inv-2", 2, &reserve_cmd, "bk-1", 4);
        assert!(ok1 && ok2 && hold_tok == hold_tok_dup);
        assert_eq!(inv_after_1.available_seats, 6);
        assert_eq!(inv_after_2.available_seats, 6);

        let (st_ignored, cmds_ignored, _) = step_sqlite_workflow(
            &host,
            booking_addr,
            "proc-2",
            2,
            "reply:wrong-corr",
            &BookingInput::TableHoldReply {
                correlation_id: String::from("corr:other:table"),
                ok: true,
                detail: hold_tok.clone(),
            },
            11_000,
        );
        assert_eq!(st_ignored.step, "awaiting_table_hold");
        assert!(cmds_ignored.is_empty());

        let (st2, cmds2, released) = step_sqlite_workflow(
            &host,
            booking_addr,
            "proc-2",
            2,
            "reply:table-ok",
            &BookingInput::TableHoldReply {
                correlation_id: String::from("corr:bk-1:table"),
                ok: true,
                detail: hold_tok,
            },
            11_000,
        );
        assert_eq!(st2.step, "awaiting_deposit");
        assert_eq!(st2.status, WorkflowStatus::Waiting);
        assert!(released);
        assert_eq!(cmds2[0].command_id, "booking:bk-1:charge-deposit");
    }

    // Process 3 (REAL fresh OS child process!): resumes waiting workflow from SQLite,
    // admits due MSG5 timeout schedule, dispatches via `ScheduledCommandEnvelope.handler_name`,
    // runs idempotent compensation twice at Owner 2, and commits terminal `compensated`!
    let exe = env::current_exe().expect("test exe");
    let st_child = Command::new(&exe)
        .arg("--exact")
        .arg("ac_msg5_3_two_owner_booking_dedup_timeout_and_idempotent_compensation")
        .env("RELEGA_MSG5_WF_CHILD", "resume_step3")
        .env("RELEGA_MSG5_WF_DB", &db_path)
        .status()
        .expect("spawn fresh process for workflow resumption");
    assert!(
        st_child.success(),
        "fresh OS process must resume waiting workflow and complete compensation"
    );

    // Parent inspects persisted world state after child process exited!
    let host_after = SqliteDurableHost::open_with_clock(&db_path, ManualClock::new(17_000))
        .expect("open after child");
    let final_snap = host_after
        .actor(booking_addr)
        .expect("actor")
        .expect("exists")
        .snapshot;
    let final_st = WorkflowState::<BookingData>::decode_bytes(&final_snap).expect("decode final");
    assert_eq!(final_st.step, "compensated");
    assert_eq!(final_st.status, WorkflowStatus::Compensated);
    assert_eq!(
        final_st.terminal_result.as_deref(),
        Some("compensated:deposit_timeout")
    );
    assert_eq!(
        final_st.compensations[0].outcome,
        CompensationOutcome::Succeeded(b"released:bk-1".to_vec())
    );
    let inv_snap = host_after
        .actor(inv_addr)
        .expect("inv")
        .expect("exists")
        .snapshot;
    let inv_final: TableInventory = serde_json::from_slice(&inv_snap).expect("decode inv");
    assert_eq!(inv_final.available_seats, 10);

    // Also verify `awaiting_table_hold` retry timeout schedules a 2nd timer and reaches `timed_out` cleanly!
    let bk_timeout = "booking:bk-to";
    host_after
        .claim_owner(bk_timeout, "proc-to", 1)
        .expect("claim to");
    let (st_wait, _, _) = step_sqlite_workflow(
        &host_after,
        bk_timeout,
        "proc-to",
        1,
        "to:confirm",
        &BookingInput::ConfirmBooking {
            confirmation_key: String::from("c-to"),
            guest_id: String::from("viktor"),
            slot: String::from("patio-21:00"),
            guests: 2,
            deposit_cents: 1_000,
            step_timeout_ms: 2_000,
        },
        17_000,
    );
    assert_eq!(st_wait.step, "awaiting_table_hold");
    let (st_retry, retry_cmds, _) = step_sqlite_workflow(
        &host_after,
        bk_timeout,
        "proc-to",
        1,
        "to:timeout-1",
        &BookingInput::StepTimeout {
            step: String::from("awaiting_table_hold"),
        },
        19_000,
    );
    assert_eq!(st_retry.step, "awaiting_table_hold");
    assert_eq!(retry_cmds.len(), 1);
    assert!(
        host_after
            .schedule("wf-timeout:bk-to:table-retry")
            .expect("retry timer")
            .expect("scheduled")
            .active,
        "retry must schedule a second timeout so unreachable Owner 2 cannot stall forever"
    );
    let (st_timed_out, _, _) = step_sqlite_workflow(
        &host_after,
        bk_timeout,
        "proc-to",
        1,
        "to:timeout-2",
        &BookingInput::StepTimeout {
            step: String::from("awaiting_table_hold"),
        },
        21_000,
    );
    assert_eq!(st_timed_out.step, "timed_out");
    assert_eq!(st_timed_out.status, WorkflowStatus::Failed);
    assert_eq!(
        st_timed_out.terminal_result.as_deref(),
        Some("failed:table_hold_timeout")
    );
}

fn run_wf_resume_child(mode: &str, db_path: &Path) {
    assert_eq!(mode, "resume_step3");
    let booking_addr = "booking:bk-1";
    let inv_addr = "inventory:patio-19:00";
    let clock = ManualClock::new(16_000);
    let host = SqliteDurableHost::open_with_clock(db_path, clock).expect("open p3");
    host.claim_owner(booking_addr, "proc-3", 3)
        .expect("claim b3");
    host.claim_owner(inv_addr, "inv-3", 3).expect("claim i3");

    let report = host.admit_due_msg5(None).expect("fire deposit timeout");
    assert_eq!(report.admitted.len(), 1);
    assert_eq!(report.admitted[0].schedule_id, "wf-timeout:bk-1:deposit");

    // Fresh process routes purely from `durable_inbox` metadata (`ScheduledCommandEnvelope.handler_name`)!
    let head = host
        .peek_head(booking_addr)
        .expect("peek")
        .expect("timeout inbox head");
    assert_eq!(head.codec, SCHEDULE_INBOX_CODEC);
    let sched_env =
        ScheduledCommandEnvelope::decode_bytes(&head.payload).expect("decode schedule envelope");
    assert_eq!(sched_env.handler_name, "workflow_timeout");
    let timeout_input: BookingInput =
        serde_json::from_slice(&sched_env.payload).expect("decode timeout input");

    let actor = host.actor(booking_addr).expect("actor").expect("exists");
    let cur = WorkflowState::<BookingData>::decode_bytes(&actor.snapshot).expect("decode");
    let decision = BookingCoordinator::step(&cur, &timeout_input, 16_000);
    assert_eq!(decision.next_state.step, "compensating_table_hold");
    assert_eq!(decision.next_state.status, WorkflowStatus::Compensating);
    let comp_cmd = decision.emit_commands[0].clone();
    assert_eq!(comp_cmd.command_id, "booking:bk-1:compensate-release-table");

    host.complete_turn_with_schedules(
        TurnCommit {
            address: booking_addr.to_owned(),
            expected_seq: head.seq,
            expected_revision: actor.revision,
            owner_id: String::from("proc-3"),
            owner_epoch: 3,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: decision.next_state.encode_bytes().expect("enc"),
                cached_reply: None,
                operation_key: None,
                facts: vec![],
                effects: vec![OutboxSpec {
                    target: comp_cmd.target_owner.clone(),
                    payload: serde_json::to_vec(&comp_cmd).expect("enc"),
                    idempotent: true,
                }],
            },
            receipt_ttl: None,
        },
        &decision.schedule_ops,
    )
    .expect("commit compensation emit");

    // Owner 2 executes idempotent compensation twice -> seats restored cleanly to 10 (never 14!).
    let (c_ok1, c_det1, inv1) =
        step_sqlite_inventory(&host, inv_addr, "inv-3", 3, &comp_cmd, "bk-1", 4);
    let (c_ok2, c_det2, inv2) =
        step_sqlite_inventory(&host, inv_addr, "inv-3", 3, &comp_cmd, "bk-1", 4);
    assert!(c_ok1 && c_ok2 && c_det1 == c_det2);
    assert_eq!(inv1.available_seats, 10);
    assert_eq!(inv2.available_seats, 10);

    let (final_st, _, _) = step_sqlite_workflow(
        &host,
        booking_addr,
        "proc-3",
        3,
        "reply:comp-ok",
        &BookingInput::CompensationReply {
            correlation_id: String::from("corr:bk-1:comp-table"),
            ok: true,
            detail: c_det1,
        },
        16_500,
    );
    assert_eq!(final_st.step, "compensated");
}

#[expect(
    clippy::too_many_lines,
    reason = "exercises booking commit, Unknown outbox blocking, visibility, and reconciliation"
)]
#[test]
fn ac_msg5_3_unresolved_external_notification_remains_visible_and_reconcilable() {
    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("booking_unknown_notify.sqlite");
    let clock = ManualClock::new(20_000);
    let bk2 = "booking:bk-2";
    let host = SqliteDurableHost::open_with_clock(&db_path, clock).expect("open part 2");
    host.claim_owner(bk2, "proc-4", 1).expect("claim bk2");
    let _ = step_sqlite_workflow(
        &host,
        bk2,
        "proc-4",
        1,
        "bk2:confirm",
        &BookingInput::ConfirmBooking {
            confirmation_key: String::from("c-bk2"),
            guest_id: String::from("boris"),
            slot: String::from("patio-19:00"),
            guests: 2,
            deposit_cents: 2_000,
            step_timeout_ms: 5_000,
        },
        20_000,
    );
    let _ = step_sqlite_workflow(
        &host,
        bk2,
        "proc-4",
        1,
        "bk2:table",
        &BookingInput::TableHoldReply {
            correlation_id: String::from("corr:bk-2:table"),
            ok: true,
            detail: String::from("hold:bk-2"),
        },
        20_500,
    );
    let (st_notify, _, _) = step_sqlite_workflow(
        &host,
        bk2,
        "proc-4",
        1,
        "bk2:deposit",
        &BookingInput::DepositReply {
            correlation_id: String::from("corr:bk-2:deposit"),
            ok: true,
            detail: String::from("paid"),
        },
        21_000,
    );
    assert_eq!(st_notify.step, "awaiting_notification");

    for _ in 0..2 {
        let earlier = host
            .claim_next_effect(bk2, "proc-4", 1)
            .expect("claim earlier")
            .expect("earlier effect");
        assert!(earlier.idempotent);
        host.mark_effect_delivered(&earlier.id, "proc-4", 1)
            .expect("deliver earlier");
    }
    let eff = host
        .claim_next_effect(bk2, "proc-4", 1)
        .expect("claim notify")
        .expect("effect exists");
    assert!(!eff.idempotent);
    host.mark_effect_unknown(&eff.id, "proc-4", 1, "tcp reset during sendMessage")
        .expect("mark unknown");
    assert!(matches!(
        host.claim_next_effect(bk2, "proc-4", 1),
        Err(DurableError::BlockedByUnknown(_))
    ));
    let outbox = host.outbox_for(bk2).expect("outbox");
    assert!(outbox.iter().any(|e| e.status == EffectStatus::Unknown));

    let (st_unknown, _, _) = step_sqlite_workflow(
        &host,
        bk2,
        "proc-4",
        1,
        "bk2:notify-unknown",
        &BookingInput::NotificationOutcome {
            effect_id: String::from("booking:bk-2:notify"),
            status: ExternalSendStatus::Unknown(String::from("tcp reset during sendMessage")),
        },
        21_500,
    );
    assert_eq!(st_unknown.step, "confirmed_notification_unknown");
    assert_eq!(st_unknown.status, WorkflowStatus::Completed);
    assert!(st_unknown.has_unresolved_external_send());
    assert_eq!(
        st_unknown.terminal_result.as_deref(),
        Some("confirmed:notification_unknown")
    );

    // Reconciliation clears `Unknown` and `outstanding_commands` cleanly!
    let (st_reconciled, _, _) = step_sqlite_workflow(
        &host,
        bk2,
        "proc-4",
        1,
        "bk2:notify-reconciled",
        &BookingInput::NotificationOutcome {
            effect_id: String::from("booking:bk-2:notify"),
            status: ExternalSendStatus::Delivered,
        },
        22_000,
    );
    assert_eq!(st_reconciled.step, "confirmed");
    assert!(!st_reconciled.has_unresolved_external_send());
    assert!(st_reconciled.pending_command_ids().is_empty());
}

async fn start_voters(
    dirs: &[PathBuf; 3],
    pki: &BTreeMap<NodeId, NodeTlsMaterial>,
) -> [ClusterNode; 3] {
    let mut nodes = Vec::with_capacity(3);
    for (idx, &id) in VOTERS.iter().enumerate() {
        let cfg = NodeConfig::voter(
            "msg5-cluster",
            id,
            VOTERS,
            dirs[idx].clone(),
            pki[&id].clone(),
        );
        nodes.push(ClusterNode::start(cfg).await.expect("start voter"));
    }
    let addrs: Vec<_> = nodes
        .iter()
        .map(|n| (n.node_id(), n.listen_addr()))
        .collect();
    for node in &nodes {
        for &(peer_id, addr) in &addrs {
            if peer_id != node.node_id() {
                node.connect_peer(peer_id, addr).await.expect("connect");
            }
        }
    }
    nodes.try_into().expect("three voters")
}

async fn run_cluster_workflow_step(
    node: &ClusterNode,
    key: &ChatKey,
    owner: Owner,
    update_id: i64,
    input: &BookingInput,
    now_ms: u64,
) -> WorkflowState<BookingData> {
    let payload = serde_json::to_vec(input).expect("encode input");
    let admitted = node
        .propose(
            0,
            ClusterCommand::Admit {
                key: key.clone(),
                update_id,
                payload,
            },
            DEADLINE,
        )
        .await
        .expect("cluster admit");
    let Outcome::Admitted(seq) = admitted else {
        panic!("expected Admitted, got {admitted:?}");
    };
    let view = node
        .read_chat_quorum(0, key.clone(), DEADLINE)
        .await
        .expect("read quorum")
        .expect("chat exists");
    let current = if view.snapshot.is_empty() {
        BookingCoordinator::initial_state("bk-eq")
    } else {
        WorkflowState::<BookingData>::decode_bytes(&view.snapshot).expect("decode snapshot")
    };
    let begin = node
        .propose(
            0,
            ClusterCommand::Begin {
                key: key.clone(),
                owner,
                seq,
            },
            DEADLINE,
        )
        .await
        .expect("begin");
    let Outcome::Begun(ticket) = begin else {
        panic!("expected Begun, got {begin:?}");
    };
    let decision = BookingCoordinator::step(&current, input, now_ms);
    let intents: Vec<Vec<u8>> = decision
        .emit_commands
        .iter()
        .map(|c| serde_json::to_vec(c).expect("encode intent"))
        .collect();
    let fin = node
        .propose(
            0,
            ClusterCommand::Finish {
                ticket,
                snapshot: decision.next_state.encode_bytes().expect("encode state"),
                intents,
            },
            DEADLINE,
        )
        .await
        .expect("finish");
    assert_eq!(fin, Outcome::Finished);
    decision.next_state
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "compares local SQLite restart and live 3-voter R6 handoff at every checkpoint"
)]
async fn ac_msg5_4_local_restart_and_live_r6_handoff_produce_identical_workflow_checkpoints() {
    let temp = TempDir::new().expect("tempdir");
    let db_path = temp.path().join("local_equiv.sqlite");
    let dirs = [
        temp.path().join("v1"),
        temp.path().join("v2"),
        temp.path().join("v3"),
    ];
    let pki = generate_cluster_pki("msg5-cluster", &VOTERS);
    let [n1, n2, n3] = start_voters(&dirs, &pki).await;

    let key = ChatKey::new(7, 505);
    let w1 = Worker { node: 1, boot: 1 };
    let w2 = Worker { node: 2, boot: 1 };
    let w3 = Worker { node: 3, boot: 1 };

    let owner1 = match n1
        .propose(
            0,
            ClusterCommand::Claim {
                key: key.clone(),
                worker: w1,
            },
            DEADLINE,
        )
        .await
        .expect("claim w1")
    {
        Outcome::Owned(o) => o,
        other => panic!("expected Owned, got {other:?}"),
    };

    let inputs = [
        (
            1_i64,
            10_000_u64,
            BookingInput::ConfirmBooking {
                confirmation_key: String::from("eq-confirm"),
                guest_id: String::from("anya"),
                slot: String::from("terrace-20:00"),
                guests: 3,
                deposit_cents: 4_500,
                step_timeout_ms: 5_000,
            },
        ),
        (
            2_i64,
            10_500_u64,
            BookingInput::TableHoldReply {
                correlation_id: String::from("corr:bk-eq:table"),
                ok: true,
                detail: String::from("hold:bk-eq"),
            },
        ),
        (
            3_i64,
            15_500_u64,
            BookingInput::StepTimeout {
                step: String::from("awaiting_deposit"),
            },
        ),
        (
            4_i64,
            16_000_u64,
            BookingInput::CompensationReply {
                correlation_id: String::from("corr:bk-eq:comp-table"),
                ok: true,
                detail: String::from("released:bk-eq"),
            },
        ),
    ];

    // Steps 1 & 2 -> Waiting at `awaiting_deposit`
    let local_wait = {
        let host =
            SqliteDurableHost::open_with_clock(&db_path, ManualClock::new(10_000)).expect("db1");
        host.claim_owner("booking:bk-eq", "local-p1", 1)
            .expect("claim");
        let _ = step_sqlite_workflow(
            &host,
            "booking:bk-eq",
            "local-p1",
            1,
            "eq:1",
            &inputs[0].2,
            inputs[0].1,
        );
        step_sqlite_workflow(
            &host,
            "booking:bk-eq",
            "local-p1",
            1,
            "eq:2",
            &inputs[1].2,
            inputs[1].1,
        )
        .0
    };

    let _ =
        run_cluster_workflow_step(&n1, &key, owner1, inputs[0].0, &inputs[0].2, inputs[0].1).await;
    let cluster_wait =
        run_cluster_workflow_step(&n1, &key, owner1, inputs[1].0, &inputs[1].2, inputs[1].1).await;

    // Live R6 handoff n1 -> n2 while Waiting at `awaiting_deposit`
    let owner2 = n1
        .handoff(
            0,
            key.clone(),
            owner1,
            w2,
            |snap| {
                WorkflowState::<BookingData>::decode_bytes(snap)
                    .is_ok_and(|s| s.schema_version == 1)
            },
            DEADLINE,
        )
        .await
        .expect("R6 handoff n1 -> n2");

    let local_reopened_wait = {
        let host =
            SqliteDurableHost::open_with_clock(&db_path, ManualClock::new(11_000)).expect("db2");
        let snap = host
            .actor("booking:bk-eq")
            .expect("actor")
            .expect("exists")
            .snapshot;
        WorkflowState::<BookingData>::decode_bytes(&snap).expect("decode local wait")
    };
    let cluster_post_handoff_wait = {
        let view = n2
            .read_chat_quorum(0, key.clone(), DEADLINE)
            .await
            .expect("quorum read n2")
            .expect("chat");
        WorkflowState::<BookingData>::decode_bytes(&view.snapshot).expect("decode cluster wait")
    };
    assert_eq!(local_wait, local_reopened_wait);
    assert_eq!(cluster_wait, cluster_post_handoff_wait);
    assert_eq!(local_reopened_wait.step, cluster_post_handoff_wait.step);
    assert_eq!(local_reopened_wait.step, "awaiting_deposit");
    assert_eq!(
        local_reopened_wait.pending_command_ids(),
        cluster_post_handoff_wait.pending_command_ids()
    );
    assert_eq!(
        local_reopened_wait.pending_command_ids(),
        vec!["booking:bk-eq:charge-deposit"]
    );

    // Step 3 (admitted deposit timeout -> Compensating) -> Local restart vs R6 handoff n2 -> n3
    let local_comp = {
        let host =
            SqliteDurableHost::open_with_clock(&db_path, ManualClock::new(15_500)).expect("db2b");
        host.claim_owner("booking:bk-eq", "local-p2", 2)
            .expect("claim 2");
        step_sqlite_workflow(
            &host,
            "booking:bk-eq",
            "local-p2",
            2,
            "eq:3",
            &inputs[2].2,
            inputs[2].1,
        )
        .0
    };

    let cluster_comp =
        run_cluster_workflow_step(&n2, &key, owner2, inputs[2].0, &inputs[2].2, inputs[2].1).await;
    let owner3 = n2
        .handoff(
            0,
            key.clone(),
            owner2,
            w3,
            |snap| {
                WorkflowState::<BookingData>::decode_bytes(snap)
                    .is_ok_and(|s| s.schema_version == 1)
            },
            DEADLINE,
        )
        .await
        .expect("R6 handoff n2 -> n3");

    assert_eq!(local_comp.step, cluster_comp.step);
    assert_eq!(local_comp.step, "compensating_table_hold");
    assert_eq!(
        local_comp.pending_command_ids(),
        cluster_comp.pending_command_ids()
    );
    assert_eq!(
        local_comp.pending_command_ids(),
        vec!["booking:bk-eq:compensate-release-table"]
    );

    // Step 4 (compensation reply -> terminal `compensated`)
    let local_final = {
        let host =
            SqliteDurableHost::open_with_clock(&db_path, ManualClock::new(16_000)).expect("db3");
        host.claim_owner("booking:bk-eq", "local-p3", 3)
            .expect("claim 3");
        step_sqlite_workflow(
            &host,
            "booking:bk-eq",
            "local-p3",
            3,
            "eq:4",
            &inputs[3].2,
            inputs[3].1,
        )
        .0
    };
    let cluster_final =
        run_cluster_workflow_step(&n3, &key, owner3, inputs[3].0, &inputs[3].2, inputs[3].1).await;

    assert_eq!(local_final.step, cluster_final.step);
    assert_eq!(local_final.status, cluster_final.status);
    assert_eq!(
        local_final.pending_command_ids(),
        cluster_final.pending_command_ids()
    );
    assert_eq!(local_final.compensations, cluster_final.compensations);
    assert_eq!(local_final.terminal_result, cluster_final.terminal_result);
    assert_eq!(
        local_final.terminal_result.as_deref(),
        Some("compensated:deposit_timeout")
    );

    n1.shutdown().await;
    n2.shutdown().await;
    n3.shutdown().await;
}
