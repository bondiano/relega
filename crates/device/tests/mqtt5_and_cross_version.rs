//! Host-side MQTT 5 `QoS` 1, bounded two-slot flash power-cycle recovery,
//! cross-version wire interoperability, and gateway capability guard tests.

use std::collections::BTreeSet;
use std::io::Cursor;

use pretty_assertions::assert_eq;
use relega_cluster_net::wire::{
    FRAME_MAGIC as RLNW_MAGIC, MAX_SUPPORTED_WIRE_VERSION, MIN_SUPPORTED_WIRE_VERSION,
    WIRE_VERSION, WireError, read_frame,
};
use relega_core::cbor::{
    CborWireError, FrameLimits, WireAck, WireEnvelope, WireFrame, WireOperation, WireSignal,
    decode_frame, encode_frame, fixtures, inspect_frame_header,
};
use relega_core::domain::Address;
use relega_core::messaging::{
    AckStatus, AdmissionLevel, AuthPrincipal, DeliveryPolicy, MessageEnvelope, MessageError,
    MessageHost, Operation, ProducerId,
};
use relega_device::mqtt5::{GatewayDelivery, provision_device_flash};
use relega_device::{
    DeviceCommandDecision, DurableGatewaySink, FLASH_FORMAT_VERSION, FLASH_MAGIC, FlashError,
    FlashFault, FlashSlot, FlashStore, LastCommandOutcome, MemoryFlash, Mqtt5Error,
    MqttDeviceClient, MqttGatewayReceiver, MqttLimits, MqttPacket, QoS, TopicAcl, decode_packet,
    encode_packet, inspect_packet_header,
};
use relega_room::{Room, Visit, Visited};
use relega_sqlite::SqliteDurableHost;
use relega_storage::{
    AdmitOutcome, AdmitRequest, FactSpec, ManualClock, StreamCheckpoint, SubscriptionPoll,
    TurnCommit, TurnCommitKind,
};

const ROOM_ADDR: Address<i64> = Address {
    namespace: 7,
    id: -42,
};
const DEVICE_ID: &str = "esp32-1";
const CMD_TOPIC: &str = "relega/dev/esp32-1/cmd";
const ACK_TOPIC: &str = "relega/dev/esp32-1/ack";
const SIG_TOPIC: &str = "relega/dev/esp32-1/signal";

fn decode_visit(bytes: &[u8]) -> Result<Visit, &'static str> {
    if bytes.len() != 2 {
        return Err("expected 2-byte big-endian Visit count");
    }
    Ok(Visit(u16::from_be_bytes([bytes[0], bytes[1]])))
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "matches MqttGatewayReceiver::receive_publish callback signature Fn(&A::Event)"
)]
fn encode_visited(event: &Visited) -> Vec<u8> {
    event.total.to_be_bytes().to_vec()
}

fn make_acl() -> TopicAcl {
    let mut allowed = BTreeSet::new();
    allowed.insert(ROOM_ADDR);
    TopicAcl {
        producer_id: String::from(DEVICE_ID),
        allowed_addresses: allowed,
        topic_prefix: String::from("relega/dev/esp32-1/"),
    }
}

struct SqliteGatewaySink {
    durable: SqliteDurableHost<ManualClock>,
}

impl DurableGatewaySink for SqliteGatewaySink {
    fn admission_level(&self) -> AdmissionLevel {
        AdmissionLevel::LocalDisk
    }

    fn admit_durable(
        &mut self,
        address: Address<i64>,
        source: &str,
        message_id: u64,
        payload_type: &str,
        payload: &[u8],
    ) -> Result<u64, Mqtt5Error> {
        let addr_key = format!("room:{}:{}", address.namespace, address.id);
        let receipt_key = format!("{source}:{message_id}");
        match self.durable.admit(&AdmitRequest {
            address: addr_key,
            receipt_key,
            codec: String::from(payload_type),
            payload: payload.to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 16,
        }) {
            Ok(AdmitOutcome::Accepted { seq, .. } | AdmitOutcome::Duplicate { seq, .. }) => Ok(seq),
            Err(err) => Err(Mqtt5Error::Message(err.to_string())),
        }
    }
}

fn make_durable_receiver(limits: MqttLimits) -> MqttGatewayReceiver<Room> {
    let durable = SqliteDurableHost::open_in_memory_with_clock(ManualClock::new(1_000))
        .expect("sqlite durable");
    let host = MessageHost::<i64, Room>::new(AdmissionLevel::LocalDisk, 8, 8);
    MqttGatewayReceiver::with_durable_sink(limits, make_acl(), host, SqliteGatewaySink { durable })
}

