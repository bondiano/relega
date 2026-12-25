//! Telegram-specific event projection and subscription checks.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use thiserror::Error;
#[cfg(not(target_os = "none"))]
use tracing::warn;

use relega_types::method_info::BOT_API_VERSION;
use relega_types::model::{Message, Update};
use relega_types::update_info::UpdateKind;

use crate::router::Routable;

impl Routable for Update {
    type Message = Message;

    fn message(&self) -> Option<&Message> {
        self.message.as_deref()
    }
}

/// Core error type returned by Relega framework operations.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum Error {
    /// Telegram Bot API returned a non-OK response payload.
    #[error("telegram api error {code}: {description}")]
    TelegramApi {
        /// HTTP or Telegram error code reported by the Bot API.
        code: i64,
        /// Human-readable error description returned by Telegram.
        description: String,
    },
    /// The caller referenced a Telegram Bot API method unknown to this build.
    #[error("unknown bot api method `{method}` for {BOT_API_VERSION}")]
    UnknownMethod {
        /// Method name passed by the caller.
        method: String,
    },
    /// An update kind name is not recognized in `allowed_updates` for this Bot API version.
    #[error("unknown allowed_updates field `{name}` for {BOT_API_VERSION}")]
    UnknownUpdateKind {
        /// Unrecognized field name.
        name: String,
    },
}

/// Validates a list of `allowed_updates` names against the vendored Bot API spec.
///
/// Unknown names return [`Error::UnknownUpdateKind`]. Hosted builds also log a warning.
pub fn parse_allowed_updates<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<UpdateKind>, Error> {
    names
        .into_iter()
        .map(|name| {
            UpdateKind::from_field_name(name).ok_or_else(|| {
                #[cfg(not(target_os = "none"))]
                warn!(
                    field = name,
                    version = BOT_API_VERSION,
                    "unknown allowed_updates field"
                );
                Error::UnknownUpdateKind {
                    name: name.to_owned(),
                }
            })
        })
        .collect()
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<Error>();
};

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;
    use pretty_assertions::assert_eq;

    #[test]
    fn parses_known_allowed_updates_and_rejects_unknown_ones() {
        let parsed = parse_allowed_updates(["message", "callback_query", "widget_query"])
            .expect("known Bot API 10.4 update kinds must parse");
        assert_eq!(
            parsed,
            vec![
                UpdateKind::Message,
                UpdateKind::CallbackQuery,
                UpdateKind::WidgetQuery,
            ]
        );

        let err = parse_allowed_updates(["message", "nonexistent_kind"])
            .expect_err("unknown update kind must fail");
        assert!(err.to_string().contains("nonexistent_kind"));
    }
}
