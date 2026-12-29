//! Telegram Deep Link helpers backed by `getMe` (compatible with
//! [`relega_telegram_client::middleware::GetMeCache`]).
//!
//! All helpers validate payloads locally before issuing `getMe`, so invalid or
//! oversized payloads fail without making a network request.

use ::core::error::Error;
use ::core::fmt;
use alloc::string::String;

use relega_core::deep_link::{
    DeepLink, DeepLinkError, DeepLinkKind, encode_payload_bytes, validate_payload,
};
use relega_telegram_client::Execute;
use relega_telegram_client::requests::GetMe;

/// Failure returned when resolving a bot's username via `getMe` and building a deep link.
#[derive(Debug)]
pub enum BotDeepLinkError<E> {
    /// Calling `getMe` failed.
    Api(E),
    /// Telegram `getMe` returned a bot profile with no `username`.
    MissingBotUsername,
    /// Deep-link username or payload validation failed.
    Link(DeepLinkError),
}

impl<E: fmt::Display> fmt::Display for BotDeepLinkError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api(err) => write!(f, "getMe failed: {err}"),
            Self::MissingBotUsername => {
                f.write_str("bot profile returned by getMe has no username")
            }
            Self::Link(err) => fmt::Display::fmt(err, f),
        }
    }
}

impl<E: Error + 'static> Error for BotDeepLinkError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Api(err) => Some(err),
            Self::MissingBotUsername => None,
            Self::Link(err) => Some(err),
        }
    }
}

impl<E> From<DeepLinkError> for BotDeepLinkError<E> {
    fn from(err: DeepLinkError) -> Self {
        Self::Link(err)
    }
}

async fn resolve_bot_username<A: Execute<GetMe>>(
    api: &A,
) -> Result<String, BotDeepLinkError<A::Error>> {
    let me = api
        .execute(GetMe::new())
        .await
        .map_err(BotDeepLinkError::Api)?;
    me.username
        .filter(|u| !u.is_empty())
        .ok_or(BotDeepLinkError::MissingBotUsername)
}

/// Build a Telegram [`DeepLink`] using the username returned by `api.execute(GetMe::new())`
/// (which may be wrapped with [`relega_telegram_client::middleware::GetMeCache`] to avoid repeated lookups).
///
/// Validates `payload` locally before issuing `getMe`, so invalid payloads make zero network calls.
///
/// # Errors
/// Returns [`BotDeepLinkError`] if `payload` violates Telegram's deep-link alphabet or
/// length rules, `getMe` fails, or the bot has no username.
pub async fn deep_link_from_bot<A>(
    api: &A,
    kind: DeepLinkKind,
    payload: &str,
) -> Result<DeepLink, BotDeepLinkError<A::Error>>
where
    A: Execute<GetMe>,
{
    validate_payload(payload)?;
    let username = resolve_bot_username(api).await?;
    Ok(DeepLink::new(kind, &username, payload)?)
}

/// Build a base64url-encoded Telegram [`DeepLink`] from raw bytes using `getMe`.
///
/// Encodes and validates `bytes` locally before issuing `getMe`, so oversized or empty
/// payloads make zero network calls.
///
/// # Errors
/// Returns [`BotDeepLinkError`] if `bytes` is empty or exceeds 48 bytes, `getMe` fails,
/// or the bot has no username.
pub async fn deep_link_bytes_from_bot<A>(
    api: &A,
    kind: DeepLinkKind,
    bytes: &[u8],
) -> Result<DeepLink, BotDeepLinkError<A::Error>>
where
    A: Execute<GetMe>,
{
    let encoded = encode_payload_bytes(bytes)?;
    let username = resolve_bot_username(api).await?;
    Ok(DeepLink::new(kind, &username, &encoded)?)
}

/// Build an arbitrary validated deep-link URL string from `getMe` (convenience wrapper).
///
/// # Errors
/// Returns [`BotDeepLinkError`] on `getMe` or link validation error.
pub async fn deep_link_url_from_bot<A>(
    api: &A,
    kind: DeepLinkKind,
    payload: &str,
) -> Result<String, BotDeepLinkError<A::Error>>
where
    A: Execute<GetMe>,
{
    deep_link_from_bot(api, kind, payload)
        .await
        .map(|link| String::from(link.as_str()))
}
