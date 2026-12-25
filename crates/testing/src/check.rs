//! Ordered checks within a single incoming update.

use std::panic::Location;
use std::slice::Iter;

use relega_core::bot::Outcome;
use relega_types::ChatId;
use serde_json::json;

use crate::mock::Call;

pub(crate) struct Check<S> {
    pub(crate) at: &'static Location<'static>,
    pub(crate) expected: Expected<S>,
}

pub(crate) enum Expected<S> {
    Reply(Option<ChatId>, String),
    Contains(String),
    Keyboard(Option<String>, Vec<String>),
    ApiCall(String, String),
    Count(usize),
    NoReply,
    Outcome(Outcome),
    State(fn(&S) -> bool),
}

fn is_reply(call: &Call) -> bool {
    matches!(call.method, "sendMessage" | "editMessageText")
}

fn reply<'a>(cursor: &mut Iter<'a, Call>, expected: &str) -> Result<&'a Call, String> {
    cursor
        .find(|call| is_reply(call))
        .ok_or_else(|| format!("expected {expected}, found no further replies"))
}

fn check_text(call: &Call, expected: &str, exact: bool) -> Result<(), String> {
    let text = &call.body["text"];
    if exact && text.as_str() != Some(expected) {
        return Err(format!("expected reply {expected:?}, got {text}"));
    }
    if !exact && !text.as_str().is_some_and(|s| s.contains(expected)) {
        return Err(format!(
            "expected reply containing {expected:?}, got {text}"
        ));
    }
    Ok(())
}

fn check_keyboard(call: &Call, buttons: &[String]) -> Result<(), String> {
    let rows = call.body["reply_markup"]["inline_keyboard"]
        .as_array()
        .ok_or_else(|| format!("expected inline keyboard {buttons:?}, found none"))?;
    let labels: Vec<_> = rows
        .iter()
        .filter_map(|row| row.as_array())
        .flatten()
        .filter_map(|button| button["text"].as_str())
        .collect();
    for button in buttons {
        if !labels.contains(&button.as_str()) {
            return Err(format!(
                "missing keyboard button {button:?}, got {labels:?}"
            ));
        }
    }
    Ok(())
}

impl<S> Expected<S> {
    pub(crate) fn verify(
        &self,
        cursor: &mut Iter<'_, Call>,
        calls: &[Call],
        outcome: Outcome,
        state: &S,
    ) -> Result<(), String> {
        match self {
            Self::Reply(chat, text) => {
                let call = reply(cursor, &format!("reply {text:?}"))?;
                if let Some(chat) = chat
                    && call.body["chat_id"] != json!(chat)
                {
                    return Err(format!(
                        "expected reply in chat {chat}, got {}",
                        call.body["chat_id"]
                    ));
                }
                check_text(call, text, true)
            }
            Self::Contains(text) => {
                let call = reply(cursor, &format!("reply containing {text:?}"))?;
                check_text(call, text, false)
            }
            Self::Keyboard(part, buttons) => {
                let call = reply(cursor, &format!("reply with keyboard {buttons:?}"))?;
                if let Some(part) = part {
                    check_text(call, part, false)?;
                }
                check_keyboard(call, buttons)
            }
            Self::ApiCall(method, body) => {
                let call = cursor
                    .find(|call| call.method.contains(method))
                    .ok_or_else(|| format!("expected API method containing {method:?}"))?;
                if !call.body.to_string().contains(body) {
                    return Err(format!("expected {} body containing {body:?}", call.method));
                }
                Ok(())
            }
            Self::Count(count) if calls.len() != *count => {
                Err(format!("expected {count} API calls, got {}", calls.len()))
            }
            Self::NoReply if calls.iter().any(is_reply) => Err("expected no reply".into()),
            Self::Outcome(expected) if outcome != *expected => {
                Err(format!("expected {expected:?}, got {outcome:?}"))
            }
            Self::State(test) if !test(state) => Err("session predicate returned false".into()),
            Self::Count(_) | Self::NoReply | Self::Outcome(_) | Self::State(_) => Ok(()),
        }
    }
}
