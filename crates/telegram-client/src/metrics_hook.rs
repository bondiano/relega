//! Opt-in `metrics` crate instrumentation for outgoing Bot API calls (`feature = "metrics"`).
//!
//! All labels are low-cardinality (`method`, `outcome`, `code`, `kind`) and exclude chat IDs,
//! user IDs, tokens, and message text.

use core::time::Duration;

use metrics::{counter, histogram};

use crate::{ApiErrorKind, ClientError};

/// Metric names emitted by `relega-telegram-client` when `feature = "metrics"` is enabled.
///
/// Kept in sync with `examples/grafana/relega.json`.
pub const CLIENT_METRIC_NAMES: &[&str] = &[
    "relega_client_requests_total",
    "relega_client_request_duration_seconds",
    "relega_client_api_errors_total",
    "relega_client_flood_wait_total",
    "relega_client_flood_wait_seconds",
];

/// Record one completed `Client::execute` call.
pub(crate) fn record_request<T, E>(
    method: &'static str,
    elapsed: Duration,
    result: &Result<T, ClientError<E>>,
) {
    let outcome = match result {
        Ok(_) => "ok",
        Err(ClientError::Telegram { .. }) => "telegram_error",
        Err(ClientError::Transport { .. }) => "transport_error",
        Err(_) => "client_error",
    };

    counter!(
        "relega_client_requests_total",
        "method" => method,
        "outcome" => outcome
    )
    .increment(1);
    histogram!(
        "relega_client_request_duration_seconds",
        "method" => method
    )
    .record(elapsed.as_secs_f64());

    if let Err(err @ ClientError::Telegram { code, .. }) = result {
        let code_label = code_label(*code);
        let kind_label = api_error_kind_label(err.classify());
        counter!(
            "relega_client_api_errors_total",
            "method" => method,
            "code" => code_label,
            "kind" => kind_label
        )
        .increment(1);

        if let ApiErrorKind::TooManyRequests { retry_after } = err.classify() {
            record_flood_wait(method, retry_after);
        }
    }
}

/// Record a Telegram 429 flood-wait response and its optional `retry_after` duration.
pub(crate) fn record_flood_wait(method: &'static str, retry_after: Option<Duration>) {
    counter!("relega_client_flood_wait_total", "method" => method).increment(1);
    if let Some(delay) = retry_after {
        histogram!("relega_client_flood_wait_seconds", "method" => method)
            .record(delay.as_secs_f64());
    }
}

const fn code_label(code: i64) -> &'static str {
    match code {
        400 => "400",
        401 => "401",
        403 => "403",
        404 => "404",
        409 => "409",
        429 => "429",
        500 => "500",
        502 => "502",
        503 => "503",
        504 => "504",
        _ => "other",
    }
}

const fn api_error_kind_label(kind: ApiErrorKind) -> &'static str {
    match kind {
        ApiErrorKind::BotBlocked => "bot_blocked",
        ApiErrorKind::BotKicked => "bot_kicked",
        ApiErrorKind::UserDeactivated => "user_deactivated",
        ApiErrorKind::ChatNotFound => "chat_not_found",
        ApiErrorKind::ChatWriteForbidden => "chat_write_forbidden",
        ApiErrorKind::MessageNotModified => "message_not_modified",
        ApiErrorKind::MessageNotFound => "message_not_found",
        ApiErrorKind::MessageCantBeEdited => "message_cant_be_edited",
        ApiErrorKind::MessageTooLong => "message_too_long",
        ApiErrorKind::TooManyRequests { .. } => "too_many_requests",
        ApiErrorKind::ChatMigrated { .. } => "chat_migrated",
        ApiErrorKind::Unauthorized => "unauthorized",
        ApiErrorKind::Forbidden => "forbidden",
        ApiErrorKind::BadRequest => "bad_request",
        ApiErrorKind::ServerError => "server_error",
        ApiErrorKind::Other => "other",
    }
}
