//! Deterministic tests for `relega-discord-ratelimit`.

use std::borrow::Cow;

use pretty_assertions::assert_eq;
use relega_discord_client::MajorParam;
use relega_discord_ratelimit::{
    DelayReason, PermitDecision, RateLimitHeaders, RateLimitScope, RateLimiter, RateLimiterConfig,
    RouteKey, parse_seconds_to_ms,
};
use relega_discord_types::{HttpMethod, Snowflake};

fn msg_route(channel_id: u64) -> RouteKey {
    RouteKey {
        method: HttpMethod::Post,
        route_template: Cow::Borrowed("/channels/{channel_id}/messages"),
        major: MajorParam::Channel(Snowflake::new(channel_id)),
    }
}

#[test]
fn parses_fractional_seconds_and_headers_accurately() {
    assert_eq!(parse_seconds_to_ms("0.005"), Some(5));
    assert_eq!(parse_seconds_to_ms("1.25"), Some(1_250));
    assert_eq!(parse_seconds_to_ms("1.0001"), Some(1_001));
    assert_eq!(parse_seconds_to_ms("5"), Some(5_000));
    assert_eq!(parse_seconds_to_ms("-1"), None);

    let headers = RateLimitHeaders::from_pairs([
        ("X-RateLimit-Limit", "5"),
        ("X-RateLimit-Remaining", "0"),
        ("X-RateLimit-Reset-After", "2.5"),
        ("X-RateLimit-Bucket", "abc123"),
        ("X-RateLimit-Scope", "user"),
    ]);
    assert_eq!(headers.limit, Some(5));
    assert_eq!(headers.remaining, Some(0));
    assert_eq!(headers.reset_after_ms, Some(2_500));
    assert_eq!(headers.bucket.as_deref(), Some("abc123"));
    assert_eq!(headers.scope, Some(RateLimitScope::User));
}

#[test]
fn isolates_per_channel_major_params_and_enforces_bucket_reset() {
    let mut rl = RateLimiter::new(RateLimiterConfig {
        safety_margin_ms: 0,
        ..RateLimiterConfig::default()
    });
    let ch1 = msg_route(100);
    let ch2 = msg_route(200);

    let PermitDecision::Proceed(t1) = rl.acquire(&ch1, 1_000) else {
        panic!("first ch1 acquire must proceed");
    };
    rl.record_response(
        &ch1,
        t1,
        200,
        &RateLimitHeaders {
            limit: Some(5),
            remaining: Some(0),
            reset_after_ms: Some(2_000),
            bucket: Some(String::from("msg_bucket")),
            ..RateLimitHeaders::default()
        },
        1_000,
    );

    // ch1 is blocked until 3_000ms
    assert_eq!(
        rl.acquire(&ch1, 1_500),
        PermitDecision::Delay {
            wait_ms: 1_500,
            reason: DelayReason::RouteBucket,
        }
    );
    // ch2 has a different major param, so it proceeds immediately
    assert!(matches!(
        rl.acquire(&ch2, 1_500),
        PermitDecision::Proceed(_)
    ));
    // ch1 becomes available again at 3_000ms
    assert!(matches!(
        rl.acquire(&ch1, 3_000),
        PermitDecision::Proceed(_)
    ));
}

#[test]
fn global_window_caps_50_per_sec_but_exempts_interaction_tokens() {
    let mut rl = RateLimiter::new(RateLimiterConfig {
        global_limit_per_sec: 3,
        global_window_ms: 1_000,
        safety_margin_ms: 0,
        ..RateLimiterConfig::default()
    });
    let r = msg_route(1);
    for i in 0..3 {
        assert!(matches!(
            rl.acquire(&r, 100 + i),
            PermitDecision::Proceed(_)
        ));
    }
    assert_eq!(
        rl.acquire(&r, 200),
        PermitDecision::Delay {
            wait_ms: 900,
            reason: DelayReason::Global,
        }
    );

    // Interaction-token routes bypass the global window.
    let interaction_route = RouteKey {
        method: HttpMethod::Post,
        route_template: Cow::Borrowed(
            "/interactions/{interaction_id}/{interaction_token}/callback",
        ),
        major: MajorParam::Interaction(String::from("tok_xyz")),
    };
    assert!(matches!(
        rl.acquire(&interaction_route, 200),
        PermitDecision::Proceed(_)
    ));

    // After the 1-second window passes, normal route succeeds again.
    assert!(matches!(rl.acquire(&r, 1_101), PermitDecision::Proceed(_)));
}

