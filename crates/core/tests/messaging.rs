//! In-process tests covering multi-producer identity, delivery operations,
//! scope migrations, read-only queries, signal coalescing, and full-inbox retries.

use relega_core::domain::{Address, Aggregate, Entity, Envelope, Submission};
use relega_core::messaging::{
    AdmissionLevel, AuthPrincipal, CommandOutcome, ENVELOPE_VERSION, MessageEnvelope, MessageError,
    MessageHost, Operation, OperationStatus, ProducerCounter, ProducerId, ReceiptScopeMigration,
    ReceiptScopeVersion,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RoomCounter {
    visitors: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Visit(u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Visited {
    total: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    EmptyGroup,
    Full,
}

impl Aggregate for RoomCounter {
    type Command = Visit;
    type Event = Visited;
    type Rejection = Refusal;

    fn decide(&self, command: &Visit) -> Result<Visited, Refusal> {
        if command.0 == 0 {
            return Err(Refusal::EmptyGroup);
        }
        self.visitors
            .checked_add(u32::from(command.0))
            .map(|total| Visited { total })
            .ok_or(Refusal::Full)
    }

    fn evolve(&self, event: &Visited) -> Self {
        Self {
            visitors: event.total,
        }
    }
}

fn producer(name: &str) -> (ProducerId, AuthPrincipal) {
    let id = ProducerId::try_new(name).expect("valid producer");
    let principal = AuthPrincipal::new(id.clone());
    (id, principal)
}

fn ask_visit(
    target: Address<u64>,
    source: &ProducerId,
    message_id: u64,
    visitors: u16,
) -> MessageEnvelope<u64, Visit> {
    MessageEnvelope::new(
        target,
        source.clone(),
        message_id,
        Operation::Ask,
        "Visit",
        1,
        Visit(visitors),
    )
}

fn tell_visit(
    target: Address<u64>,
    source: &ProducerId,
    message_id: u64,
    admission: AdmissionLevel,
    visitors: u16,
) -> MessageEnvelope<u64, Visit> {
    MessageEnvelope::new(
        target,
        source.clone(),
        message_id,
        Operation::Tell { admission },
        "Visit",
        1,
        Visit(visitors),
    )
}

#[test]
fn independent_producers_reuse_id_1_and_detect_conflicts() {
    let mut host = MessageHost::<u64, RoomCounter>::new(AdmissionLevel::LocalDisk, 4, 4);
    let room_a = Address {
        namespace: 1,
        id: 100,
    };
    let room_b_other_ns = Address {
        namespace: 2,
        id: 100,
    };

    let (dev_a, auth_a) = producer("device-a");
    let (dev_b, auth_b) = producer("device-b");
    let mut counter_a = ProducerCounter::new();
    let mut counter_b = ProducerCounter::new();
    let alpha_id = counter_a.next_id().expect("a1");
    let beta_id = counter_b.next_id().expect("b1");
    assert_eq!((alpha_id, beta_id), (1, 1));

    let first = host
        .ask(&auth_a, ask_visit(room_a, &dev_a, alpha_id, 1))
        .expect("producer a visit 1");
    let second = host
        .ask(&auth_b, ask_visit(room_a, &dev_b, beta_id, 1))
        .expect("producer b visit 1");
    assert!(!first.duplicate && !second.duplicate);
    assert_eq!(
        second.outcome,
        CommandOutcome::Committed {
            seq: 2,
            event: Visited { total: 2 }
        }
    );

    // Retry producer A -> returns stored outcome, count stays 2; mutated payload conflicts.
    let retry_a = host
        .ask(&auth_a, ask_visit(room_a, &dev_a, alpha_id, 1))
        .expect("retry a");
    assert!(retry_a.duplicate);
    assert_eq!((retry_a.seq, retry_a.outcome), (1, first.outcome));
    assert_eq!(
        host.ask(&auth_a, ask_visit(room_a, &dev_a, alpha_id, 5)),
        Err(MessageError::Conflict)
    );

    // Second room in another namespace stays independent even with matching key and producer.
    let other_ns = host
        .ask(&auth_a, ask_visit(room_b_other_ns, &dev_a, alpha_id, 3))
        .expect("other namespace");
    assert!(!other_ns.duplicate);
    assert_eq!(
        other_ns.outcome,
        CommandOutcome::Committed {
            seq: 1,
            event: Visited { total: 3 }
        }
    );
    assert_eq!(
        host.query(&room_a, None, false)
            .expect("room_a unchanged")
            .state
            .visitors,
        2
    );
}

#[test]
fn legacy_compatibility_explicit_migration_spoofing_and_exhaustion() {
    let room = Address {
        namespace: 1,
        id: 7,
    };
    let mut legacy = Entity::new(room, RoomCounter::default());
    assert_eq!(
        legacy.submit(Envelope {
            address: room,
            command_id: 1,
            payload: Visit(2),
        }),
        Ok(Submission::Committed)
    );

    let mut host = MessageHost::<u64, RoomCounter>::with_legacy_scope(
        AdmissionLevel::Memory,
        ReceiptScopeVersion::LegacyEntityPartition,
        4,
        4,
    );
    let (dev_a, auth_a) = producer("dev-a");
    let (dev_b, auth_b) = producer("dev-b");
    assert_eq!(
        host.ask(&auth_a, ask_visit(room, &dev_a, 1, 1)),
        Err(MessageError::AmbiguousUpgrade)
    );
    assert_eq!(
        host.migrate_scope(ReceiptScopeMigration {
            from: ReceiptScopeVersion::LegacyTelegramBot,
            to: ReceiptScopeVersion::MultiProducerV1,
            migration_version: 1,
        }),
        Err(MessageError::AmbiguousUpgrade)
    );
    host.migrate_scope(ReceiptScopeMigration {
        from: ReceiptScopeVersion::LegacyEntityPartition,
        to: ReceiptScopeVersion::MultiProducerV1,
        migration_version: 1,
    })
    .expect("valid migration");
    assert_eq!(host.scope_version(), ReceiptScopeVersion::MultiProducerV1);

    // Spoofing, invalid target, unsupported version, exhausted counter.
    assert_eq!(
        host.ask(&auth_b, ask_visit(room, &dev_a, 1, 1)),
        Err(MessageError::SpoofedSource)
    );
    assert_eq!(
        host.ask(
            &auth_a,
            ask_visit(
                Address {
                    namespace: 0,
                    id: 1
                },
                &dev_a,
                1,
                1
            )
        ),
        Err(MessageError::InvalidTarget)
    );
    let mut bad_ver = ask_visit(room, &dev_a, 1, 1);
    bad_ver.version = ENVELOPE_VERSION + 1;
    assert_eq!(
        host.ask(&auth_a, bad_ver),
        Err(MessageError::UnsupportedVersion(ENVELOPE_VERSION + 1))
    );

    let mut counter = ProducerCounter::from_next(Some(u64::MAX));
    assert_eq!(counter.next_id(), Ok(u64::MAX));
    assert_eq!(counter.next_id(), Err(MessageError::CounterExhausted));
    assert_eq!(
        ProducerId::try_new("   "),
        Err(MessageError::InvalidProducer)
    );
    assert_eq!(dev_b.as_str(), "dev-b");
}

#[test]
fn tell_and_ask_lost_reply_recovery_for_success_and_rejection() {
    let mut host = MessageHost::<u64, RoomCounter>::new(AdmissionLevel::LocalDisk, 4, 4);
    let room = Address {
        namespace: 3,
        id: 10,
    };
    let (dev_a, auth_a) = producer("web-client-1");

    assert_eq!(
        host.tell(
            &auth_a,
            tell_visit(room, &dev_a, 1, AdmissionLevel::Quorum, 1)
        ),
        Err(MessageError::UnsupportedAdmission(AdmissionLevel::Quorum))
    );
    let told = host
        .tell(
            &auth_a,
            tell_visit(room, &dev_a, 1, AdmissionLevel::LocalDisk, 2),
        )
        .expect("tell accepted");
    assert_eq!(
        (told.level, told.seq, told.duplicate),
        (AdmissionLevel::LocalDisk, 1, false)
    );
    assert_eq!(
        host.status(&room, &dev_a, 1),
        Some(OperationStatus::Pending {
            level: AdmissionLevel::LocalDisk,
            seq: 1,
        })
    );

    // Ask executes FIFO (Tell #1 then Ask #2); correlation/causation are separate from identity.
    let ask_ok = host
        .ask(
            &auth_a,
            ask_visit(room, &dev_a, 2, 3)
                .with_correlation("req-100")
                .with_causation("parent-1"),
        )
        .expect("ask ok");
    assert_eq!(
        ask_ok.outcome,
        CommandOutcome::Committed {
            seq: 2,
            event: Visited { total: 5 }
        }
    );
    assert_eq!(
        host.status(&room, &dev_a, 2),
        Some(OperationStatus::Completed(ask_ok.outcome.clone()))
    );
    let retried_ok = host
        .ask(
            &auth_a,
            ask_visit(room, &dev_a, 2, 3).with_correlation("retry-req-101"),
        )
        .expect("retry ok");
    assert!(retried_ok.duplicate);
    assert_eq!(retried_ok.outcome, ask_ok.outcome);

    // Lost reply after typed rejection resolves to cached refusal without another turn.
    let ask_rej = host
        .ask(&auth_a, ask_visit(room, &dev_a, 3, 0))
        .expect("ask refusal recorded");
    assert_eq!(
        ask_rej.outcome,
        CommandOutcome::Rejected {
            seq: 3,
            rejection: Refusal::EmptyGroup
        }
    );
    let retry_rej = host
        .ask(&auth_a, ask_visit(room, &dev_a, 3, 0))
        .expect("retry refusal");
    assert!(retry_rej.duplicate);
    assert_eq!(retry_rej.outcome, ask_rej.outcome);
}

#[test]
fn query_read_only_and_signal_coalescing_under_overload() {
    let mut host = MessageHost::<u64, RoomCounter>::new(AdmissionLevel::Memory, 2, 2);
    let room = Address {
        namespace: 4,
        id: 22,
    };
    let (dev_a, auth_a) = producer("user-1");

    assert_eq!(
        host.query(&room, Some(1), false),
        Err(MessageError::RevisionUnavailable {
            required: 1,
            current: 0
        })
    );
    let initial = host.query(&room, None, false).expect("initial query");
    assert_eq!(
        (initial.state.visitors, initial.revision, initial.stale),
        (0, 0, false)
    );
    assert!(host.published(&room).is_empty());

    host.tell(
        &auth_a,
        tell_visit(room, &dev_a, 1, AdmissionLevel::Memory, 4),
    )
    .expect("tell");
    assert!(matches!(
        host.query(&room, None, false),
        Err(MessageError::RevisionUnavailable { .. })
    ));
    let stale_view = host.query(&room, None, true).expect("explicit stale read");
    assert!(stale_view.stale);

    host.send_signal(&auth_a, room, &dev_a, "typing", "a")
        .expect("sig 1");
    host.send_signal(&auth_a, room, &dev_a, "typing", "b")
        .expect("sig 1 coalesced");
    host.send_signal(&auth_a, room, &dev_a, "presence", "online")
        .expect("sig 2");
    host.send_signal(&auth_a, room, &dev_a, "cursor", "line-9")
        .expect("sig 3 drops oldest");

    assert_eq!(
        (host.signals().coalesced(), host.signals().dropped()),
        (1, 1)
    );
    assert_eq!(
        host.signals_mut().pop(),
        Some(((room, "presence".into()), "online".into()))
    );
    assert_eq!(
        host.signals_mut().pop(),
        Some(((room, "cursor".into()), "line-9".into()))
    );
    assert!(host.published(&room).is_empty());
}

#[test]
fn order_isolation_and_retry_succeeds_even_when_inbox_is_full() {
    let mut host = MessageHost::<u64, RoomCounter>::new(AdmissionLevel::LocalDisk, 1, 2);
    let room_1 = Address {
        namespace: 5,
        id: 1,
    };
    let room_2 = Address {
        namespace: 5,
        id: 2,
    };
    let (dev_a, auth_a) = producer("gateway-independent-producer");

    let t1 = host
        .tell(
            &auth_a,
            tell_visit(room_1, &dev_a, 10, AdmissionLevel::LocalDisk, 2),
        )
        .expect("admit 10");
    assert_eq!(t1.seq, 1);

    // New input rejected when full; existing receipt retry succeeds at zero free slots.
    assert_eq!(
        host.tell(
            &auth_a,
            tell_visit(room_1, &dev_a, 11, AdmissionLevel::LocalDisk, 3)
        ),
        Err(MessageError::QueueFull)
    );
    let retry_full = host
        .tell(
            &auth_a,
            tell_visit(room_1, &dev_a, 10, AdmissionLevel::LocalDisk, 2),
        )
        .expect("retry succeeds on full inbox");
    assert_eq!((retry_full.duplicate, retry_full.seq), (true, 1));

    // Independent room_2 progresses while room_1 is full.
    let r2 = host
        .ask(&auth_a, ask_visit(room_2, &dev_a, 1, 9))
        .expect("room_2 unaffected");
    assert_eq!(
        r2.outcome,
        CommandOutcome::Committed {
            seq: 1,
            event: Visited { total: 9 }
        }
    );
    assert_eq!(
        host.process_next(&room_1),
        Some(CommandOutcome::Committed {
            seq: 1,
            event: Visited { total: 2 }
        })
    );
    assert_eq!(host.pending_len(&room_1), 0);
}
