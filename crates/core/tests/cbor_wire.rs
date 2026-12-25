//! Host verification tests for bounded binary frames / CBOR (`AC-MSG4.2`, `AC-MSG4.5`).

use pretty_assertions::assert_eq;
use relega_core::cbor::{
    CborValue, CborWireError, FRAME_MAGIC, FrameLimits, HEADER_LEN, WireAck, WireEnvelope,
    WireFrame, WireOperation, WireSignal, WireStreamFact, decode_canonical_value, decode_frame,
    encode_canonical_value, encode_frame, fixtures, inspect_frame_header, try_decode_stream_frame,
};
use relega_core::domain::Address;
use relega_core::messaging::{
    AckStatus, AdmissionLevel, DeliveryPolicy, MessageEnvelope, Operation, ProducerId,
};

#[test]
fn ac_msg4_2_shared_golden_fixtures_round_trip_deterministically() {
    fixtures::verify_shared_cbor_suite().expect("shared host/device CBOR suite must pass");

    let limits = FrameLimits::default();
    let encoded_a = encode_frame(&fixtures::room_visit_envelope(), &limits).expect("encode a");
    let encoded_b = encode_frame(&fixtures::room_visit_envelope(), &limits).expect("encode b");
    assert_eq!(encoded_a, encoded_b);
    assert_eq!(encoded_a.as_slice(), fixtures::ROOM_VISIT_ENVELOPE_BYTES);

    let decoded = decode_frame(&encoded_a, &limits).expect("decode envelope");
    let WireFrame::Envelope(env) = decoded else {
        panic!("expected envelope frame");
    };
    let msg: MessageEnvelope<i64, Vec<u8>> = env.try_into_envelope().expect("convert to MSG1");
    assert_eq!(
        msg.target,
        Address {
            namespace: 7,
            id: -42
        }
    );
    assert_eq!(
        msg.source,
        ProducerId::try_new("esp32-1").expect("valid producer")
    );
    assert_eq!(msg.message_id, 42);
    assert_eq!(
        msg.operation,
        Operation::Tell {
            admission: AdmissionLevel::LocalDisk
        }
    );
    assert_eq!(msg.payload, vec![0x00, 0x03]);
}