fn make_memory_receiver(limits: MqttLimits) -> MqttGatewayReceiver<Room> {
    let host = MessageHost::<i64, Room>::new(AdmissionLevel::Memory, 8, 8);
    MqttGatewayReceiver::new(limits, make_acl(), host)
}

fn room_visitors(host: &MessageHost<i64, Room>) -> u32 {
    host.query(&ROOM_ADDR, None, false)
        .expect("query room")
        .state
        .visitors
}

fn boot_device(flash: MemoryFlash) -> MqttDeviceClient<MemoryFlash> {
    let store = FlashStore::recover(flash, 1, None).expect("recover flash store");
    MqttDeviceClient::new(
        store,
        MqttLimits::default(),
        CMD_TOPIC,
        ACK_TOPIC,
        SIG_TOPIC,
    )
}

fn provisioned_flash() -> MemoryFlash {
    let flash = MemoryFlash::new(512);
    let mut store = FlashStore::recover(flash, 1, None).expect("virgin flash");
    assert!(store.current().is_none());
    provision_device_flash(&mut store, 1, ROOM_ADDR, DEVICE_ID, vec![0, 0, 0, 0])
        .expect("provision");
    store.into_backend()
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end host certification of oversized refusal, PUBACK/app-ack drops, reboot, and retirement cut"
)]
#[test]
fn separate_puback_loss_app_ack_loss_and_power_cycle_single_visit() {
    let mut device = boot_device(provisioned_flash());
    let mut receiver = make_durable_receiver(MqttLimits::default());

    // Verify MQTT 5 CONNECT round-trip.
    let connect_raw = device.build_connect(false, Some(60)).expect("connect");
    let connect_pkt = decode_packet(&connect_raw, &MqttLimits::default()).expect("decode connect");
    assert_eq!(
        connect_pkt,
        MqttPacket::Connect {
            client_id: String::from(DEVICE_ID),
            clean_start: false,
            keep_alive_secs: 30,
            session_expiry_secs: Some(60),
        }
    );

    // Oversized command is rejected BEFORE flash admission; slot and counter stay clean.
    let writes_before = device.store().stats().writes;
    let oversized_err = device
        .queue_reliable_command(
            WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            "room.visit",
            1,
            vec![0xAB; 5_000],
            None,
        )
        .expect_err("oversized command must be rejected before flash admission");
    assert!(matches!(
        oversized_err,
        Mqtt5Error::Cbor(CborWireError::Oversized { .. }) | Mqtt5Error::Oversized { .. }
    ));
    assert_eq!(device.store().stats().writes, writes_before);
    assert_eq!(device.pending_message_id(), None);
    assert_eq!(
        device.store().current().expect("rec").next_message_id,
        Some(1)
    );

    // Queue Visit(3): persisted to flash BEFORE transmit; 2nd reliable command blocked by backpressure.
    let (msg_id, pkt_id_1, publish_1) = device
        .queue_reliable_command(
            WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            "room.visit",
            1,
            3u16.to_be_bytes().to_vec(),
            None,
        )
        .expect("queue command");
    assert_eq!((msg_id, pkt_id_1), (1, 1));
    assert!(matches!(
        device.queue_reliable_command(
            WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            "room.visit",
            1,
            2u16.to_be_bytes().to_vec(),
            None,
        ),
        Err(Mqtt5Error::Flash(FlashError::PendingOutputFull {
            pending_message_id: 1
        }))
    ));

    // A: Receiver commits 1 visit (backed by durable SQLite sink), but BOTH PUBACK and app ack are lost.
    let delivery_1: GatewayDelivery = receiver
        .receive_publish(DEVICE_ID, &publish_1, decode_visit, encode_visited)
        .expect("commit first visit");
    assert!(!delivery_1.duplicate);
    assert_eq!(room_visitors(receiver.host()), 3);
    assert_eq!(receiver.in_flight(), 1);

    // B: Device retries on same session; broker delivers PUBACK only, while app ack is dropped.
    let (retry_msg_id, pkt_id_2, publish_2) = device
        .redeliver_pending(true)
        .expect("redeliver")
        .expect("still pending");
    assert_eq!(retry_msg_id, msg_id);
    assert_ne!(pkt_id_2, pkt_id_1);
    let delivery_2 = receiver
        .receive_publish(DEVICE_ID, &publish_2, decode_visit, encode_visited)
        .expect("deduplicate retry");
    assert!(delivery_2.duplicate);
    assert!(
        device
            .handle_puback(&delivery_2.puback.expect("puback"))
            .expect("handle puback")
    );
    assert!(device.broker_puback_confirmed());
    assert_eq!(device.pending_message_id(), Some(1));

    // C: Broker session expires AND device loses power; reboot recovers saved ID from flash.
    let mut rebooted = boot_device(device.into_backend());
    assert_eq!(rebooted.pending_message_id(), Some(1));
    assert!(!rebooted.broker_puback_confirmed());
    assert_eq!(
        rebooted
            .store()
            .current()
            .expect("recovered record")
            .next_message_id,
        Some(2)
    );
    let (reboot_msg_id, reboot_pkt_id, publish_3) = rebooted
        .redeliver_pending(false)
        .expect("reboot redeliver")
        .expect("pending survived reboot");
    assert_eq!((reboot_msg_id, reboot_pkt_id), (1, 1));
    let delivery_3 = receiver
        .receive_publish(DEVICE_ID, &publish_3, decode_visit, encode_visited)
        .expect("deduplicated post-reboot");
    assert!(delivery_3.duplicate);
    assert_eq!(room_visitors(receiver.host()), 3);

    // D: Power cut (torn write) DURING retirement write leaves pending intact across reboot.
    let app_ack_bytes = delivery_3.app_ack_publish.expect("app ack");
    rebooted
        .store_mut()
        .backend_mut()
        .arm_fault(FlashFault::TornWrite { keep_bytes: 20 });
    assert!(matches!(
        rebooted.handle_incoming_ack(&app_ack_bytes),
        Err(Mqtt5Error::Flash(FlashError::Backend(_)))
    ));
    let mut after_retire_cut = boot_device(rebooted.into_backend());
    assert_eq!(after_retire_cut.pending_message_id(), Some(1));

    // Retry of the genuine app ack cleanly retires the pending slot, and gateway frees in-flight.
    let (retired, ack_puback) = after_retire_cut
        .handle_incoming_ack(&app_ack_bytes)
        .expect("retire pending");
    assert!(retired);
    let ack_puback = ack_puback.expect("ack puback");
    assert!(
        receiver
            .handle_ack_puback(&ack_puback)
            .expect("gateway ack puback")
    );
    assert_eq!(after_retire_cut.pending_message_id(), None);
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end verification of edge-owner persistence, reconciliation, ACLs, and operation semantics"
)]
#[test]
fn edge_role_reconciliation_acl_and_operation_semantics() {
    let mut device = boot_device(provisioned_flash());
    let mut receiver = make_durable_receiver(MqttLimits::default());

    // 1. Edge-owner role: persist incoming remote command + deduplicate across power cut.
    let d1 = device
        .apply_remote_command(10, vec![0, 5], |_state, payload| Ok(payload.to_vec()))
        .expect("exec remote cmd");
    assert_eq!(
        d1,
        DeviceCommandDecision::Executed(LastCommandOutcome::Committed)
    );
    let mut rebooted_edge = boot_device(device.into_backend());
    let d2 = rebooted_edge
        .apply_remote_command(10, vec![0, 5], |_state, _| {
            panic!("duplicate must not re-run")
        })
        .expect("dedup remote cmd");
    assert_eq!(
        d2,
        DeviceCommandDecision::Duplicate(LastCommandOutcome::Committed)
    );
    assert_eq!(
        rebooted_edge.apply_remote_command(10, vec![0, 9], |_s, _| Ok(vec![9])),
        Err(Mqtt5Error::Message(String::from("conflict")))
    );
    device = rebooted_edge;

    // 2. Queue Tell(LocalDisk) and commit at gateway.
    let (_, _, publish_1) = device
        .queue_reliable_command(
            WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            "room.visit",
            1,
            3u16.to_be_bytes().to_vec(),
            None,
        )
        .expect("queue");
    let _ = receiver
        .receive_publish(DEVICE_ID, &publish_1, decode_visit, encode_visited)
        .expect("commit");

    // Foreign producer ack is ignored without retiring pending flash slot.
    let foreign_cbor = encode_frame(
        &WireFrame::Ack(WireAck {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from("other-device"),
            message_id: 1,
            status: AckStatus::Committed { seq: 1 },
            payload: Some(3u32.to_be_bytes().to_vec()),
        }),
        &FrameLimits::default(),
    )
    .expect("foreign cbor");
    let foreign_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            topic: String::from(ACK_TOPIC),
            packet_id: Some(77),
            response_topic: None,
            correlation_data: None,
            payload: foreign_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("foreign pkt");
    let (retired_foreign, _) = device
        .handle_incoming_ack(&foreign_pkt)
        .expect("ignore foreign");
    assert!(!retired_foreign);
    assert_eq!(device.pending_message_id(), Some(1));

    // Retired/expired receipt (AckStatus::Unknown) requires explicit reconciliation before replacement.
    let unknown_ack_cbor = encode_frame(
        &WireFrame::Ack(WireAck {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from(DEVICE_ID),
            message_id: 1,
            status: AckStatus::Unknown,
            payload: None,
        }),
        &FrameLimits::default(),
    )
    .expect("unknown ack cbor");
    let unknown_ack_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            topic: String::from(ACK_TOPIC),
            packet_id: Some(78),
            response_topic: None,
            correlation_data: None,
            payload: unknown_ack_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("unknown ack pkt");
    let (retired_unknown, _) = device
        .handle_incoming_ack(&unknown_ack_pkt)
        .expect("handle unknown");
    assert!(!retired_unknown);
    assert!(device.needs_reconciliation());
    assert_eq!(
        device.queue_reliable_command(
            WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            "room.visit",
            1,
            1u16.to_be_bytes().to_vec(),
            None,
        ),
        Err(Mqtt5Error::ReconciliationRequired {
            pending_message_id: 1,
        })
    );
    device
        .reconcile_pending(1, vec![0, 0, 0, 3])
        .expect("explicit reconciliation retires slot");
    assert!(!device.needs_reconciliation());
    assert_eq!(device.pending_message_id(), None);

    // 3. ACL checks: spoofed response_topic and spoofed Signal.source are rejected before mutation.
    let foreign_reply_cbor = encode_frame(
        &WireFrame::Envelope(WireEnvelope {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from(DEVICE_ID),
            message_id: 2,
            operation: WireOperation::Ask,
            payload_type: String::from("room.visit"),
            schema_version: 1,
            payload: 2u16.to_be_bytes().to_vec(),
            correlation_id: None,
            causation_id: None,
            delivery_policy: None,
        }),
        &FrameLimits::default(),
    )
    .expect("cbor");
    let foreign_reply_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            topic: String::from(CMD_TOPIC),
            packet_id: Some(80),
            response_topic: Some(String::from("relega/dev/victim/ack")),
            correlation_data: None,
            payload: foreign_reply_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("pkt");
    assert_eq!(
        receiver.receive_publish(DEVICE_ID, &foreign_reply_pkt, decode_visit, encode_visited),
        Err(Mqtt5Error::UnauthorizedTopic)
    );
    assert_eq!(room_visitors(receiver.host()), 3);

    let spoofed_sig_cbor = encode_frame(
        &WireFrame::Signal(WireSignal {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from("impersonated-device"),
            kind: String::from("temp"),
            payload: vec![21],
        }),
        &FrameLimits::default(),
    )
    .expect("spoofed sig");
    let spoofed_sig_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtMostOnce,
            topic: String::from(SIG_TOPIC),
            packet_id: None,
            response_topic: None,
            correlation_data: None,
            payload: spoofed_sig_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("spoofed sig pkt");
    assert_eq!(
        receiver.receive_publish(DEVICE_ID, &spoofed_sig_pkt, decode_visit, encode_visited),
        Err(Mqtt5Error::UnauthorizedTopic)
    );

    // 4. Read-only Query and QoS 0 Signal never mutate room state; operation change conflicts.
    let query_cbor = encode_frame(
        &WireFrame::Envelope(WireEnvelope {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from(DEVICE_ID),
            message_id: 99,
            operation: WireOperation::Query {
                min_revision: Some(1),
                allow_stale: false,
            },
            payload_type: String::from("room.query"),
            schema_version: 1,
            payload: vec![],
            correlation_id: None,
            causation_id: None,
            delivery_policy: None,
        }),
        &FrameLimits::default(),
    )
    .expect("query cbor");
    let query_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            topic: String::from(CMD_TOPIC),
            packet_id: Some(81),
            response_topic: Some(String::from(ACK_TOPIC)),
            correlation_data: None,
            payload: query_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("query pkt");
    let query_delivery = receiver
        .receive_publish(DEVICE_ID, &query_pkt, decode_visit, encode_visited)
        .expect("query succeeds without mutating");
    assert!(query_delivery.app_ack_publish.is_some());
    assert_eq!(room_visitors(receiver.host()), 3);

    let writes_before = device.store().stats().writes;
    let sig_pkt = device
        .build_qos0_signal("temperature", vec![23])
        .expect("qos0 signal");
    assert_eq!(device.store().stats().writes, writes_before);
    let sig_delivery = receiver
        .receive_publish(DEVICE_ID, &sig_pkt, decode_visit, encode_visited)
        .expect("receive qos0 signal");
    assert!(sig_delivery.puback.is_none() && sig_delivery.app_ack_publish.is_none());
    assert_eq!(room_visitors(receiver.host()), 3);

    // Reusing message_id=1 (committed as Tell(LocalDisk)) with Operation::Ask fails with Conflict.
    let op_conflict_cbor = encode_frame(
        &WireFrame::Envelope(WireEnvelope {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from(DEVICE_ID),
            message_id: 1,
            operation: WireOperation::Ask,
            payload_type: String::from("room.visit"),
            schema_version: 1,
            payload: 3u16.to_be_bytes().to_vec(),
            correlation_id: None,
            causation_id: None,
            delivery_policy: Some(DeliveryPolicy::EffectivelyOnce),
        }),
        &FrameLimits::default(),
    )
    .expect("conflict cbor");
    let op_conflict_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            topic: String::from(CMD_TOPIC),
            packet_id: Some(99),
            response_topic: None,
            correlation_data: None,
            payload: op_conflict_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("conflict pkt");
    assert_eq!(
        receiver.receive_publish(DEVICE_ID, &op_conflict_pkt, decode_visit, encode_visited),
        Err(Mqtt5Error::Message(String::from("conflict")))
    );
    assert_eq!(room_visitors(receiver.host()), 3);
}

