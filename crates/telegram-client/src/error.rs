//! Structured Telegram Bot API error classification and delivery-outcome semantics.

use core::time::Duration;

use relega_telegram_types::method_info::is_idempotent;
use relega_telegram_types::model::ResponseParameters;

use crate::ClientError;

/// Coarse transport error classification used for independent retry policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TransportErrorKind {
    /// Connection error, disconnect, timeout, or broken HTTP stream.
    Network,
    /// HTTP 5xx server or gateway response without a Telegram JSON envelope.
    ServerError,
    /// HTTP 429 response without a Telegram JSON envelope.
    RateLimited,
    /// Permanent local configuration, URL, redirect, or size-limit error.
    Permanent,
}

/// Delivery outcome of a failed request without parsing error strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// Rejected before causing side effects (e.g. 429) or a transient failure on an
    /// idempotent method. Safe to retry with appropriate backoff.
    Transient,
    /// Permanently rejected by validation or Telegram (e.g. 400, 401, 403, 404).
    /// Repeating the same request will not succeed.
    Permanent,
    /// A non-idempotent request may have been processed by Telegram before the failure
    /// (e.g. network disconnect, timeout, 5xx, or response decode error after sending).
    /// Automatic replay risks duplicate side effects.
    Unknown,
}

/// Structured classification of a Telegram Bot API rejection.
///
/// Telegram reports specific failure causes in English prose inside `description`.
/// Both the HTTP status code and the description must agree so a matching substring
/// under a different status code stays a generic error (`BadRequest` / `Forbidden` / `Other`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ApiErrorKind {
    /// The user blocked the bot (403).
    BotBlocked,
    /// The bot was kicked or is not a member of the chat (403).
    BotKicked,
    /// The user account was deactivated (403).
    UserDeactivated,
    /// Telegram does not know this chat (400).
    ChatNotFound,
    /// The bot cannot write to this chat (400 or 403).
    ChatWriteForbidden,
    /// The edited message content is identical to the current one (400).
    MessageNotModified,
    /// The target message no longer exists (400).
    MessageNotFound,
    /// The message exists but cannot be edited (400).
    MessageCantBeEdited,
    /// Text or caption exceeds Telegram's maximum length (400).
    MessageTooLong,
    /// Flood control (429). `retry_after` is Telegram's hint, if provided.
    TooManyRequests {
        /// Suggested wait before repeating the request.
        retry_after: Option<Duration>,
    },
    /// The group migrated to a supergroup with a new chat ID.
    ChatMigrated {
        /// Replacement supergroup chat identifier.
        new_chat_id: i64,
    },
    /// Invalid or revoked bot token (401).
    Unauthorized,
    /// Unrecognized 403 error.
    Forbidden,
    /// Unrecognized 400 error.
    BadRequest,
    /// Telegram 5xx server error.
    ServerError,
    /// Non-Telegram error or unrecognized Telegram status code.
    Other,
}

