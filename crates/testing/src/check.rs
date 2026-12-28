//! Ordered checks within a single incoming update.

use std::collections::BTreeSet;
use std::panic::Location;
use std::slice::Iter;

use relega_core::bot::Outcome;
use relega_telegram_types::ChatId;
use serde_json::{Value, json};

use crate::mock::Call;

pub(crate) struct Check<S> {
    pub(crate) at: &'static Location<'static>,
    pub(crate) expected: Expected<S>,
}

pub(crate) type CallPredicate = Box<dyn FnOnce(&Call) -> Result<(), String>>;

pub(crate) enum Expected<S> {
    Reply(Option<ChatId>, String),
    Contains(String),
    Keyboard(Option<String>, Vec<String>),
    ApiCall(String, String),
    Request {
        method: &'static str,
        body: Value,
    },
    TypedCall {
        method: &'static str,
        check: CallPredicate,
    },
    Count(usize),
    NoReply,
    Outcome(Outcome),
    State(fn(&S) -> bool),
}

pub(crate) fn is_reply(call: &Call) -> bool {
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

pub(crate) fn check_request(
    cursor: &mut Iter<'_, Call>,
    method: &'static str,
    expected_body: &Value,
) -> Result<(), String> {
    let Some(call) = cursor.find(|call| call.method == method) else {
        let mut pretty = expected_body.clone();
        pretty.sort_all_objects();
        return Err(format!(
            "expected request `{method}` with body {pretty}, found no matching call"
        ));
    };
    if call.body == *expected_body {
        return Ok(());
    }
    Err(describe_body_mismatch(method, expected_body, &call.body))
}

fn describe_body_mismatch(method: &'static str, expected: &Value, actual: &Value) -> String {
    if let (Some(exp_map), Some(act_map)) = (expected.as_object(), actual.as_object()) {
        let keys: BTreeSet<&str> = exp_map
            .keys()
            .chain(act_map.keys())
            .map(String::as_str)
            .collect();
        let mut diffs = Vec::new();
        for key in keys {
            match (exp_map.get(key), act_map.get(key)) {
                (Some(e), Some(a)) if e != a => {
                    diffs.push(format!("{key}: expected {e}, got {a}"));
                }
                (Some(e), None) => diffs.push(format!("{key}: expected {e}, missing")),
                (None, Some(a)) => diffs.push(format!("{key}: unexpected field {a}")),
                _ => {}
            }
        }
        return format!("request `{method}` body mismatch ({})", diffs.join("; "));
    }
    format!("request `{method}` body mismatch: expected {expected}, got {actual}")
}

pub(crate) fn check_reply(
    cursor: &mut Iter<'_, Call>,
    chat: Option<&ChatId>,
    text: &str,
) -> Result<(), String> {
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

impl<S> Expected<S> {
    pub(crate) fn verify(
        self,
        cursor: &mut Iter<'_, Call>,
        calls: &[Call],
        outcome: Outcome,
        state: &S,
    ) -> Result<(), String> {
        match self {
            Self::Reply(chat, text) => check_reply(cursor, chat.as_ref(), &text),
            Self::Contains(text) => {
                let call = reply(cursor, &format!("reply containing {text:?}"))?;
                check_text(call, &text, false)
            }
            Self::Keyboard(part, buttons) => {
                let call = reply(cursor, &format!("reply with keyboard {buttons:?}"))?;
                if let Some(part) = part {
                    check_text(call, &part, false)?;
                }
                check_keyboard(call, &buttons)
            }
            Self::ApiCall(method, body) => {
                let call = cursor
                    .find(|call| call.method.contains(&method))
                    .ok_or_else(|| format!("expected API method containing {method:?}"))?;
                if !call.body.to_string().contains(&body) {
                    return Err(format!("expected {} body containing {body:?}", call.method));
                }
                Ok(())
            }
            Self::Request { method, body } => check_request(cursor, method, &body),
            Self::TypedCall { method, check } => {
                let Some(call) = cursor.find(|call| call.method == method) else {
                    return Err(format!(
                        "expected request `{method}`, found no matching call"
                    ));
                };
                check(call)
            }
            Self::Count(count) if calls.len() != count => {
                Err(format!("expected {count} API calls, got {}", calls.len()))
            }
            Self::NoReply if calls.iter().any(is_reply) => Err("expected no reply".into()),
            Self::Outcome(expected) if outcome != expected => {
                Err(format!("expected {expected:?}, got {outcome:?}"))
            }
            Self::State(test) if !test(state) => Err("session predicate returned false".into()),
            Self::Count(_) | Self::NoReply | Self::Outcome(_) | Self::State(_) => Ok(()),
        }
    }
}
