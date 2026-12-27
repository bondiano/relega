//! Acceptance tests for E4 (`AC-E4.1`, `AC-E4.2`, `AC-E4.3`):
//! Mini Apps `InitData` parsing, bot-secret HMAC-SHA256 & third-party Ed25519 verification,
//! frozen-clock boundaries, zero secret/raw-input leakage in errors & traces,
//! `answerWebAppQuery`, and `web_app_data` message matching.

use std::fmt::{self, Write as _};
use std::sync::{Arc, Mutex};

use ed25519_dalek::{Signer as _, SigningKey};
use hmac::{Hmac, KeyInit as _, Mac as _};
use pretty_assertions::assert_eq;
use relega_client::model::{
    InlineQueryResult, InlineQueryResultArticle, InputMessageContent, InputTextMessageContent,
    Message, Update, WebAppData,
};
use relega_testing::mock::{ok_response, stateful_client};
use relega_webapp::{
    BotSecretVerifier, InitData, InitDataError, ThirdPartyVerifier, VerificationMode,
    VerifiedInitData, VerifyError, VerifyPolicy, WebAppEnvironment, WebAppQueryError,
    answer_web_app_query,
};
use serde_json::json;
use sha2::Sha256;
use tracing::field::{Field, Visit};
use tracing::subscriber::with_default;
use tracing::{Event, Id, Metadata, Subscriber, span};