#[test]
fn flash_torn_write_full_partition_and_strict_mqtt5_wire_validation() {
    let mut flash = MemoryFlash::new(512);
    let mut store = FlashStore::recover(flash, 1, Some(10)).expect("virgin");
    provision_device_flash(&mut store, 1, ROOM_ADDR, DEVICE_ID, vec![0, 0, 0, 0])
        .expect("gen 1 in slot A");
    assert_eq!(store.active_slot(), Some(FlashSlot::A));
    assert_eq!(store.generation(), 1);

    // Commit gen 2 cleanly into slot B.
    let mut rec2 = store.current().expect("rec").clone();
    rec2.state_bytes = vec![0, 0, 0, 3];
    store.commit(rec2).expect("gen 2 in slot B");
    assert_eq!(store.active_slot(), Some(FlashSlot::B));
    assert_eq!(store.generation(), 2);

    // Torn write on inactive slot A leaves slot B intact across power-cycle recovery.
    store
        .backend_mut()
        .arm_fault(FlashFault::TornWrite { keep_bytes: 18 });
    let mut rec3 = store.current().expect("rec").clone();
    rec3.state_bytes = vec![0, 0, 0, 9];
    assert!(matches!(
        store.commit(rec3.clone()),
        Err(FlashError::Backend(_))
    ));

    flash = store.into_backend();
    let mut recovered = FlashStore::recover(flash, 1, Some(10)).expect("recover gen 2");
    assert_eq!(recovered.active_slot(), Some(FlashSlot::B));
    assert_eq!(recovered.generation(), 2);
    assert_eq!(
        recovered.current().expect("rec2").state_bytes,
        vec![0, 0, 0, 3]
    );

    // Full partition error leaves intact generation unaffected.
    recovered.backend_mut().arm_fault(FlashFault::PartitionFull);
    assert!(matches!(
        recovered.commit(rec3),
        Err(FlashError::Backend(_))
    ));
    assert_eq!(recovered.generation(), 2);

    // Newer incompatible schema version on disk fails closed.
    let mut newer_store = FlashStore::recover(MemoryFlash::new(512), 2, None).expect("v2 flash");
    provision_device_flash(&mut newer_store, 2, ROOM_ADDR, DEVICE_ID, vec![1]).expect("write v2");
    assert_eq!(
        FlashStore::recover(newer_store.into_backend(), 1, None).expect_err("must reject v2"),
        FlashError::UnsupportedSchema {
            format_version: FLASH_FORMAT_VERSION,
            schema_version: 2,
        }
    );

    // Double corruption refuses silent re-initialization.
    let mut corrupt = MemoryFlash::new(128);
    let mut junk = FLASH_MAGIC.to_vec();
    junk.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    corrupt.write_raw_slot(FlashSlot::A, junk.clone());
    corrupt.write_raw_slot(FlashSlot::B, junk);
    assert_eq!(
        FlashStore::recover(corrupt, 1, None).expect_err("corrupt"),
        FlashError::UnrecoverableCorruption
    );

    // Strict MQTT 5.0 wire validation: overlong varint, QoS 0 + DUP=1, reserved flags, trailing bytes.
    let limits = MqttLimits::default();
    assert_eq!(
        inspect_packet_header(&[0xE0, 0x80, 0x00], &limits),
        Err(Mqtt5Error::MalformedVarInt)
    );
    // QoS 0 PUBLISH with DUP=1 (first byte = 0x38).
    let qos0_dup = [0x38, 0x04, 0x00, 0x01, b'a', 0x00];
    assert!(matches!(
        decode_packet(&qos0_dup, &limits),
        Err(Mqtt5Error::MalformedPacket(_))
    ));
    // CONNECT with reserved bit 0 set in connect_flags.
    let bad_connect_flags = [
        0x10, 0x0f, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, 0x03, 0x00, 0x1e, 0x00, 0x00, 0x02,
        b'd', b'1',
    ];
    assert!(matches!(
        decode_packet(&bad_connect_flags, &limits),
        Err(Mqtt5Error::MalformedPacket(_))
    ));
    // PUBACK with trailing unread byte inside remaining_len.
    let trailing_puback = [0x40, 0x05, 0x00, 0x01, 0x00, 0x00, 0xFF];
    assert_eq!(
        decode_packet(&trailing_puback, &limits),
        Err(Mqtt5Error::TrailingBytes { count: 1 })
    );
}