impl<E> ClientError<E> {
    /// Bot API method name associated with this failure.
    pub const fn method(&self) -> &'static str {
        match self {
            Self::InvalidRequest { method, .. }
            | Self::FileIo { method, .. }
            | Self::NonReplayable { method, .. }
            | Self::MultipartUnsupported { method }
            | Self::Encode { method, .. }
            | Self::Aborted { method, .. }
            | Self::QueueFull { method }
            | Self::QueueClosed { method }
            | Self::Transport { method, .. }
            | Self::Decode { method, .. }
            | Self::InvalidEnvelope { method, .. }
            | Self::Telegram { method, .. } => method,
        }
    }

    /// Classify the delivery outcome as [`Outcome::Transient`], [`Outcome::Permanent`],
    /// or [`Outcome::Unknown`] without inspecting error text.
    pub fn outcome(&self) -> Outcome {
        match self {
            Self::InvalidRequest { .. }
            | Self::FileIo { .. }
            | Self::NonReplayable { .. }
            | Self::MultipartUnsupported { .. }
            | Self::Encode { .. }
            | Self::Aborted { .. }
            | Self::QueueClosed { .. } => Outcome::Permanent,
            Self::QueueFull { .. } => Outcome::Transient,
            Self::Telegram { method, code, .. } => match *code {
                429 => Outcome::Transient,
                500..=599 => {
                    if is_idempotent(method) {
                        Outcome::Transient
                    } else {
                        Outcome::Unknown
                    }
                }
                _ => Outcome::Permanent,
            },
            Self::Transport {
                method,
                transient,
                kind,
                ..
            } => {
                if *kind == TransportErrorKind::RateLimited {
                    Outcome::Transient
                } else if *transient {
                    if is_idempotent(method) {
                        Outcome::Transient
                    } else {
                        Outcome::Unknown
                    }
                } else {
                    Outcome::Permanent
                }
            }
            Self::Decode { method, .. } | Self::InvalidEnvelope { method, .. } => {
                if is_idempotent(method) {
                    Outcome::Permanent
                } else {
                    Outcome::Unknown
                }
            }
        }
    }

    /// Raw Telegram error code when this failure is a Telegram rejection.
    pub const fn error_code(&self) -> Option<i64> {
        match self {
            Self::Telegram { code, .. } => Some(*code),
            _ => None,
        }
    }

    /// Raw Telegram error description when this failure is a Telegram rejection.
    pub fn description(&self) -> Option<&str> {
        match self {
            Self::Telegram { description, .. } => Some(description.as_str()),
            _ => None,
        }
    }

    /// Telegram's `parameters.retry_after` hint, if present and nonnegative.
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            Self::Telegram {
                parameters: Some(params),
                ..
            } => params
                .retry_after
                .and_then(|secs| u64::try_from(secs).ok())
                .map(Duration::from_secs),
            _ => None,
        }
    }

    /// Telegram's `parameters.migrate_to_chat_id` replacement chat ID, if present.
    pub const fn migrate_to_chat_id(&self) -> Option<i64> {
        match self {
            Self::Telegram {
                parameters: Some(params),
                ..
            } => params.migrate_to_chat_id,
            _ => None,
        }
    }

    /// Classify a Telegram rejection into a structured [`ApiErrorKind`].
    /// Non-Telegram failures classify as [`ApiErrorKind::Other`].
    pub fn classify(&self) -> ApiErrorKind {
        match self {
            Self::Telegram {
                code,
                description,
                parameters,
                ..
            } => classify_telegram(*code, description, parameters.as_ref()),
            _ => ApiErrorKind::Other,
        }
    }

    /// The user blocked the bot (403).
    pub fn is_bot_blocked(&self) -> bool {
        self.classify() == ApiErrorKind::BotBlocked
    }

    /// The bot was kicked or is not a member of the chat (403).
    pub fn is_bot_kicked(&self) -> bool {
        self.classify() == ApiErrorKind::BotKicked
    }

    /// The user account is deactivated (403).
    pub fn is_user_deactivated(&self) -> bool {
        self.classify() == ApiErrorKind::UserDeactivated
    }

    /// The target chat does not exist (400).
    pub fn is_chat_not_found(&self) -> bool {
        self.classify() == ApiErrorKind::ChatNotFound
    }

    /// The bot cannot post to this chat (400 or 403).
    pub fn is_chat_write_forbidden(&self) -> bool {
        self.classify() == ApiErrorKind::ChatWriteForbidden
    }

    /// The destination cannot be reached now (blocked, kicked, deactivated, unknown, or unwritable).
    pub fn is_chat_unreachable(&self) -> bool {
        matches!(
            self.classify(),
            ApiErrorKind::BotBlocked
                | ApiErrorKind::BotKicked
                | ApiErrorKind::UserDeactivated
                | ApiErrorKind::ChatNotFound
                | ApiErrorKind::ChatWriteForbidden
        )
    }

    /// The message edit made no changes (400).
    pub fn is_message_not_modified(&self) -> bool {
        self.classify() == ApiErrorKind::MessageNotModified
    }

    /// The target message to edit or delete was not found (400).
    pub fn is_message_not_found(&self) -> bool {
        self.classify() == ApiErrorKind::MessageNotFound
    }

    /// The message cannot be edited (400).
    pub fn is_message_cant_be_edited(&self) -> bool {
        self.classify() == ApiErrorKind::MessageCantBeEdited
    }

    /// The text or caption exceeded Telegram's limit (400).
    pub fn is_message_too_long(&self) -> bool {
        self.classify() == ApiErrorKind::MessageTooLong
    }
}