type HmacSha256 = Hmac<Sha256>;

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, remainder) = input.as_chunks::<3>();
    for &[first, second, third] in chunks {
        let word = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        out.push(char::from(TABLE[((word >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((word >> 12) & 0x3F) as usize]));
        out.push(char::from(TABLE[((word >> 6) & 0x3F) as usize]));
        out.push(char::from(TABLE[(word & 0x3F) as usize]));
    }
    if let [first] = remainder {
        let word = u32::from(*first) << 16;
        out.push(char::from(TABLE[((word >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((word >> 12) & 0x3F) as usize]));
    } else if let [first, second] = remainder {
        let word = (u32::from(*first) << 16) | (u32::from(*second) << 8);
        out.push(char::from(TABLE[((word >> 18) & 0x3F) as usize]));
        out.push(char::from(TABLE[((word >> 12) & 0x3F) as usize]));
        out.push(char::from(TABLE[((word >> 6) & 0x3F) as usize]));
    }
    out
}

fn build_signed_bot_secret(bot_token: &str, pairs: &[(&str, &str)]) -> String {
    let mut sorted: Vec<(&str, &str)> = pairs.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let check_string = sorted
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut secret_mac = HmacSha256::new_from_slice(b"WebAppData").expect("hmac");
    secret_mac.update(bot_token.as_bytes());
    let secret = secret_mac.finalize().into_bytes();

    let mut data_mac = HmacSha256::new_from_slice(&secret).expect("hmac");
    data_mac.update(check_string.as_bytes());
    let hash = hex_encode(&data_mac.finalize().into_bytes());

    let mut encoded: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect();
    encoded.push(format!("hash={hash}"));
    encoded.join("&")
}

fn build_signed_third_party(
    signing_key: &SigningKey,
    bot_id: i64,
    pairs: &[(&str, &str)],
) -> String {
    let mut sorted: Vec<(&str, &str)> = pairs.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut check = format!("{bot_id}:WebAppData");
    for (k, v) in &sorted {
        check.push('\n');
        check.push_str(k);
        check.push('=');
        check.push_str(v);
    }
    let sig = signing_key.sign(check.as_bytes());
    let sig_b64 = base64url_encode(&sig.to_bytes());

    let mut encoded: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect();
    encoded.push(format!("signature={sig_b64}"));
    encoded.join("&")
}

fn sample_pairs(auth_date: &str) -> Vec<(&'static str, &str)> {
    vec![
        ("query_id", "AAHdF6IQAAAAAN0XohDhrOrc"),
        (
            "user",
            r#"{"id":279058397,"first_name":"Vladislav","last_name":"Kibenko","username":"vdkfrost","language_code":"ru","is_premium":true,"allows_write_to_pm":true}"#,
        ),
        (
            "chat",
            r#"{"id":-100123456,"type":"supergroup","title":"MiniApp Builders","username":"miniapp_builders"}"#,
        ),
        ("chat_type", "supergroup"),
        ("chat_instance", "8428209589180549439"),
        ("start_param", "ref_promo42"),
        ("can_send_after", "30"),
        ("auth_date", auth_date),
    ]
}

fn protected_user_id(verified: &VerifiedInitData) -> i64 {
    verified.user().expect("verified user").id
}

#[test]
fn ac_e4_1_decodes_typed_fields_and_separates_verified_trust_boundary() {
    let token = "5768337691:AAH5YkoiEuPk8-FZa32hStHTqXiLPtAEhx8";
    let raw = build_signed_bot_secret(token, &sample_pairs("1700000000"));

    let unverified = InitData::parse(&raw).expect("parse initData");
    assert!(unverified.has_hash());
    assert!(!unverified.has_signature());
    assert_eq!(unverified.fields().auth_date, 1_700_000_000);
    assert_eq!(
        unverified.fields().query_id.as_deref(),
        Some("AAHdF6IQAAAAAN0XohDhrOrc")
    );
    let user = unverified.fields().user.as_ref().expect("user");
    assert_eq!(user.id, 279_058_397);
    assert_eq!(user.first_name, "Vladislav");
    assert_eq!(user.last_name.as_deref(), Some("Kibenko"));
    assert_eq!(user.username.as_deref(), Some("vdkfrost"));
    assert_eq!(user.language_code.as_deref(), Some("ru"));
    assert_eq!(user.is_premium, Some(true));
    assert_eq!(user.allows_write_to_pm, Some(true));
    let chat = unverified.fields().chat.as_ref().expect("chat");
    assert_eq!(chat.id, -100_123_456);
    assert_eq!(chat.chat_type, "supergroup");
    assert_eq!(chat.title, "MiniApp Builders");
    assert_eq!(
        unverified.fields().start_param.as_deref(),
        Some("ref_promo42")
    );
    assert_eq!(unverified.fields().can_send_after, Some(30));

    let checker = BotSecretVerifier::new(token);
    let verified = checker
        .verify_at(&unverified, 1_700_000_050, VerifyPolicy::new(300))
        .expect("verified");
    assert_eq!(verified.mode(), VerificationMode::BotSecret);
    assert_eq!(protected_user_id(&verified), 279_058_397);

    // Malformed payloads fail cleanly.
    assert_eq!(
        InitData::parse("   ").expect_err("empty must fail"),
        InitDataError::Empty
    );
    assert_eq!(
        InitData::parse("auth_date=10&auth_date=20").expect_err("duplicate must fail"),
        InitDataError::DuplicateField {
            field: "auth_date".to_owned()
        }
    );
    assert_eq!(
        InitData::parse("user=%7B%7D").expect_err("missing auth_date must fail"),
        InitDataError::MissingAuthDate
    );
    assert_eq!(
        InitData::parse("auth_date=abc").expect_err("invalid auth_date must fail"),
        InitDataError::InvalidField { field: "auth_date" }
    );
    assert_eq!(
        InitData::parse("auth_date=10&user=not-json").expect_err("invalid user must fail"),
        InitDataError::InvalidField { field: "user" }
    );
}

#[test]
fn ac_e4_2_bot_secret_and_third_party_positive_and_negative_vectors() {
    let token = "123456789:SECRET_BOT_TOKEN_VALUE_XYZ";
    let policy = VerifyPolicy::new(300);
    let now = 1_700_000_100;

    // 1. Official bot-secret mode (including signature field inside data_check_string!).
    let mut pairs = sample_pairs("1700000000");
    pairs.push(("signature", "fake_sig_still_signed_by_hmac"));
    let raw_hmac = build_signed_bot_secret(token, &pairs);
    let verifier = BotSecretVerifier::new(token);
    let checked = verifier
        .parse_and_verify_at(&raw_hmac, now, policy)
        .expect("valid bot-secret vector");
    assert_eq!(checked.mode(), VerificationMode::BotSecret);

    // Wrong secret fails.
    let wrong_verifier = BotSecretVerifier::new("123456789:WRONG_SECRET");
    assert_eq!(
        wrong_verifier.parse_and_verify_at(&raw_hmac, now, policy),
        Err(VerifyError::InvalidSignature)
    );

    // Tampered field fails.
    let tampered = raw_hmac.replace("ref_promo42", "ref_admin99");
    assert_eq!(
        verifier.parse_and_verify_at(&tampered, now, policy),
        Err(VerifyError::InvalidSignature)
    );

    // Missing hash fails.
    let no_hash = "auth_date=1700000000&query_id=Q1";
    assert_eq!(
        verifier.parse_and_verify_at(no_hash, now, policy),
        Err(VerifyError::MissingHash)
    );

    // 2. Third-party Ed25519 mode for bot_id + prod/test environments.
    let prod_sk = SigningKey::from_bytes(&[0x11; 32]);
    let test_sk = SigningKey::from_bytes(&[0x22; 32]);
    let bot_id = 777_001;

    let prod_verifier = ThirdPartyVerifier::with_public_key_bytes(
        bot_id,
        WebAppEnvironment::Production,
        prod_sk.verifying_key().to_bytes(),
    )
    .expect("prod verifier");
    let test_verifier = ThirdPartyVerifier::with_public_key_bytes(
        bot_id,
        WebAppEnvironment::Test,
        test_sk.verifying_key().to_bytes(),
    )
    .expect("test verifier");
    let other_bot_verifier = ThirdPartyVerifier::with_public_key_bytes(
        999_999,
        WebAppEnvironment::Production,
        prod_sk.verifying_key().to_bytes(),
    )
    .expect("other bot verifier");

    // Also verify official Telegram prod & test keys instantiate cleanly.
    let _official_prod = ThirdPartyVerifier::new(bot_id, WebAppEnvironment::Production);
    let _official_test = ThirdPartyVerifier::new(bot_id, WebAppEnvironment::Test);

    let tp_pairs = sample_pairs("1700000000");
    let raw_prod = build_signed_third_party(&prod_sk, bot_id, &tp_pairs);
    let raw_test = build_signed_third_party(&test_sk, bot_id, &tp_pairs);

    // Positive vectors (prod + test).
    let ok_prod = prod_verifier
        .parse_and_verify_at(&raw_prod, now, policy)
        .expect("prod valid");
    assert_eq!(
        ok_prod.mode(),
        VerificationMode::ThirdParty {
            bot_id,
            environment: WebAppEnvironment::Production
        }
    );
    let ok_test = test_verifier
        .parse_and_verify_at(&raw_test, now, policy)
        .expect("test valid");
    assert_eq!(
        ok_test.mode(),
        VerificationMode::ThirdParty {
            bot_id,
            environment: WebAppEnvironment::Test
        }
    );

    // Mixing prod/test environments fails in both directions.
    assert_eq!(
        prod_verifier.parse_and_verify_at(&raw_test, now, policy),
        Err(VerifyError::InvalidSignature)
    );
    assert_eq!(
        test_verifier.parse_and_verify_at(&raw_prod, now, policy),
        Err(VerifyError::InvalidSignature)
    );

    // Foreign bot_id fails.
    assert_eq!(
        other_bot_verifier.parse_and_verify_at(&raw_prod, now, policy),
        Err(VerifyError::InvalidSignature)
    );

    // Tampered payload fails.
    let tampered_tp = raw_prod.replace("ref_promo42", "ref_tampered");
    assert_eq!(
        prod_verifier.parse_and_verify_at(&tampered_tp, now, policy),
        Err(VerifyError::InvalidSignature)
    );

    // Missing signature fails.
    assert_eq!(
        prod_verifier.parse_and_verify_at(no_hash, now, policy),
        Err(VerifyError::MissingSignature)
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "AC-E4.3 frozen clock, redaction tracing subscriber, answerWebAppQuery, and web_app_data"
)]
async fn ac_e4_3_frozen_clock_redaction_answer_web_app_query_and_web_app_data() {
    #[derive(Clone, Default)]
    struct TraceSink(Arc<Mutex<String>>);
    struct FieldCollector(String);
    impl Visit for FieldCollector {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            let _ = write!(self.0, "{}={value:?};", field.name());
        }
    }
    impl Subscriber for TraceSink {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _span: &span::Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _span: &Id, _values: &span::Record<'_>) {}
        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut collector = FieldCollector(String::new());
            event.record(&mut collector);
            let mut sink = self.0.lock().expect("trace sink");
            sink.push_str(&collector.0);
            sink.push('\n');
        }
        fn enter(&self, _span: &Id) {}
        fn exit(&self, _span: &Id) {}
    }

    let secret_token = "999888777:SUPER_SECRET_TOKEN_NEVER_LEAK";
    let raw = build_signed_bot_secret(secret_token, &sample_pairs("1700000000"));
    let parsed = InitData::parse(&raw).expect("parse");
    let checker = BotSecretVerifier::new(secret_token);
    let policy = VerifyPolicy::new(60).max_future_skew_secs(5);

    // Exact age boundary (age == 60) succeeds; age == 61 fails with Expired.
    assert!(checker.verify_at(&parsed, 1_700_000_060, policy).is_ok());
    assert_eq!(
        checker.verify_at(&parsed, 1_700_000_061, policy),
        Err(VerifyError::Expired {
            auth_date: 1_700_000_000,
            now: 1_700_000_061,
            max_age_secs: 60,
        })
    );

    // Future skew boundary: auth_date == now + 5 succeeds; now + 6 fails with AuthDateInFuture.
    assert!(checker.verify_at(&parsed, 1_699_999_995, policy).is_ok());
    assert_eq!(
        checker.verify_at(&parsed, 1_699_999_994, policy),
        Err(VerifyError::AuthDateInFuture {
            auth_date: 1_700_000_000,
            now: 1_699_999_994,
        })
    );

    // Redaction check: neither Debug/Display on checker, parsed, verified, nor errors
    // may contain the bot token, raw initData, hash, or signature!
    let hash_part = raw.split("hash=").nth(1).expect("hash part");
    let err_bad = BotSecretVerifier::new("wrong:token")
        .parse_and_verify_at(&raw, 1_700_000_010, policy)
        .expect_err("wrong token must fail");
    let parse_err =
        InitData::parse(&format!("auth_date=bad&secret_blob={raw}")).expect_err("bad auth_date");
    let verified = checker
        .verify_at(&parsed, 1_700_000_010, policy)
        .expect("verified");

    let rendered = [
        format!("{checker:?}"),
        format!("{parsed:?}"),
        format!("{verified:?}"),
        format!("{err_bad}"),
        format!("{err_bad:?}"),
        format!("{parse_err}"),
        format!("{parse_err:?}"),
    ];
    for text in &rendered {
        assert!(!text.contains(secret_token), "bot token leaked in: {text}");
        assert!(!text.contains(hash_part), "hash leaked in: {text}");
        assert!(!text.contains(&raw), "raw initData leaked in: {text}");
    }

    // Tracing capture check: verify emitted tracing fields contain zero secrets or raw initData.
    let trace_sink = TraceSink::default();
    with_default(trace_sink.clone(), || {
        let _ = BotSecretVerifier::new(secret_token).verify_at(&parsed, 1_700_000_010, policy);
        let _ = BotSecretVerifier::new("wrong:token").verify_at(&parsed, 1_700_000_010, policy);
    });
    let traces = trace_sink.0.lock().expect("trace sink").clone();
    assert!(
        traces.contains("bot_secret"),
        "expected trace event: {traces}"
    );
    assert!(
        !traces.contains(secret_token),
        "bot token leaked in traces: {traces}"
    );
    assert!(
        !traces.contains("wrong:token"),
        "wrong token leaked in traces: {traces}"
    );
    assert!(
        !traces.contains(hash_part),
        "hash leaked in traces: {traces}"
    );
    assert!(
        !traces.contains(&raw),
        "raw initData leaked in traces: {traces}"
    );

    // answerWebAppQuery returns typed SentWebAppMessage.
    let (api, calls) = stateful_client(|call, _| {
        assert_eq!(call.method, "answerWebAppQuery");
        assert_eq!(call.body["web_app_query_id"], "AAHdF6IQAAAAAN0XohDhrOrc");
        ok_response(json!({ "inline_message_id": "inline-msg-42" }))
    });
    let article = InlineQueryResult::Article(Box::new(InlineQueryResultArticle::new(
        "res-1",
        "Order Confirmed",
        InputMessageContent::Text(Box::new(InputTextMessageContent::new(
            "Order #42 confirmed",
        ))),
    )));
    let sent = answer_web_app_query(&api, &verified, article)
        .await
        .expect("answerWebAppQuery");
    assert_eq!(sent.inline_message_id.as_deref(), Some("inline-msg-42"));
    assert_eq!(calls.len(), 1);

    // Verified payload without query_id fails with MissingQueryId before hitting Telegram.
    let raw_no_qid = build_signed_bot_secret(secret_token, &[("auth_date", "1700000000")]);
    let verified_no_qid = checker
        .parse_and_verify_at(&raw_no_qid, 1_700_000_010, policy)
        .expect("ok");
    let err = answer_web_app_query(
        &api,
        &verified_no_qid,
        InlineQueryResult::Article(Box::new(InlineQueryResultArticle::new(
            "res-2",
            "Title",
            InputMessageContent::Text(Box::new(InputTextMessageContent::new("Body"))),
        ))),
    )
    .await
    .expect_err("missing query_id must fail");
    assert!(matches!(err, WebAppQueryError::MissingQueryId));
    assert_eq!(calls.len(), 1);

    // web_app_data in normal messages parses cleanly into typed WebAppData.
    let upd: Update = serde_json::from_value(json!({
        "update_id": 500,
        "message": {
            "message_id": 10,
            "date": 1_700_000_010,
            "chat": { "id": 42, "type": "private" },
            "from": { "id": 42, "is_bot": false, "first_name": "Alice" },
            "web_app_data": {
                "data": "{\"item\":\"pro-plan\",\"qty\":2}",
                "button_text": "Checkout"
            }
        }
    }))
    .expect("update with web_app_data");
    let msg: &Message = upd.message.as_deref().expect("message");
    let wad: &WebAppData = msg.web_app_data.as_ref().expect("web_app_data");
    assert_eq!(wad.button_text, "Checkout");
    assert_eq!(wad.data, r#"{"item":"pro-plan","qty":2}"#);
}

#[test]
fn third_party_signature_rejects_oversized_and_non_canonical_padding() {
    let signing = SigningKey::from_bytes(&[0x33; 32]);
    let verifier = ThirdPartyVerifier::with_public_key_bytes(
        42,
        WebAppEnvironment::Production,
        signing.verifying_key().to_bytes(),
    )
    .expect("verifier");
    let policy = VerifyPolicy::new(300);

    // Oversized base64url signature must be rejected immediately without allocating megabytes.
    let huge_sig = "A".repeat(4_096);
    let raw_huge = format!("auth_date=1700000000&signature={huge_sig}");
    let err = verifier
        .parse_and_verify_at(&raw_huge, 1_700_000_010, policy)
        .expect_err("oversized signature must fail");
    assert_eq!(err, VerifyError::InvalidSignatureEncoding);

    // Non-canonical trailing padding (1 '=' or 3 '===') must be rejected.
    let base86 = "A".repeat(86);
    for bad_pad in [format!("{base86}="), format!("{base86}===")] {
        let raw = format!("auth_date=1700000000&signature={bad_pad}");
        let err = verifier
            .parse_and_verify_at(&raw, 1_700_000_010, policy)
            .expect_err("non-canonical padding must fail");
        assert_eq!(err, VerifyError::InvalidSignatureEncoding);
    }
}