#[expect(
    clippy::too_many_lines,
    reason = "exercises CBOR, MQTT 5 organic backpressure, and RLNW peer framing vectors in one matrix"
)]
#[tokio::test]
async fn cross_version_compatibility_and_backpressure_matrix() {
    // 1. CBOR RLCB: additive v1 extension compatible; unsupported v2 rejected before mutation.
    let cbor_limits = FrameLimits::with_max_body(256);
    assert_eq!(
        inspect_frame_header(fixtures::UNKNOWN_VERSION_FRAME, &cbor_limits),
        Err(CborWireError::UnsupportedVersion(2))
    );
    assert!(matches!(
        decode_frame(&fixtures::additive_extension_signal_bytes(), &cbor_limits).expect("v1 ext"),
        WireFrame::Signal(_)
    ));

    // 2. MQTT 5: independent raw MQTT 3.1.1 (level 4) rejected before mutation;
    //    oversized remaining-length rejected before body alloc; organic in-flight & ACL enforced.
    let mqtt_limits = MqttLimits {
        max_packet_bytes: 256,
        max_in_flight: 1,
        cbor_limits,
    };
    let mqtt_v4_connect: &[u8] = &[
        0x10, 0x0e, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x02, 0x00, 0x1e, 0x00, 0x02, b'd',
        b'1',
    ];
    assert_eq!(
        decode_packet(mqtt_v4_connect, &mqtt_limits),
        Err(Mqtt5Error::UnsupportedProtocolVersion(4))
    );
    let mqtt_oversized_hdr: &[u8] = &[0x32, 0x80, 0x80, 0x01];
    assert_eq!(
        inspect_packet_header(mqtt_oversized_hdr, &mqtt_limits),
        Err(Mqtt5Error::Oversized {
            declared: 16_384,
            max: 256,
        })
    );

    // Organic backpressure: 1st QoS 1 command fills the 1-slot in-flight window until ack PUBACK arrives.
    let mut receiver = make_durable_receiver(mqtt_limits);
    let mut device = boot_device(provisioned_flash());
    let (_, _, pub1) = device
        .queue_reliable_command(
            WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            "room.visit",
            1,
            2u16.to_be_bytes().to_vec(),
            None,
        )
        .expect("queue 1");
    let del1 = receiver
        .receive_publish(DEVICE_ID, &pub1, decode_visit, encode_visited)
        .expect("admit 1");
    assert_eq!(receiver.in_flight(), 1);

    let dummy_sig = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtMostOnce,
            topic: String::from(SIG_TOPIC),
            packet_id: None,
            response_topic: None,
            correlation_data: None,
            payload: fixtures::additive_extension_signal_bytes(),
        },
        &mqtt_limits,
    )
    .expect("sig");
    assert_eq!(
        receiver.receive_publish(DEVICE_ID, &dummy_sig, decode_visit, encode_visited),
        Err(Mqtt5Error::InFlightLimitReached { max: 1 })
    );

    // Device acknowledges the gateway's QoS 1 app-ack publish -> in-flight slot releases organically!
    let (retired, ack_puback) = device
        .handle_incoming_ack(&del1.app_ack_publish.expect("app ack"))
        .expect("retire");
    assert!(retired);
    assert!(
        receiver
            .handle_ack_puback(&ack_puback.expect("ack puback"))
            .expect("release slot")
    );
    assert_eq!(receiver.in_flight(), 0);

    // Unauthorized topic rejected with zero mutation.
    let bad_topic_pub = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtMostOnce,
            topic: String::from("relega/dev/other/signal"),
            packet_id: None,
            response_topic: None,
            correlation_data: None,
            payload: fixtures::additive_extension_signal_bytes(),
        },
        &mqtt_limits,
    )
    .expect("bad topic pub");
    assert_eq!(
        receiver.receive_publish(DEVICE_ID, &bad_topic_pub, decode_visit, encode_visited),
        Err(Mqtt5Error::UnauthorizedTopic)
    );
    assert_eq!(room_visitors(receiver.host()), 2);

    // 3. Reject peer frames outside the supported RLNW range before allocating a body.
    for bad_ver in [
        1,
        MIN_SUPPORTED_WIRE_VERSION - 1,
        MAX_SUPPORTED_WIRE_VERSION + 1,
    ] {
        let mut rlnw_bad = Vec::new();
        rlnw_bad.extend_from_slice(&RLNW_MAGIC);
        rlnw_bad.extend_from_slice(&bad_ver.to_be_bytes());
        rlnw_bad.push(1);
        rlnw_bad.extend_from_slice(&2u32.to_be_bytes());
        rlnw_bad.extend_from_slice(b"{}");
        let mut cursor_bad = Cursor::new(rlnw_bad);
        assert!(matches!(
            read_frame(&mut cursor_bad, 1024).await,
            Err(WireError::UnsupportedVersion(v)) if v == bad_ver
        ));
    }
    let mut rlnw_oversized = Vec::new();
    rlnw_oversized.extend_from_slice(&RLNW_MAGIC);
    rlnw_oversized.extend_from_slice(&WIRE_VERSION.to_be_bytes());
    rlnw_oversized.push(1);
    rlnw_oversized.extend_from_slice(&(10_000_000u32).to_be_bytes());
    let mut cursor_big = Cursor::new(rlnw_oversized);
    assert!(matches!(
        read_frame(&mut cursor_big, 4096).await,
        Err(WireError::Oversized {
            declared: 10_000_000,
            limit: 4096
        })
    ));
}

