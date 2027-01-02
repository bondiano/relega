//! Stage 1 X01 verification: executable architectural contracts for the two canonical examples
//! (Support Case and Room Reservation) over `relega_core::domain`.
//!
//! Proves for BOTH examples:
//! - static `DomainContract` completeness across all three `ContractViolationKind` axes;
//! - canonical end-to-end success outcome through `Entity<K, A>`;
//! - at least one verified counterexample each for `Model`, `DistributedExecution`, and `DataAccess`.

use relega_core::domain::{
    Address, Aggregate, ContractCounterexample, ContractViolationKind, DomainContract, EffectClass,
    Entity, Envelope, Submission, SubmitError,
};

// ============================================================================
// Example 1: Support Case (`support.case`, namespace 1001)
// ============================================================================

const SUPPORT_CASE_NAMESPACE: u64 = 1001;

const SUPPORT_CASE_CONTRACT: DomainContract = DomainContract {
    name: "support.case",
    namespace: SUPPORT_CASE_NAMESPACE,
    data_owner: "SupportCase aggregate keyed by Address(1001, (org_id, case_id))",
    commands: &[
        "OpenCase",
        "AssignOperator",
        "PostPublicReply",
        "PostInternalNote",
        "RevokeParticipant",
        "CloseCase",
    ],
    events: &[
        "CaseOpened",
        "OperatorAssigned",
        "PublicReplyRecorded",
        "InternalNoteRecorded",
        "ParticipantRevoked",
        "CaseClosed",
    ],
    allowed_effects: &[
        EffectClass::PureStateOnly,
        EffectClass::CommittedOutboxJob,
        EffectClass::DomainFactPublication,
    ],
    invariants: &[
        "SC-INV-1: InternalNoteRecorded never targets external customer bindings and cannot be authored by a customer",
        "SC-INV-2: Revoked participants and closed cases reject new messages",
        "SC-INV-3: (Address, command_id) enforces idempotency, conflict rejection, and single-writer fencing",
        "SC-INV-4: Commands must match the owning org_id and Address; no cross-org access",
    ],
    success_outcome: "Customer opens case -> operator assigned -> internal note routed internal-only -> public reply routed externally with idempotent duplicate suppression",
    counterexamples: &[
        ContractCounterexample {
            kind: ContractViolationKind::Model,
            id: "SC-CE-MODEL-1",
            scenario: "Customer posts internal note, revoked participant posts reply, or message sent to closed case",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DistributedExecution,
            id: "SC-CE-DIST-1",
            scenario: "Retry reuses command_id with mutated payload (Conflict), races while previous fact is Pending, or replays Stale command_id",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DataAccess,
            id: "SC-CE-DATA-1",
            scenario: "Foreign organization targets case or command arrives at wrong aggregate Address",
        },
    ],
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Customer,
    Operator,
    Engineer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Audience {
    InternalOnly,
    ExternalAndInternal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SupportCase {
    org_id: &'static str,
    open: bool,
    closed: bool,
    revision: u64,
    assigned_operator: Option<&'static str>,
    revoked_accounts: Vec<&'static str>,
    recorded: Vec<(Audience, &'static str)>,
}

impl SupportCase {
    const fn new(org_id: &'static str) -> Self {
        Self {
            org_id,
            open: false,
            closed: false,
            revision: 0,
            assigned_operator: None,
            revoked_accounts: Vec::new(),
            recorded: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CaseCommand {
    Open {
        org_id: &'static str,
    },
    AssignOperator {
        org_id: &'static str,
        operator_id: &'static str,
    },
    PostInternalNote {
        org_id: &'static str,
        author_id: &'static str,
        role: Role,
        text: &'static str,
    },
    PostPublicReply {
        org_id: &'static str,
        author_id: &'static str,
        role: Role,
        text: &'static str,
    },
    RevokeParticipant {
        org_id: &'static str,
        target_id: &'static str,
    },
    Close {
        org_id: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum CaseEvent {
    Opened,
    OperatorAssigned(&'static str),
    MessageRecorded {
        audience: Audience,
        text: &'static str,
    },
    ParticipantRevoked(&'static str),
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaseRejection {
    CrossOrganizationAccess,
    CaseNotOpen,
    CaseClosed,
    ForbiddenRole,
    ParticipantRevoked,
}

impl Aggregate for SupportCase {
    type Command = CaseCommand;
    type Event = CaseEvent;
    type Rejection = CaseRejection;

    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        let cmd_org = match command {
            CaseCommand::Open { org_id }
            | CaseCommand::AssignOperator { org_id, .. }
            | CaseCommand::PostInternalNote { org_id, .. }
            | CaseCommand::PostPublicReply { org_id, .. }
            | CaseCommand::RevokeParticipant { org_id, .. }
            | CaseCommand::Close { org_id } => *org_id,
        };
        if cmd_org != self.org_id {
            return Err(CaseRejection::CrossOrganizationAccess);
        }
        match *command {
            CaseCommand::Open { .. } => {
                if self.closed {
                    return Err(CaseRejection::CaseClosed);
                }
                Ok(CaseEvent::Opened)
            }
            CaseCommand::AssignOperator { operator_id, .. } => {
                if !self.open {
                    return Err(CaseRejection::CaseNotOpen);
                }
                if self.closed {
                    return Err(CaseRejection::CaseClosed);
                }
                Ok(CaseEvent::OperatorAssigned(operator_id))
            }
            CaseCommand::PostInternalNote {
                author_id,
                role,
                text,
                ..
            } => {
                if !self.open {
                    return Err(CaseRejection::CaseNotOpen);
                }
                if self.closed {
                    return Err(CaseRejection::CaseClosed);
                }
                if role == Role::Customer {
                    return Err(CaseRejection::ForbiddenRole);
                }
                if self.revoked_accounts.contains(&author_id) {
                    return Err(CaseRejection::ParticipantRevoked);
                }
                Ok(CaseEvent::MessageRecorded {
                    audience: Audience::InternalOnly,
                    text,
                })
            }
            CaseCommand::PostPublicReply {
                author_id, text, ..
            } => {
                if !self.open {
                    return Err(CaseRejection::CaseNotOpen);
                }
                if self.closed {
                    return Err(CaseRejection::CaseClosed);
                }
                if self.revoked_accounts.contains(&author_id) {
                    return Err(CaseRejection::ParticipantRevoked);
                }
                Ok(CaseEvent::MessageRecorded {
                    audience: Audience::ExternalAndInternal,
                    text,
                })
            }
            CaseCommand::RevokeParticipant { target_id, .. } => {
                if !self.open {
                    return Err(CaseRejection::CaseNotOpen);
                }
                Ok(CaseEvent::ParticipantRevoked(target_id))
            }
            CaseCommand::Close { .. } => {
                if !self.open {
                    return Err(CaseRejection::CaseNotOpen);
                }
                Ok(CaseEvent::Closed)
            }
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        let mut next = self.clone();
        next.revision = next.revision.saturating_add(1);
        match *event {
            CaseEvent::Opened => next.open = true,
            CaseEvent::OperatorAssigned(op) => next.assigned_operator = Some(op),
            CaseEvent::MessageRecorded { audience, text } => next.recorded.push((audience, text)),
            CaseEvent::ParticipantRevoked(target) => next.revoked_accounts.push(target),
            CaseEvent::Closed => next.closed = true,
        }
        next
    }
}

// ============================================================================
// Example 2: Room Reservation (`booking.room`, namespace 2001)
// ============================================================================

const ROOM_RESERVATION_NAMESPACE: u64 = 2001;

const ROOM_RESERVATION_CONTRACT: DomainContract = DomainContract {
    name: "booking.room",
    namespace: ROOM_RESERVATION_NAMESPACE,
    data_owner: "RoomReservation aggregate keyed by Address(2001, room_id)",
    commands: &[
        "PlaceHold",
        "ConfirmReservation",
        "CancelReservation",
        "ExpireHold",
    ],
    events: &[
        "HoldPlaced",
        "ReservationConfirmed",
        "ReservationCancelled",
        "HoldExpired",
    ],
    allowed_effects: &[
        EffectClass::PureStateOnly,
        EffectClass::DurableRevisionTimer,
        EffectClass::DomainFactPublication,
    ],
    invariants: &[
        "RR-INV-1: Active Held/Confirmed intervals for a room never overlap and always satisfy start < end",
        "RR-INV-2: Confirmed/Cancelled/Expired reservations never regress and enforce revision monotonicity",
        "RR-INV-3: ExpireHold fires only for matching (reservation_id, expected_revision) when now_ms >= expires_at_ms",
        "RR-INV-4: Overlap and tenant ownership checks read only authoritative aggregate state, never a stale projection",
    ],
    success_outcome: "Hold placed with revision-guarded expiry timer -> confirmed at revision 2 -> stale expiry timer rejected without losing confirmed booking",
    counterexamples: &[
        ContractCounterexample {
            kind: ContractViolationKind::Model,
            id: "RR-CE-MODEL-1",
            scenario: "Overlapping hold interval or invalid start >= end interval rejected",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DistributedExecution,
            id: "RR-CE-DIST-1",
            scenario: "Delayed ExpireHold(revision=1) arrives after confirm at revision 2, or duplicate command_id carries mutated payload",
        },
        ContractCounterexample {
            kind: ContractViolationKind::DataAccess,
            id: "RR-CE-DATA-1",
            scenario: "Command addressed to wrong room or foreign tenant, or relying on stale read-model projection to bypass overlap check",
        },
    ],
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BookingStatus {
    Held,
    Confirmed,
    Expired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BookingEntry {
    reservation_id: &'static str,
    start_ms: u64,
    end_ms: u64,
    expires_at_ms: u64,
    revision: u64,
    status: BookingStatus,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RoomReservation {
    tenant_id: &'static str,
    entries: Vec<BookingEntry>,
}

impl RoomReservation {
    const fn new(tenant_id: &'static str) -> Self {
        Self {
            tenant_id,
            entries: Vec::new(),
        }
    }

    fn overlaps_active(&self, start_ms: u64, end_ms: u64) -> bool {
        self.entries.iter().any(|entry| {
            matches!(entry.status, BookingStatus::Held | BookingStatus::Confirmed)
                && start_ms < entry.end_ms
                && entry.start_ms < end_ms
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum BookingCommand {
    PlaceHold {
        tenant_id: &'static str,
        reservation_id: &'static str,
        start_ms: u64,
        end_ms: u64,
        expires_at_ms: u64,
    },
    Confirm {
        tenant_id: &'static str,
        reservation_id: &'static str,
        expected_revision: u64,
    },
    ExpireHold {
        reservation_id: &'static str,
        expected_revision: u64,
        now_ms: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum BookingEvent {
    HoldPlaced {
        reservation_id: &'static str,
        start_ms: u64,
        end_ms: u64,
        expires_at_ms: u64,
        revision: u64,
    },
    Confirmed {
        reservation_id: &'static str,
        revision: u64,
    },
    Expired {
        reservation_id: &'static str,
        revision: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BookingRejection {
    WrongTenant,
    InvalidInterval,
    OverlappingSlot,
    NotFound,
    StaleRevision,
    NotExpiredYet,
    NotHeld,
}

impl Aggregate for RoomReservation {
    type Command = BookingCommand;
    type Event = BookingEvent;
    type Rejection = BookingRejection;

    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        match *command {
            BookingCommand::PlaceHold {
                tenant_id,
                reservation_id,
                start_ms,
                end_ms,
                expires_at_ms,
            } => {
                if tenant_id != self.tenant_id {
                    return Err(BookingRejection::WrongTenant);
                }
                if start_ms >= end_ms {
                    return Err(BookingRejection::InvalidInterval);
                }
                if self.overlaps_active(start_ms, end_ms) {
                    return Err(BookingRejection::OverlappingSlot);
                }
                Ok(BookingEvent::HoldPlaced {
                    reservation_id,
                    start_ms,
                    end_ms,
                    expires_at_ms,
                    revision: 1,
                })
            }
            BookingCommand::Confirm {
                tenant_id,
                reservation_id,
                expected_revision,
            } => {
                if tenant_id != self.tenant_id {
                    return Err(BookingRejection::WrongTenant);
                }
                let entry = self
                    .entries
                    .iter()
                    .find(|e| e.reservation_id == reservation_id)
                    .ok_or(BookingRejection::NotFound)?;
                if entry.status != BookingStatus::Held {
                    return Err(BookingRejection::NotHeld);
                }
                if entry.revision != expected_revision {
                    return Err(BookingRejection::StaleRevision);
                }
                Ok(BookingEvent::Confirmed {
                    reservation_id,
                    revision: entry.revision + 1,
                })
            }
            BookingCommand::ExpireHold {
                reservation_id,
                expected_revision,
                now_ms,
            } => {
                let entry = self
                    .entries
                    .iter()
                    .find(|e| e.reservation_id == reservation_id)
                    .ok_or(BookingRejection::NotFound)?;
                if entry.status != BookingStatus::Held {
                    return Err(BookingRejection::NotHeld);
                }
                if entry.revision != expected_revision {
                    return Err(BookingRejection::StaleRevision);
                }
                if now_ms < entry.expires_at_ms {
                    return Err(BookingRejection::NotExpiredYet);
                }
                Ok(BookingEvent::Expired {
                    reservation_id,
                    revision: entry.revision + 1,
                })
            }
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        let mut next = self.clone();
        match *event {
            BookingEvent::HoldPlaced {
                reservation_id,
                start_ms,
                end_ms,
                expires_at_ms,
                revision,
            } => next.entries.push(BookingEntry {
                reservation_id,
                start_ms,
                end_ms,
                expires_at_ms,
                revision,
                status: BookingStatus::Held,
            }),
            BookingEvent::Confirmed {
                reservation_id,
                revision,
            } => {
                if let Some(entry) = next
                    .entries
                    .iter_mut()
                    .find(|e| e.reservation_id == reservation_id)
                {
                    entry.status = BookingStatus::Confirmed;
                    entry.revision = revision;
                }
            }
            BookingEvent::Expired {
                reservation_id,
                revision,
            } => {
                if let Some(entry) = next
                    .entries
                    .iter_mut()
                    .find(|e| e.reservation_id == reservation_id)
                {
                    entry.status = BookingStatus::Expired;
                    entry.revision = revision;
                }
            }
        }
        next
    }
}

#[test]
fn x01_both_contracts_declare_complete_counterexample_coverage() {
    assert!(SUPPORT_CASE_CONTRACT.has_complete_counterexample_coverage());
    assert!(ROOM_RESERVATION_CONTRACT.has_complete_counterexample_coverage());
    assert_ne!(
        SUPPORT_CASE_CONTRACT.namespace,
        ROOM_RESERVATION_CONTRACT.namespace
    );
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end X01 Support Case scenario covering success path plus model, distributed-execution, and data-access counterexamples"
)]
fn x01_support_case_success_and_three_axis_counterexamples() {
    let addr = Address {
        namespace: SUPPORT_CASE_NAMESPACE,
        id: ("org:acme", "case-101"),
    };
    let mut entity = Entity::new(addr, SupportCase::new("org:acme"));

    // Success path: open -> assign -> internal note -> public reply + idempotent duplicate.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 1,
            payload: CaseCommand::Open { org_id: "org:acme" },
        }),
        Ok(Submission::Committed)
    );
    assert!(entity.acknowledge(&addr, 1));

    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 2,
            payload: CaseCommand::AssignOperator {
                org_id: "org:acme",
                operator_id: "op:nina",
            },
        }),
        Ok(Submission::Committed)
    );
    assert!(entity.acknowledge(&addr, 2));

    let note_cmd = CaseCommand::PostInternalNote {
        org_id: "org:acme",
        author_id: "op:nina",
        role: Role::Operator,
        text: "Check shard lease in internal Slack only",
    };
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 3,
            payload: note_cmd.clone(),
        }),
        Ok(Submission::Committed)
    );
    // Distributed execution counterexample (Pending): next command cannot overtake unacked fact.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 4,
            payload: CaseCommand::PostPublicReply {
                org_id: "org:acme",
                author_id: "op:nina",
                role: Role::Operator,
                text: "Fix deployed",
            },
        }),
        Err(SubmitError::Pending)
    );
    // Idempotent duplicate on command_id 3 returns Duplicate without double-recording.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 3,
            payload: note_cmd,
        }),
        Ok(Submission::Duplicate)
    );
    // Distributed execution counterexample (Conflict): same command_id with mutated payload.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 3,
            payload: CaseCommand::PostPublicReply {
                org_id: "org:acme",
                author_id: "op:nina",
                role: Role::Operator,
                text: "Mutated payload",
            },
        }),
        Err(SubmitError::Conflict)
    );
    assert!(entity.acknowledge(&addr, 3));
    // Distributed execution counterexample (Stale): replaying older command_id 2.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 2,
            payload: CaseCommand::AssignOperator {
                org_id: "org:acme",
                operator_id: "op:nina",
            },
        }),
        Err(SubmitError::Stale)
    );

    // Model counterexample: customer cannot post an internal note.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 4,
            payload: CaseCommand::PostInternalNote {
                org_id: "org:acme",
                author_id: "cust:nora",
                role: Role::Customer,
                text: "Sneaky internal note",
            },
        }),
        Err(SubmitError::Rejected(CaseRejection::ForbiddenRole))
    );

    // Revoke engineer and verify revoked participant cannot post.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 5,
            payload: CaseCommand::RevokeParticipant {
                org_id: "org:acme",
                target_id: "eng:leo",
            },
        }),
        Ok(Submission::Committed)
    );
    assert!(entity.acknowledge(&addr, 5));
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 6,
            payload: CaseCommand::PostPublicReply {
                org_id: "org:acme",
                author_id: "eng:leo",
                role: Role::Engineer,
                text: "Reply after revocation",
            },
        }),
        Err(SubmitError::Rejected(CaseRejection::ParticipantRevoked))
    );

    // Data access counterexample 1: foreign organization rejected.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 7,
            payload: CaseCommand::PostPublicReply {
                org_id: "org:beta",
                author_id: "op:mallory",
                role: Role::Operator,
                text: "Cross-org injection",
            },
        }),
        Err(SubmitError::Rejected(
            CaseRejection::CrossOrganizationAccess
        ))
    );

    // Data access counterexample 2: mismatched aggregate address rejected.
    let wrong_addr = Address {
        namespace: SUPPORT_CASE_NAMESPACE,
        id: ("org:acme", "case-102"),
    };
    assert_eq!(
        entity.submit(Envelope {
            address: wrong_addr,
            command_id: 8,
            payload: CaseCommand::Close { org_id: "org:acme" },
        }),
        Err(SubmitError::WrongAddress)
    );

    // Public reply still succeeds cleanly before closing, and only 2 messages exist.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 8,
            payload: CaseCommand::PostPublicReply {
                org_id: "org:acme",
                author_id: "op:nina",
                role: Role::Operator,
                text: "Fix deployed for org:acme",
            },
        }),
        Ok(Submission::Committed)
    );
    assert!(entity.acknowledge(&addr, 8));
    assert_eq!(entity.state().recorded.len(), 2);
    assert_eq!(entity.state().recorded[0].0, Audience::InternalOnly);
    assert_eq!(entity.state().recorded[1].0, Audience::ExternalAndInternal);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "end-to-end X01 Room Reservation scenario covering success path plus model, distributed-execution, and data-access counterexamples"
)]
fn x01_room_reservation_success_and_three_axis_counterexamples() {
    let addr = Address {
        namespace: ROOM_RESERVATION_NAMESPACE,
        id: "room:alpha",
    };
    let mut entity = Entity::new(addr, RoomReservation::new("tenant:hotel-1"));

    // Success step 1: place hold [1000, 2000) expiring at 1500.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 1,
            payload: BookingCommand::PlaceHold {
                tenant_id: "tenant:hotel-1",
                reservation_id: "res-1",
                start_ms: 1000,
                end_ms: 2000,
                expires_at_ms: 1500,
            },
        }),
        Ok(Submission::Committed)
    );
    assert!(entity.acknowledge(&addr, 1));

    // Model counterexample: overlapping hold [1500, 2500) rejected even if a stale
    // projection elsewhere had not yet observed `res-1`.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 2,
            payload: BookingCommand::PlaceHold {
                tenant_id: "tenant:hotel-1",
                reservation_id: "res-overlap",
                start_ms: 1500,
                end_ms: 2500,
                expires_at_ms: 1600,
            },
        }),
        Err(SubmitError::Rejected(BookingRejection::OverlappingSlot))
    );

    // Success step 2: confirm res-1 at expected_revision = 1 -> advances to revision 2.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 3,
            payload: BookingCommand::Confirm {
                tenant_id: "tenant:hotel-1",
                reservation_id: "res-1",
                expected_revision: 1,
            },
        }),
        Ok(Submission::Committed)
    );
    assert!(entity.acknowledge(&addr, 3));

    // Distributed execution counterexample: late ExpireHold(revision=1) arrives after confirmation.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 4,
            payload: BookingCommand::ExpireHold {
                reservation_id: "res-1",
                expected_revision: 1,
                now_ms: 9999,
            },
        }),
        Err(SubmitError::Rejected(BookingRejection::NotHeld))
    );
    // Distributed execution counterexample: mutated retry on command_id 4 -> Conflict.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 4,
            payload: BookingCommand::PlaceHold {
                tenant_id: "tenant:hotel-1",
                reservation_id: "res-2",
                start_ms: 3000,
                end_ms: 4000,
                expires_at_ms: 3500,
            },
        }),
        Err(SubmitError::Conflict)
    );

    // Data access counterexample 1: foreign tenant cannot hold room:alpha.
    assert_eq!(
        entity.submit(Envelope {
            address: addr,
            command_id: 5,
            payload: BookingCommand::PlaceHold {
                tenant_id: "tenant:other",
                reservation_id: "res-cross-tenant",
                start_ms: 3000,
                end_ms: 4000,
                expires_at_ms: 3500,
            },
        }),
        Err(SubmitError::Rejected(BookingRejection::WrongTenant))
    );
    // Data access counterexample 2: wrong room address rejected by Entity host.
    let other_room = Address {
        namespace: ROOM_RESERVATION_NAMESPACE,
        id: "room:beta",
    };
    assert_eq!(
        entity.submit(Envelope {
            address: other_room,
            command_id: 6,
            payload: BookingCommand::PlaceHold {
                tenant_id: "tenant:hotel-1",
                reservation_id: "res-beta",
                start_ms: 3000,
                end_ms: 4000,
                expires_at_ms: 3500,
            },
        }),
        Err(SubmitError::WrongAddress)
    );

    // Confirmed reservation remains intact.
    assert_eq!(entity.state().entries.len(), 1);
    assert_eq!(entity.state().entries[0].status, BookingStatus::Confirmed);
    assert_eq!(entity.state().entries[0].revision, 2);
}
