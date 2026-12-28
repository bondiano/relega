//! Helpers for Telegram Bot API 10.x Managed Bots (`getManagedBotToken`).
//!
//! Fetches and validates a managed bot's token via `GetManagedBotToken` without
//! leaking the secret token into error messages, and pairs cleanly with
//! `Telegram::with_token` / `Endpoint::with_token` to reuse HTTP connection pools.

use alloc::string::String;
use core::fmt;

use thiserror::Error;

use crate::Execute;
use crate::requests::GetManagedBotToken;

/// Failure returned by [`resolve_managed_bot_token`] or [`resolve_managed_bot_client`].
///
/// Error formatting never includes raw token secrets.
#[derive(Error)]
#[non_exhaustive]
pub enum ManagedBotError<E> {
    /// The underlying `getManagedBotToken` Bot API call failed.
    #[error("getManagedBotToken failed: {0}")]
    Api(#[source] E),
    /// Telegram returned a token that did not match `<numeric_id>:<secret>`.
    #[error("getManagedBotToken returned an invalid token format")]
    InvalidTokenFormat,
    /// The numeric prefix in the returned token did not match the requested `bot_user_id`.
    #[error("managed bot token id mismatch: expected {expected}, got {actual}")]
    BotIdMismatch {
        /// Requested managed bot `user_id`.
        expected: i64,
        /// Numeric bot ID encoded in the returned token.
        actual: i64,
    },
}

impl<E: fmt::Debug> fmt::Debug for ManagedBotError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(err) => f.debug_tuple("Api").field(err).finish(),
            Self::InvalidTokenFormat => f.write_str("InvalidTokenFormat"),
            Self::BotIdMismatch { expected, actual } => f
                .debug_struct("BotIdMismatch")
                .field("expected", expected)
                .field("actual", actual)
                .finish(),
        }
    }
}

/// Extract the numeric bot ID from a Telegram bot token (`"<bot_id>:<secret>"`).
///
/// Returns `None` if the token is empty, lacks `:`, has an empty secret, or has a
/// non-positive/non-numeric ID prefix.
#[must_use]
pub fn parse_bot_id_from_token(token: &str) -> Option<i64> {
    let (id_part, secret) = token.split_once(':')?;
    if id_part.is_empty() || secret.is_empty() || secret.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let id = id_part.parse::<i64>().ok()?;
    (id > 0).then_some(id)
}

/// Fetch and validate the token for managed bot `bot_user_id` via `getManagedBotToken`.
///
/// Validates both token shape (`<id>:<secret>`) and exact numeric ID equality with
/// `bot_user_id`.
///
/// # Errors
/// Returns [`ManagedBotError::Api`] on transport/API failure,
/// [`ManagedBotError::InvalidTokenFormat`] if the returned token is malformed, or
/// [`ManagedBotError::BotIdMismatch`] if the token prefix disagrees with `bot_user_id`.
pub async fn resolve_managed_bot_token<A>(
    api: &A,
    bot_user_id: i64,
) -> Result<String, ManagedBotError<A::Error>>
where
    A: Execute<GetManagedBotToken>,
{
    let token = api
        .execute(GetManagedBotToken::new(bot_user_id))
        .await
        .map_err(ManagedBotError::Api)?;
    let actual = parse_bot_id_from_token(&token).ok_or(ManagedBotError::InvalidTokenFormat)?;
    if actual != bot_user_id {
        return Err(ManagedBotError::BotIdMismatch {
            expected: bot_user_id,
            actual,
        });
    }
    Ok(token)
}

/// Fetch a managed bot's token via [`resolve_managed_bot_token`] and construct a sibling
/// client using `build_client` (for example `|token| parent_client.with_token(token)`).
pub async fn resolve_managed_bot_client<A, C, F, Err>(
    api: &A,
    bot_user_id: i64,
    build_client: F,
) -> Result<Result<C, Err>, ManagedBotError<A::Error>>
where
    A: Execute<GetManagedBotToken>,
    F: FnOnce(String) -> Result<C, Err>,
{
    let token = resolve_managed_bot_token(api, bot_user_id).await?;
    Ok(build_client(token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_bot_tokens_and_rejects_malformed() {
        assert_eq!(
            parse_bot_id_from_token("123456:AAH-secret_1"),
            Some(123_456)
        );
        assert_eq!(parse_bot_id_from_token("0:secret"), None);
        assert_eq!(parse_bot_id_from_token("-5:secret"), None);
        assert_eq!(parse_bot_id_from_token("123456:"), None);
        assert_eq!(parse_bot_id_from_token(":secret"), None);
        assert_eq!(parse_bot_id_from_token("123456:bad secret"), None);
        assert_eq!(parse_bot_id_from_token("not-a-token"), None);
    }
}
