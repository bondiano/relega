//! Telegram-specific event projection and subscription checks.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;

use thiserror::Error;
#[cfg(not(target_os = "none"))]
use tracing::warn;

use relega_telegram_types::method_info::BOT_API_VERSION;
use relega_telegram_types::model::Update;
use relega_telegram_types::update_info::UpdateKind;

use crate::metadata::{UNKNOWN_UPDATE_BIT, update_kind_bit};
use crate::router::Routable;

/// Compute the exact single-bit mask of an incoming Telegram [`Update`] in O(1).
#[must_use]
pub(crate) fn update_interest_mask(update: &Update) -> u64 {
    if update.message.is_some() {
        update_kind_bit(UpdateKind::Message)
    } else if update.callback_query.is_some() {
        update_kind_bit(UpdateKind::CallbackQuery)
    } else if update.edited_message.is_some() {
        update_kind_bit(UpdateKind::EditedMessage)
    } else if update.channel_post.is_some() {
        update_kind_bit(UpdateKind::ChannelPost)
    } else if update.edited_channel_post.is_some() {
        update_kind_bit(UpdateKind::EditedChannelPost)
    } else if update.inline_query.is_some() {
        update_kind_bit(UpdateKind::InlineQuery)
    } else if update.chosen_inline_result.is_some() {
        update_kind_bit(UpdateKind::ChosenInlineResult)
    } else if update.pre_checkout_query.is_some() {
        update_kind_bit(UpdateKind::PreCheckoutQuery)
    } else if update.shipping_query.is_some() {
        update_kind_bit(UpdateKind::ShippingQuery)
    } else if update.my_chat_member.is_some() {
        update_kind_bit(UpdateKind::MyChatMember)
    } else if update.chat_member.is_some() {
        update_kind_bit(UpdateKind::ChatMember)
    } else if update.chat_join_request.is_some() {
        update_kind_bit(UpdateKind::ChatJoinRequest)
    } else if update.message_reaction.is_some() {
        update_kind_bit(UpdateKind::MessageReaction)
    } else if update.message_reaction_count.is_some() {
        update_kind_bit(UpdateKind::MessageReactionCount)
    } else if update.business_connection.is_some() {
        update_kind_bit(UpdateKind::BusinessConnection)
    } else if update.business_message.is_some() {
        update_kind_bit(UpdateKind::BusinessMessage)
    } else if update.edited_business_message.is_some() {
        update_kind_bit(UpdateKind::EditedBusinessMessage)
    } else if update.deleted_business_messages.is_some() {
        update_kind_bit(UpdateKind::DeletedBusinessMessages)
    } else if update.guest_message.is_some() {
        update_kind_bit(UpdateKind::GuestMessage)
    } else if update.widget_query.is_some() {
        update_kind_bit(UpdateKind::WidgetQuery)
    } else if update.shared_widget_query.is_some() {
        update_kind_bit(UpdateKind::SharedWidgetQuery)
    } else if update.purchased_paid_media.is_some() {
        update_kind_bit(UpdateKind::PurchasedPaidMedia)
    } else if update.poll.is_some() {
        update_kind_bit(UpdateKind::Poll)
    } else if update.poll_answer.is_some() {
        update_kind_bit(UpdateKind::PollAnswer)
    } else if update.chat_boost.is_some() {
        update_kind_bit(UpdateKind::ChatBoost)
    } else if update.removed_chat_boost.is_some() {
        update_kind_bit(UpdateKind::RemovedChatBoost)
    } else if update.managed_bot.is_some() {
        update_kind_bit(UpdateKind::ManagedBot)
    } else if update.subscription.is_some() {
        update_kind_bit(UpdateKind::Subscription)
    } else if update.stopped_message_generation.is_some() {
        update_kind_bit(UpdateKind::StoppedMessageGeneration)
    } else {
        UNKNOWN_UPDATE_BIT
    }
}

impl Routable for Update {
    type Message = Update;

    fn message(&self) -> Option<&Update> {
        Some(self)
    }

    fn interest_mask(&self) -> u64 {
        update_interest_mask(self)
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
