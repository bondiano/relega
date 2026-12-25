//! Conditional address rules that are only described in prose in the Bot API contract.

use relega_types::model::EphemeralMessageParameters;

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
