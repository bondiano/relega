//! Conditional parameter and contract rules that are described in prose in the Bot API contract.

use relega_telegram_types::model::{
    EphemeralMessageParameters, InlineQueryResult, InputPaidMedia, LabeledPrice, ReactionType,
    ShippingOption,
};

use crate::requests::AlbumItem;

/// Telegram Bot API limit on the number of items in `answerInlineQuery`.
pub(crate) const MAX_INLINE_RESULTS: usize = 50;

pub(super) fn destination(
    chat: bool,
    ephemeral: Option<&EphemeralMessageParameters>,
) -> Result<(), &'static str> {
    match ephemeral {
        None if chat => Ok(()),
        Some(params) if params.receiver_user_id.is_some() && chat => Ok(()),
        Some(params)
            if !chat
                && params.receiver_user_id.is_none()
                && params
                    .callback_query_id
                    .as_deref()
                    .is_some_and(|id| !id.is_empty()) =>
        {
            Ok(())
        }
        _ => Err(
            "provide a chat_id (with receiver_user_id for ephemeral delivery) or a callback_query_id alone",
        ),
    }
}

pub(super) fn message(chat: bool, message: bool, inline: Option<&str>) -> Result<(), &'static str> {
    match (chat, message, inline) {
        (true, true, None) => Ok(()),
        (false, false, Some(id)) if !id.is_empty() => Ok(()),
        _ => Err("provide either chat_id and message_id or inline_message_id"),
    }
}

pub(super) fn text(text: bool, rich: bool) -> Result<(), &'static str> {
    if text == rich {
        Err("provide exactly one of text and rich_message")
    } else {
        Ok(())
    }
}

pub(super) fn gift(chat: bool, user: bool) -> Result<(), &'static str> {
    if chat == user {
        Err("provide exactly one of chat_id and user_id")
    } else {
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaFamily {
    Visual,
    Audio,
    Document,
}

fn album_item_family(item: &AlbumItem) -> MediaFamily {
    match item {
        AlbumItem::Photo(_) | AlbumItem::Video(_) | AlbumItem::LivePhoto(_) => MediaFamily::Visual,
        AlbumItem::Audio(_) => MediaFamily::Audio,
        AlbumItem::Document(_) => MediaFamily::Document,
    }
}

pub(super) fn send_media_group(media: &[AlbumItem]) -> Result<(), &'static str> {
    if !(2..=10).contains(&media.len()) {
        return Err("sendMediaGroup requires between 2 and 10 media items");
    }
    let Some(first) = media.first() else {
        return Err("sendMediaGroup requires between 2 and 10 media items");
    };
    let expected = album_item_family(first);
    if media
        .iter()
        .skip(1)
        .any(|item| album_item_family(item) != expected)
    {
        return Err(
            "sendMediaGroup allows mixing photos and videos or homogeneous audio/document groups",
        );
    }
    Ok(())
}

pub(super) fn shipping_query(
    ok: bool,
    shipping_options: Option<&[ShippingOption]>,
    error_message: Option<&str>,
) -> Result<(), &'static str> {
    if ok {
        if error_message.is_some() {
            return Err("answerShippingQuery cannot set error_message when ok is true");
        }
        if shipping_options.is_none_or(<[ShippingOption]>::is_empty) {
            return Err(
                "answerShippingQuery requires at least one shipping_option when ok is true",
            );
        }
        Ok(())
    } else {
        if shipping_options.is_some() {
            return Err("answerShippingQuery cannot set shipping_options when ok is false");
        }
        if error_message.is_none_or(|msg| msg.trim().is_empty()) {
            return Err("answerShippingQuery requires a non-empty error_message when ok is false");
        }
        Ok(())
    }
}

pub(super) fn pre_checkout_query(
    ok: bool,
    error_message: Option<&str>,
) -> Result<(), &'static str> {
    if ok {
        if error_message.is_some() {
            return Err("answerPreCheckoutQuery cannot set error_message when ok is true");
        }
        Ok(())
    } else if error_message.is_none_or(|msg| msg.trim().is_empty()) {
        Err("answerPreCheckoutQuery requires a non-empty error_message when ok is false")
    } else {
        Ok(())
    }
}

pub(super) fn invoice(
    currency: &str,
    provider_token: Option<&str>,
    prices: &[LabeledPrice],
) -> Result<(), &'static str> {
    if prices.is_empty() {
        return Err("invoice must contain at least one price item");
    }
    if currency.eq_ignore_ascii_case("XTR") {
        if provider_token.is_some_and(|token| !token.is_empty()) {
            return Err("Telegram Stars (XTR) invoices must not specify provider_token");
        }
        if prices.len() != 1 {
            return Err("Telegram Stars (XTR) invoices require exactly one price item");
        }
        if prices[0].amount <= 0 {
            return Err("Telegram Stars (XTR) invoice amount must be positive");
        }
    } else if provider_token.is_none_or(|token| token.trim().is_empty()) {
        return Err("fiat invoices require a non-empty provider_token");
    }
    Ok(())
}

pub(super) fn send_paid_media(
    star_count: i64,
    media: &[InputPaidMedia],
) -> Result<(), &'static str> {
    if star_count < 1 {
        return Err("sendPaidMedia requires star_count >= 1");
    }
    if !(1..=10).contains(&media.len()) {
        return Err("sendPaidMedia requires between 1 and 10 media items");
    }
    Ok(())
}

pub(super) fn set_message_reaction(reaction: Option<&[ReactionType]>) -> Result<(), &'static str> {
    if let Some(items) = reaction
        && items
            .iter()
            .any(|item| matches!(item, ReactionType::Paid(_)))
    {
        return Err("setMessageReaction does not allow paid reactions; send emoji or custom_emoji");
    }
    Ok(())
}

pub(super) fn inline_query(results: &[InlineQueryResult]) -> Result<(), &'static str> {
    if results.len() > MAX_INLINE_RESULTS {
        return Err("answerInlineQuery accepts at most 50 results per response");
    }
    Ok(())
}