#[test]
fn ac_msg4_2_integer_ranges_nesting_limits_truncation_and_pre_alloc_oversize() {
    let limits = FrameLimits {
        max_body_bytes: 512,
        max_depth: 4,
        max_items: 64,
        allow_unknown_extensions: true,
    };

    // 1. Pre-allocation oversize check: 100 MiB header with only 10 bytes present.
    assert_eq!(
        inspect_frame_header(fixtures::OVERSIZED_HEADER_ONLY, &limits),
        Err(CborWireError::Oversized {
            declared: 104_857_600,
            max: 512,
        })
    );
    assert_eq!(
        try_decode_stream_frame(fixtures::OVERSIZED_HEADER_ONLY, &limits),
        Err(CborWireError::Oversized {
            declared: 104_857_600,
            max: 512,
        })
    );
    assert_eq!(
        decode_frame(fixtures::OVERSIZED_HEADER_ONLY, &limits),
        Err(CborWireError::Oversized {
            declared: 104_857_600,
            max: 512,
        })
    );

    // 2. Integer range boundaries: u64::MAX and i64::MIN round-trip; < i64::MIN & bignums fail.
    let boundary_values = [
        CborValue::Unsigned(0),
        CborValue::Unsigned(23),
        CborValue::Unsigned(24),
        CborValue::Unsigned(u64::from(u16::MAX)),
        CborValue::Unsigned(u64::from(u32::MAX)),
        CborValue::Unsigned(u64::MAX),
        CborValue::Negative(-1),
        CborValue::Negative(-24),
        CborValue::Negative(-25),
        CborValue::Negative(i64::MIN),
    ];
    for val in boundary_values {
        let raw = encode_canonical_value(&val).expect("encode boundary integer");
        let back = decode_canonical_value(&raw, &limits).expect("decode boundary integer");
        assert_eq!(back, val);
    }

    // Negative integer `-1 - (i64::MAX as u64 + 1) = -9223372036854775809 < i64::MIN`:
    let too_negative = [0x3b, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    assert_eq!(
        decode_canonical_value(&too_negative, &limits),
        Err(CborWireError::IntegerOutOfRange)
    );

    // Positive bignum tag(2) and negative bignum tag(3) rejected as IntegerOutOfRange:
    let bignum_pos = [0xc2, 0x49, 0x01, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        decode_canonical_value(&bignum_pos, &limits),
        Err(CborWireError::IntegerOutOfRange)
    );
    let bignum_neg = [0xc3, 0x49, 0x01, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        decode_canonical_value(&bignum_neg, &limits),
        Err(CborWireError::IntegerOutOfRange)
    );

    // Non-canonical integer encodings rejected:
    for non_canon in [
        &[0x18, 0x05][..],                   // 5 encoded as 1-byte u8
        &[0x19, 0x00, 0x20][..],             // 32 encoded as u16
        &[0x1a, 0x00, 0x00, 0x01, 0x00][..], // 256 encoded as u32
        &[0x38, 0x00][..],                   // -1 encoded with ai=24
    ] {
        assert_eq!(
            decode_canonical_value(non_canon, &limits),
            Err(CborWireError::NonCanonicalInteger),
            "expected NonCanonicalInteger for {non_canon:02x?}"
        );
    }

    // Indefinite-length array / map / bytes and floats rejected:
    assert_eq!(
        decode_canonical_value(&[0x9f, 0xff], &limits),
        Err(CborWireError::IndefiniteLengthDisallowed)
    );
    assert_eq!(
        decode_canonical_value(&[0xbf, 0xff], &limits),
        Err(CborWireError::IndefiniteLengthDisallowed)
    );
    assert_eq!(
        decode_canonical_value(&[0xf9, 0x3c, 0x00], &limits),
        Err(CborWireError::FloatDisallowed)
    );

    // 3. Nesting limit: depth 4 passes, depth 5 fails.
    let ok_nested = fixtures::nested_array_frame(4);
    assert!(decode_canonical_value(&ok_nested[HEADER_LEN..], &limits).is_ok());
    let deep_nested = fixtures::nested_array_frame(5);
    assert_eq!(
        decode_canonical_value(&deep_nested[HEADER_LEN..], &limits),
        Err(CborWireError::NestingLimitExceeded { max: 4 })
    );
}

#[test]
fn ac_msg4_2_stream_split_coalesced_and_trailing_bytes() {
    let limits = FrameLimits::with_max_body(512);
    let f1 = encode_frame(&fixtures::room_visit_envelope(), &limits).expect("f1");
    let f2 = encode_frame(&fixtures::room_committed_ack(), &limits).expect("f2");
    let mut coalesced = Vec::new();
    coalesced.extend_from_slice(&f1);
    coalesced.extend_from_slice(&f2);

    assert_eq!(
        try_decode_stream_frame(&coalesced[..4], &limits).expect("split header"),
        None
    );
    assert_eq!(
        try_decode_stream_frame(&coalesced[..HEADER_LEN + 5], &limits).expect("split body"),
        None
    );
    let (dec1, n1) = try_decode_stream_frame(&coalesced, &limits)
        .expect("stream 1")
        .expect("frame 1");
    assert_eq!(dec1, fixtures::room_visit_envelope());
    let (dec2, n2) = try_decode_stream_frame(&coalesced[n1..], &limits)
        .expect("stream 2")
        .expect("frame 2");
    assert_eq!(dec2, fixtures::room_committed_ack());
    assert_eq!(n1 + n2, coalesced.len());

    assert_eq!(
        decode_frame(&coalesced, &limits),
        Err(CborWireError::TrailingBytes { count: f2.len() })
    );
}

#[test]
fn ac_msg4_2_all_wire_frame_variants_and_unknown_mandatory_field_rejection() {
    let limits = FrameLimits::default();
    let frames = [
        WireFrame::Envelope(WireEnvelope {
            target_ns: 1,
            target_id: 99,
            source: String::from("host-a"),
            message_id: 7,
            operation: WireOperation::Query {
                min_revision: Some(12),
                allow_stale: true,
            },
            payload_type: String::from("room.query"),
            schema_version: 2,
            payload: vec![1, 2, 3],
            correlation_id: Some(String::from("corr-9")),
            causation_id: Some(String::from("cause-8")),
            delivery_policy: Some(DeliveryPolicy::AtLeastOnce),
        }),
        WireFrame::Ack(WireAck {
            target_ns: 1,
            target_id: 99,
            source: String::from("host-a"),
            message_id: 7,
            status: AckStatus::Accepted {
                level: AdmissionLevel::Quorum,
                seq: 5,
            },
            payload: None,
        }),
        WireFrame::Signal(WireSignal {
            target_ns: 2,
            target_id: 5,
            source: String::from("esp32-c3"),
            kind: String::from("temperature"),
            payload: vec![0x17, 0x05],
        }),
        WireFrame::StreamFact(WireStreamFact {
            stream_id: String::from("room:7:-42"),
            position: 100,
            schema_version: 1,
            payload: vec![9, 8, 7],
        }),
    ];

    for frame in frames {
        let encoded = encode_frame(&frame, &limits).expect("encode");
        assert_eq!(&encoded[..4], &FRAME_MAGIC);
        let decoded = decode_frame(&encoded, &limits).expect("decode");
        assert_eq!(decoded, frame);
    }

    // Unknown mandatory key `42` (< EXTENSION_KEY_START=100) rejected even with allow_unknown_extensions=true:
    let bad_map = CborValue::Map(vec![
        (0, CborValue::Unsigned(3)),
        (1, CborValue::Unsigned(1)),
        (2, CborValue::Unsigned(2)),
        (3, CborValue::Text(String::from("src"))),
        (4, CborValue::Text(String::from("sig"))),
        (5, CborValue::Bytes(vec![])),
        (42, CborValue::Unsigned(1)),
    ]);
    let body = encode_canonical_value(&bad_map).expect("encode map");
    let mut raw_wire = Vec::with_capacity(HEADER_LEN + body.len());
    raw_wire.extend_from_slice(&FRAME_MAGIC);
    raw_wire.push(1);
    raw_wire.push(1);
    raw_wire.extend_from_slice(&(u32::try_from(body.len()).expect("len")).to_be_bytes());
    raw_wire.extend_from_slice(&body);
    assert_eq!(
        decode_frame(&raw_wire, &limits),
        Err(CborWireError::UnknownMandatoryField(42))
    );
}