#[test]
fn scoped_429_distinguishes_global_shared_and_invalid_request_breaker() {
    let mut rl = RateLimiter::new(RateLimiterConfig {
        invalid_request_breaker_threshold: 2,
        invalid_request_window_ms: 600_000,
        safety_margin_ms: 0,
        ..RateLimiterConfig::default()
    });
    let ch1 = msg_route(1);
    let ch2 = msg_route(2);

    // Shared 429 blocks only ch1 and does NOT increment invalid request counter.
    let PermitDecision::Proceed(t1) = rl.acquire(&ch1, 10_000) else {
        panic!("proceed");
    };
    rl.record_response(
        &ch1,
        t1,
        429,
        &RateLimitHeaders {
            scope: Some(RateLimitScope::Shared),
            retry_after_ms: Some(500),
            ..RateLimitHeaders::default()
        },
        10_000,
    );
    assert_eq!(
        rl.acquire(&ch1, 10_100),
        PermitDecision::Delay {
            wait_ms: 400,
            reason: DelayReason::SharedResource,
        }
    );
    assert!(matches!(
        rl.acquire(&ch2, 10_100),
        PermitDecision::Proceed(_)
    ));
    assert_eq!(rl.stats(10_100).invalid_requests_in_window, 0);

    // Two 401 responses trip the invalid-request circuit breaker.
    let PermitDecision::Proceed(t2) = rl.acquire(&ch2, 11_000) else {
        panic!("proceed");
    };
    rl.record_response(&ch2, t2, 401, &RateLimitHeaders::default(), 11_000);
    let PermitDecision::Proceed(t3) = rl.acquire(&ch2, 11_010) else {
        panic!("proceed");
    };
    rl.record_response(&ch2, t3, 403, &RateLimitHeaders::default(), 11_010);

    assert_eq!(
        rl.acquire(&ch2, 12_000),
        PermitDecision::Delay {
            wait_ms: 599_000,
            reason: DelayReason::InvalidRequestCircuitBreaker,
        }
    );
}

#[test]
fn abort_releases_in_flight_bucket_reservation() {
    let mut rl = RateLimiter::new(RateLimiterConfig {
        safety_margin_ms: 0,
        ..RateLimiterConfig::default()
    });
    let ch = msg_route(42);
    let PermitDecision::Proceed(t1) = rl.acquire(&ch, 1_000) else {
        panic!("proceed");
    };
    rl.record_response(
        &ch,
        t1,
        200,
        &RateLimitHeaders {
            limit: Some(1),
            remaining: Some(1),
            reset_after_ms: Some(5_000),
            bucket: Some(String::from("b1")),
            ..RateLimitHeaders::default()
        },
        1_000,
    );

    let PermitDecision::Proceed(t2) = rl.acquire(&ch, 1_100) else {
        panic!("proceed");
    };
    // While t2 is in flight, remaining - in_flight == 0 so another call delays.
    assert!(matches!(
        rl.acquire(&ch, 1_100),
        PermitDecision::Delay {
            reason: DelayReason::RouteBucket,
            ..
        }
    ));
    // Aborting t2 restores the slot immediately.
    rl.abort(&ch, t2);
    assert!(matches!(rl.acquire(&ch, 1_100), PermitDecision::Proceed(_)));
}