fn classify_telegram(
    code: i64,
    description: &str,
    parameters: Option<&ResponseParameters>,
) -> ApiErrorKind {
    if let Some(new_chat_id) = parameters.and_then(|p| p.migrate_to_chat_id) {
        return ApiErrorKind::ChatMigrated { new_chat_id };
    }
    if code == 429 {
        let retry_after = parameters
            .and_then(|p| p.retry_after)
            .and_then(|secs| u64::try_from(secs).ok())
            .map(Duration::from_secs);
        return ApiErrorKind::TooManyRequests { retry_after };
    }
    let lower = description.to_ascii_lowercase();
    match code {
        401 => ApiErrorKind::Unauthorized,
        403 => {
            if lower.contains("bot was blocked by the user") {
                ApiErrorKind::BotBlocked
            } else if lower.contains("user is deactivated") {
                ApiErrorKind::UserDeactivated
            } else if lower.contains("bot was kicked") || lower.contains("bot is not a member") {
                ApiErrorKind::BotKicked
            } else if is_write_forbidden(&lower) {
                ApiErrorKind::ChatWriteForbidden
            } else {
                ApiErrorKind::Forbidden
            }
        }
        400 => {
            if lower.contains("chat not found") {
                ApiErrorKind::ChatNotFound
            } else if lower.contains("message is not modified") {
                ApiErrorKind::MessageNotModified
            } else if lower.contains("message to edit not found")
                || lower.contains("message to delete not found")
            {
                ApiErrorKind::MessageNotFound
            } else if lower.contains("message can't be edited") {
                ApiErrorKind::MessageCantBeEdited
            } else if lower.contains("message is too long") {
                ApiErrorKind::MessageTooLong
            } else if is_write_forbidden(&lower) {
                ApiErrorKind::ChatWriteForbidden
            } else {
                ApiErrorKind::BadRequest
            }
        }
        500.. => ApiErrorKind::ServerError,
        _ => ApiErrorKind::Other,
    }
}

fn is_write_forbidden(lower: &str) -> bool {
    lower.contains("chat_write_forbidden")
        || lower.contains("have no rights to send a message")
        || lower.contains("not enough rights to send")
        || lower.contains("can't send messages to bots")
}

#[cfg(test)]
mod tests {
    use alloc::borrow::ToOwned;

    use super::{ApiErrorKind, ClientError};

    fn tg_error(method: &'static str, code: i64, description: &str) -> ClientError<()> {
        ClientError::Telegram {
            method,
            code,
            description: description.to_owned(),
            parameters: None,
        }
    }

    #[test]
    fn classifies_edit_and_delete_missing_messages_as_message_not_found() {
        let edit = tg_error(
            "editMessageText",
            400,
            "Bad Request: message to edit not found",
        );
        assert_eq!(edit.classify(), ApiErrorKind::MessageNotFound);
        assert!(edit.is_message_not_found());

        let delete = tg_error(
            "deleteMessage",
            400,
            "Bad Request: message to delete not found",
        );
        assert_eq!(delete.classify(), ApiErrorKind::MessageNotFound);
        assert!(delete.is_message_not_found());

        // Matching prose under a different HTTP status code stays generic.
        let wrong_code = tg_error(
            "deleteMessage",
            403,
            "Forbidden: message to delete not found",
        );
        assert_eq!(wrong_code.classify(), ApiErrorKind::Forbidden);
        assert!(!wrong_code.is_message_not_found());
    }
}
