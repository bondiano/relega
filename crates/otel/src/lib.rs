//! Isolated OpenTelemetry OTLP exporter, W3C `traceparent` propagation, and `gen_ai.*`
//! semantic-convention telemetry for Relega agents, durable hosts, clusters, and MCP servers.
//!
//! Kept strictly outside `relega-core` and minimal builds (verified by `cargo relega graph`).

pub mod genai;
pub mod propagation;

use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::global;
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_otlp::{
    MetricExporter, Protocol, SpanExporter, WithExportConfig as _, WithHttpConfig as _,
};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::SdkMeterProvider;
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::{Sampler, SdkTracerProvider, Tracer};
use thiserror::Error;
use tracing::Subscriber;
use tracing_opentelemetry::OpenTelemetryLayer;
use tracing_subscriber::registry::LookupSpan;

pub use genai::{attrs, chat_span, execute_tool_span, invoke_agent_span, record_chat_usage};
pub use propagation::{TraceCarrier, TracedEnvelope};

/// Errors returned when initializing OpenTelemetry OTLP exporters.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum OtelError {
    /// Provided `traceparent` header does not conform to W3C Trace Context format.
    #[error("invalid W3C traceparent `{0}`")]
    InvalidTraceparent(String),
    /// Failed to construct HTTP client or OTLP exporter.
    #[error("OTLP exporter initialization failed: {0}")]
    Exporter(String),
}

/// Configuration for [`init_otel_layer`].
#[derive(Clone, Debug)]
pub struct OtelConfig {
    /// `service.name` OpenTelemetry resource attribute.
    pub service_name: String,
    /// OTLP HTTP endpoint base URL (e.g. `"http://127.0.0.1:4318"`).
    pub otlp_endpoint: String,
    /// Export timeout per OTLP HTTP batch.
    pub export_timeout: Duration,
    /// Trace sampling ratio in `[0.0, 1.0]` (default: `1.0`).
    pub sample_ratio: f64,
    /// Privacy flag: record prompt/completion/tool-argument contents into `gen_ai.*` span
    /// attributes. Defaults to **`false`** so user PII and prompts are never leaked to traces
    /// unless explicitly enabled.
    pub capture_prompt_content: bool,
}

impl Default for OtelConfig {
    fn default() -> Self {
        Self {
            service_name: String::from("relega-agent"),
            otlp_endpoint: String::from("http://127.0.0.1:4318"),
            export_timeout: Duration::from_secs(5),
            sample_ratio: 1.0,
            capture_prompt_content: false,
        }
    }
}

impl OtelConfig {
    /// Create a default privacy-first `OTel` configuration for `service_name`.
    #[must_use]
    pub fn new(service_name: impl Into<String>) -> Self {
        Self {
            service_name: service_name.into(),
            ..Self::default()
        }
    }

    /// Set the OTLP HTTP endpoint base URL (e.g. `"http://localhost:4318"`).
    #[must_use]
    pub fn with_endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.otlp_endpoint = endpoint.into();
        self
    }

    /// Explicitly opt in (or out) of capturing prompt/completion content in `gen_ai.*` spans.
    #[must_use]
    pub const fn capture_prompt_content(mut self, capture: bool) -> Self {
        self.capture_prompt_content = capture;
        self
    }

    /// Set parent-based trace ratio sampling (`0.0..=1.0`).
    #[must_use]
    pub const fn with_sample_ratio(mut self, ratio: f64) -> Self {
        self.sample_ratio = ratio.clamp(0.0, 1.0);
        self
    }
}

/// Lifecycle guard owning the configured `SdkTracerProvider` and `SdkMeterProvider`.
///
/// Flushes buffered spans and metrics cleanly when [`OtelGuard::shutdown`] is called or
/// on `Drop`.
pub struct OtelGuard {
    tracer_provider: SdkTracerProvider,
    meter_provider: Option<SdkMeterProvider>,
    shut_down: bool,
}

impl OtelGuard {
    /// Borrow the active [`SdkTracerProvider`].
    #[must_use]
    pub const fn tracer_provider(&self) -> &SdkTracerProvider {
        &self.tracer_provider
    }

    /// Borrow the active [`SdkMeterProvider`], if initialized.
    #[must_use]
    pub const fn meter_provider(&self) -> Option<&SdkMeterProvider> {
        self.meter_provider.as_ref()
    }

    /// Flush pending spans and metrics and shut down background OTLP exporters cleanly.
    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        let _ = self.tracer_provider.shutdown();
        if let Some(mp) = &self.meter_provider {
            let _ = mp.shutdown();
        }
    }
}

impl Drop for OtelGuard {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

/// Initialize OTLP HTTP/protobuf tracing and metrics exporters and return a
/// [`tracing_opentelemetry::OpenTelemetryLayer`] plus lifecycle [`OtelGuard`].
///
/// Installs W3C `TraceContextPropagator` globally so `traceparent` extraction/injection works
/// consistently across HTTP, durable queues, cluster links, and MCP transports.
pub fn init_otel_layer<S>(
    config: &OtelConfig,
) -> Result<(OpenTelemetryLayer<S, Tracer>, OtelGuard), OtelError>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    global::set_text_map_propagator(TraceContextPropagator::new());

    let http_client = reqwest::Client::builder()
        .timeout(config.export_timeout)
        .build()
        .map_err(|err| OtelError::Exporter(err.to_string()))?;

    let base = config.otlp_endpoint.trim_end_matches('/');
    let span_exporter = SpanExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(format!("{base}/v1/traces"))
        .with_http_client(http_client.clone())
        .with_timeout(config.export_timeout)
        .build()
        .map_err(|err| OtelError::Exporter(err.to_string()))?;

    let metric_exporter = MetricExporter::builder()
        .with_http()
        .with_protocol(Protocol::HttpBinary)
        .with_endpoint(format!("{base}/v1/metrics"))
        .with_http_client(http_client)
        .with_timeout(config.export_timeout)
        .build()
        .map_err(|err| OtelError::Exporter(err.to_string()))?;

    let resource = Resource::builder()
        .with_service_name(config.service_name.clone())
        .with_attribute(KeyValue::new("telemetry.sdk.framework", "relega"))
        .build();

    let tracer_provider = SdkTracerProvider::builder()
        .with_resource(resource.clone())
        .with_sampler(Sampler::ParentBased(Box::new(Sampler::TraceIdRatioBased(
            config.sample_ratio,
        ))))
        .with_batch_exporter(span_exporter)
        .build();

    let meter_provider = SdkMeterProvider::builder()
        .with_resource(resource)
        .with_periodic_exporter(metric_exporter)
        .build();

    let tracer = tracer_provider.tracer(config.service_name.clone());
    global::set_tracer_provider(tracer_provider.clone());
    global::set_meter_provider(meter_provider.clone());

    let layer = tracing_opentelemetry::layer().with_tracer(tracer);
    let guard = OtelGuard {
        tracer_provider,
        meter_provider: Some(meter_provider),
        shut_down: false,
    };
    Ok((layer, guard))
}

/// Build an [`OpenTelemetryLayer`] backed by an existing [`SdkTracerProvider`] (useful for
/// custom pipelines or offline `InMemorySpanExporter` tests).
#[must_use]
pub fn layer_from_provider<S>(
    provider: &SdkTracerProvider,
    tracer_name: impl Into<String>,
) -> OpenTelemetryLayer<S, Tracer>
where
    S: Subscriber + for<'span> LookupSpan<'span>,
{
    global::set_text_map_propagator(TraceContextPropagator::new());
    let tracer = provider.tracer(tracer_name.into());
    tracing_opentelemetry::layer().with_tracer(tracer)
}