#[expect(
    clippy::too_many_lines,
    reason = "verifies durable admission refusal/acceptance and resumable stream capability guards"
)]
#[test]
fn durable_admission_and_resumable_streams_enforce_capability_guards() {
    // 1. RAM-only MqttGatewayReceiver refuses durable Tell(LocalDisk) and Tell(Quorum).
    let mut ram_gateway = make_memory_receiver(MqttLimits::default());
    let mut device = boot_device(provisioned_flash());
    let (_, _, durable_pub) = device
        .queue_reliable_command(
            WireOperation::Tell {
                admission: AdmissionLevel::LocalDisk,
            },
            "room.visit",
            1,
            3u16.to_be_bytes().to_vec(),
            None,
        )
        .expect("queue durable tell");
    assert!(matches!(
        ram_gateway.receive_publish(DEVICE_ID, &durable_pub, decode_visit, encode_visited),
        Err(Mqtt5Error::CapabilityRequired(_))
    ));
    assert_eq!(room_visitors(ram_gateway.host()), 0);

    // LocalDisk-backed gateway accepts Tell(LocalDisk) and still refuses Tell(Quorum).
    let mut disk_gateway = make_durable_receiver(MqttLimits::default());
    let quorum_cbor = encode_frame(
        &WireFrame::Envelope(WireEnvelope {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from(DEVICE_ID),
            message_id: 2,
            operation: WireOperation::Tell {
                admission: AdmissionLevel::Quorum,
            },
            payload_type: String::from("room.visit"),
            schema_version: 1,
            payload: 1u16.to_be_bytes().to_vec(),
            correlation_id: None,
            causation_id: None,
            delivery_policy: Some(DeliveryPolicy::EffectivelyOnce),
        }),
        &FrameLimits::default(),
    )
    .expect("quorum cbor");
    let quorum_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            topic: String::from(CMD_TOPIC),
            packet_id: Some(11),
            response_topic: Some(String::from(ACK_TOPIC)),
            correlation_data: None,
            payload: quorum_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("quorum pkt");
    assert!(matches!(
        disk_gateway.receive_publish(DEVICE_ID, &quorum_pkt, decode_visit, encode_visited),
        Err(Mqtt5Error::CapabilityRequired(_))
    ));
    assert_eq!(room_visitors(disk_gateway.host()), 0);

    // Core MessageHost::tell also refuses LocalDisk on a memory-only host.
    let mut mem_only = MessageHost::<i64, Room>::new(AdmissionLevel::Memory, 4, 4);
    let principal = AuthPrincipal::new(ProducerId::try_new(DEVICE_ID).expect("pid"));
    let durable_env = MessageEnvelope::new(
        ROOM_ADDR,
        ProducerId::try_new(DEVICE_ID).expect("pid"),
        1,
        Operation::Tell {
            admission: AdmissionLevel::LocalDisk,
        },
        "room.visit",
        1,
        Visit(1),
    );
    assert_eq!(
        mem_only.tell(&principal, durable_env),
        Err(MessageError::UnsupportedAdmission(
            AdmissionLevel::LocalDisk
        ))
    );
    assert_eq!(room_visitors(&mem_only), 0);

    // 2. Resumable stream Subscribe refused when stream capability is absent.
    let subscribe_cbor = encode_frame(
        &WireFrame::Envelope(WireEnvelope {
            target_ns: ROOM_ADDR.namespace,
            target_id: ROOM_ADDR.id,
            source: String::from(DEVICE_ID),
            message_id: 3,
            operation: WireOperation::Subscribe,
            payload_type: String::from("room.stream"),
            schema_version: 1,
            payload: vec![],
            correlation_id: None,
            causation_id: None,
            delivery_policy: None,
        }),
        &FrameLimits::default(),
    )
    .expect("sub cbor");
    let subscribe_pkt = encode_packet(
        &MqttPacket::Publish {
            dup: false,
            qos: QoS::AtLeastOnce,
            topic: String::from(CMD_TOPIC),
            packet_id: Some(12),
            response_topic: Some(String::from(ACK_TOPIC)),
            correlation_data: None,
            payload: subscribe_cbor,
        },
        &MqttLimits::default(),
    )
    .expect("sub pkt");
    assert!(matches!(
        disk_gateway.receive_publish(DEVICE_ID, &subscribe_pkt, decode_visit, encode_visited),
        Err(Mqtt5Error::CapabilityRequired(_))
    ));

    // 3. When backed by `SqliteDurableHost`, resumable streams deliver gap + checkpoint.
    let clock = ManualClock::new(1_000);
    let durable = SqliteDurableHost::open_in_memory_with_clock(clock).expect("sqlite durable");
    durable
        .claim_owner("room:7:-42", "node-a", 1)
        .expect("claim");
    let admitted = durable
        .admit(&AdmitRequest {
            address: String::from("room:7:-42"),
            receipt_key: String::from("dev:esp32-1:1"),
            codec: String::from("rlcb-v1"),
            payload: vec![0, 3],
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 4,
        })
        .expect("durable admit");
    let AdmitOutcome::Accepted { seq, .. } = admitted else {
        panic!("expected fresh admit");
    };
    durable
        .complete_turn(TurnCommit {
            address: String::from("room:7:-42"),
            expected_seq: seq,
            expected_revision: 0,
            owner_id: String::from("node-a"),
            owner_epoch: 1,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: 3u32.to_be_bytes().to_vec(),
                cached_reply: None,
                operation_key: None,
                facts: vec![FactSpec {
                    stream_id: String::from("room:7:-42"),
                    schema_version: 1,
                    payload: 3u32.to_be_bytes().to_vec(),
                }],
                effects: vec![],
            },
            receipt_ttl: None,
        })
        .expect("commit fact");
    durable
        .register_subscription("sub-a", "room:7:-42", 4)
        .expect("register sub");
    durable
        .compact_stream(
            "room:7:-42",
            2,
            &StreamCheckpoint {
                position: 1,
                schema_version: 1,
                snapshot: 3u32.to_be_bytes().to_vec(),
            },
        )
        .expect("compact");
    let poll = durable
        .poll_subscription("sub-a", "room:7:-42", 4)
        .expect("poll lagging sub");
    assert!(matches!(
        poll,
        SubscriptionPoll::Gap {
            checkpoint: Some(_),
            ..
        }
    ));
}
