//! W3C `traceparent` / `tracestate` propagation across `TurnScope`, `DurableHost`
//! inbox/outbox payloads, `ClusterNode` forwarding, `relega-agent`, and `relega-mcp`.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use opentelemetry::Context as OtelContext;
use opentelemetry::propagation::{Extractor, Injector, TextMapPropagator};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use relega_core::scope::{TurnScope, extract_w3c_trace_id};
use serde::{Deserialize, Serialize};

use crate::OtelError;

static TRACE_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Serializable W3C Trace Context carrier (`traceparent` + optional `tracestate`).
///
/// Propagates trace correlation across `TurnScope`, `DurableHost` outbox/inbox payloads,
/// `ClusterNode` RPCs, `relega-agent` `LlmRequest`/`ToolContext`, and `relega-mcp` headers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceCarrier {
    /// W3C `traceparent` header (`"00-<32hex>-<16hex>-<2hex>"`).
    pub traceparent: String,
    /// Optional W3C `tracestate` header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tracestate: Option<String>,
}

impl TraceCarrier {
    /// Parse and validate an incoming W3C `traceparent` string (with optional `tracestate`).
    pub fn parse(
        traceparent: impl Into<String>,
        tracestate: Option<String>,
    ) -> Result<Self, OtelError> {
        let tp = traceparent.into();
        let trimmed = tp.trim();
        if extract_w3c_trace_id(trimmed).is_none() {
            return Err(OtelError::InvalidTraceparent(tp));
        }
        Ok(Self {
            traceparent: trimmed.to_ascii_lowercase(),
            tracestate,
        })
    }

    /// Generate a fresh sampled W3C `traceparent` without requiring global RNG crates.
    #[must_use]
    pub fn generate() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0_u128, |d| d.as_nanos());
        let seq = TRACE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let bytes = now.to_le_bytes();
        let now_lo = u64::from_le_bytes([
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        ]);
        let now_hi = u64::from_le_bytes([
            bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15],
        ]);
        let hi = now_hi ^ 0x517c_c1b7_2722_0a95;
        let lo = now_lo ^ seq.wrapping_mul(0x9e37_79b9_7f4a_7c15).max(1);
        let span = (lo ^ hi).rotate_left(17).max(1);
        Self {
            traceparent: format!("00-{hi:016x}{lo:016x}-{span:016x}-01"),
            tracestate: None,
        }
    }

    /// Extract the 32-hex W3C `trace_id` segment.
    #[must_use]
    pub fn trace_id(&self) -> &str {
        extract_w3c_trace_id(&self.traceparent).unwrap_or("")
    }

    /// Extract the 16-hex W3C `span_id` segment.
    #[must_use]
    pub fn span_id(&self) -> &str {
        self.traceparent.split('-').nth(2).unwrap_or("")
    }

    /// Attach this trace carrier to a [`TurnScope`] so Flight Recorder (`TurnRecord.trace_id`),
    /// Live Tap, `relega-agent`, and `relega-mcp` inherit the trace automatically.
    pub fn attach_to_turn_scope(&self, scope: &TurnScope) {
        scope.set_traceparent(self.traceparent.clone());
    }

    /// Read a [`TraceCarrier`] from a [`TurnScope`], if attached and valid.
    #[must_use]
    pub fn from_turn_scope(scope: &TurnScope) -> Option<Self> {
        let tp = scope.traceparent()?;
        Self::parse(tp, None).ok()
    }

    /// Extract a [`TraceCarrier`] from an HTTP/RPC header map (case-insensitive keys).
    #[must_use]
    pub fn from_headers(headers: &BTreeMap<String, String>) -> Option<Self> {
        let mut tp = None;
        let mut ts = None;
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("traceparent") {
                tp = Some(v.clone());
            } else if k.eq_ignore_ascii_case("tracestate") {
                ts = Some(v.clone());
            }
        }
        Self::parse(tp?, ts).ok()
    }

    /// Inject `traceparent` (and `tracestate` when present) into an outbound header map.
    pub fn inject_headers(&self, headers: &mut BTreeMap<String, String>) {
        headers.insert(String::from("traceparent"), self.traceparent.clone());
        if let Some(ts) = &self.tracestate {
            headers.insert(String::from("tracestate"), ts.clone());
        }
    }

    /// Convert this carrier into an OpenTelemetry [`OtelContext`] using W3C `TraceContextPropagator`.
    #[must_use]
    pub fn to_otel_context(&self) -> OtelContext {
        let mut map = BTreeMap::new();
        self.inject_headers(&mut map);
        let propagator = TraceContextPropagator::new();
        propagator.extract(&MapCarrier(&map))
    }

    /// Capture a [`TraceCarrier`] from an active OpenTelemetry [`OtelContext`].
    #[must_use]
    pub fn from_otel_context(cx: &OtelContext) -> Option<Self> {
        let mut map = BTreeMap::new();
        let propagator = TraceContextPropagator::new();
        propagator.inject_context(cx, &mut MutMapCarrier(&mut map));
        Self::from_headers(&map)
    }
}

/// Durable payload envelope carrying a W3C [`TraceCarrier`] alongside any `DurableHost`
/// inbox/outbox message or `ClusterNode` forwarded payload.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TracedEnvelope<T> {
    /// Optional W3C trace context propagated across durable storage or cluster hops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<TraceCarrier>,
    /// Underlying domain payload.
    pub payload: T,
}

impl<T> TracedEnvelope<T> {
    /// Wrap `payload` together with `trace`.
    #[must_use]
    pub const fn new(trace: Option<TraceCarrier>, payload: T) -> Self {
        Self { trace, payload }
    }

    /// Wrap `payload` inheriting whatever `traceparent` is currently attached to `scope`.
    #[must_use]
    pub fn from_turn_scope(scope: &TurnScope, payload: T) -> Self {
        Self {
            trace: TraceCarrier::from_turn_scope(scope),
            payload,
        }
    }

    /// Re-attach the stored trace context onto a destination [`TurnScope`] on replay/delivery.
    pub fn restore_into_scope(&self, scope: &TurnScope) {
        if let Some(trace) = &self.trace {
            trace.attach_to_turn_scope(scope);
        }
    }
}

struct MapCarrier<'a>(&'a BTreeMap<String, String>);

impl Extractor for MapCarrier<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(String::as_str).collect()
    }
}

struct MutMapCarrier<'a>(&'a mut BTreeMap<String, String>);

impl Injector for MutMapCarrier<'_> {
    fn set(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
}
