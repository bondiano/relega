//! Scripted conversations through real programs and session owners.

use std::collections::HashMap;
use std::error::Error;
use std::fmt::{self, Debug};
use std::hash::Hash;
use std::panic::Location;
use std::sync::{Arc, Mutex};

use relega_core::bot::{ChatActor, Outcome, Program};
use relega_core::session::{SessionKey, by_chat, by_chat_and_sender};
use relega_telegram_client::Request;
use relega_telegram_types::ChatId;
use relega_telegram_types::model::{Audio, Message, PhotoSize, Update, Video, Voice};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::check::{Check, Expected};
use crate::complete;
use crate::factory::{self, Factory};
use crate::mock::{self, Call, CallDecodeError, Calls, MockClient, RecordedCall, StatefulClient};

/// One photo item delivered inside [`Conversation::send_album`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlbumPhoto {
    /// Telegram `file_id` of the photo.
    pub file_id: String,
    /// Optional caption attached to this album item.
    pub caption: Option<String>,
}

impl AlbumPhoto {
    /// Construct an album photo with no caption.
    #[must_use]
    pub fn new(file_id: impl Into<String>) -> Self {
        Self {
            file_id: file_id.into(),
            caption: None,
        }
    }

    /// Attach a caption to this album photo.
    #[must_use]
    pub fn caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = Some(caption.into());
        self
    }
}

impl From<&str> for AlbumPhoto {
    fn from(file_id: &str) -> Self {
        Self::new(file_id)
    }
}

impl From<String> for AlbumPhoto {
    fn from(file_id: String) -> Self {
        Self::new(file_id)
    }
}

/// Captured inline button handle storing the rendered `(chat_id, message_id, callback_data)` so a
/// test can replay clicks against an older message version with a fresh `callback_query.id`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ButtonHandle {
    /// Visible label of the captured button.
    pub label: String,
    /// Telegram `chat_id` where the button was rendered.
    pub chat_id: i64,
    /// Telegram `message_id` carrying this button.
    pub message_id: i64,
    /// Exact `callback_data` encoded on the button.
    pub callback_data: String,
}

/// Shared cell capturing a [`ButtonHandle`] during a scripted [`Conversation`] turn.
#[derive(Clone, Debug, Default)]
pub struct ButtonSlot(Arc<Mutex<Option<ButtonHandle>>>);

impl ButtonSlot {
    /// Create an empty capture slot.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Read the captured [`ButtonHandle`], if the capturing turn has run.
    #[must_use]
    pub fn get(&self) -> Option<ButtonHandle> {
        self.0.lock().expect("button slot poisoned").clone()
    }

    fn set(&self, handle: ButtonHandle) {
        *self.0.lock().expect("button slot poisoned") = Some(handle);
    }
}

enum TurnAction {
    Update(Update),
    Click {
        factory: Factory,
        update_id: i64,
        label: String,
        occurrence: Option<usize>,
    },
    ClickCaptured {
        factory: Factory,
        update_id: i64,
        slot: ButtonSlot,
    },
}

struct Turn<S> {
    action: TurnAction,
    at: &'static Location<'static>,
    checks: Vec<Check<S>>,
    captures: Vec<(
        String,
        Option<usize>,
        ButtonSlot,
        &'static Location<'static>,
    )>,
}

/// A sequence of Telegram updates and checks. The program and initializer
/// passed to [`Self::run`] determine the session type.
#[must_use = "finish the conversation with .run(...) or .run_with(...)"]
pub struct Conversation<S, R = fn(&Update) -> Option<SessionKey>> {
    route: R,
    factory: Factory,
    next_id: i64,
    turns: Vec<Turn<S>>,
}

/// Start a script with Telega's default private chat and user. Update ids start at 1.
pub fn conversation<S>() -> Conversation<S> {
    Conversation {
        route: by_chat_and_sender,
        factory: Factory::default(),
        next_id: 1,
        turns: Vec::new(),
    }
}

macro_rules! media {
    ($send:ident, $custom:ident, $kind:ident, $ty:ty, $default:expr) => {
        #[doc = concat!("Send a default ", stringify!($kind), " message.")]
        #[track_caller]
        pub fn $send(self) -> Self {
            self.$custom($default)
        }

        #[doc = concat!("Send a ", stringify!($kind), " with its own Telegram payload.")]
        #[track_caller]
        pub fn $custom(self, media: $ty) -> Self {
            let update = self.factory.$kind(self.next_id, media);
            self.send_update(update)
        }
    };
}

impl<S, R> Conversation<S, R> {
    /// Select owners for the entire script using the same function as the live registry.
    /// The selector runs once per update when the script is executed.
    pub fn session_key<F, K>(self, route: F) -> Conversation<S, F>
    where
        F: Fn(&Update) -> Option<K>,
        K: Eq + Hash,
    {
        Conversation {
            route,
            factory: self.factory,
            next_id: self.next_id,
            turns: self.turns,
        }
    }

    /// Select the sender of subsequent generated events.
    pub const fn as_user(mut self, id: i64) -> Self {
        self.factory.user_id = id;
        self
    }

    /// Select the destination and chat type for subsequent generated events.
    pub fn in_chat(mut self, id: i64, kind: impl Into<String>) -> Self {
        self.factory.chat_id = id;
        self.factory.chat_type = kind.into();
        self
    }

    /// Set the Unix timestamp on subsequent generated messages.
    pub const fn at(mut self, date: i64) -> Self {
        self.factory.date = date;
        self
    }

    /// Send text or a command, including arguments and an optional bot username.
    #[track_caller]
    pub fn send(self, text: impl Into<String>) -> Self {
        let update = self.factory.text(self.next_id, text);
        self.send_update(update)
    }

    /// Press a button with the given raw callback data (for forged/explicit payloads).
    #[track_caller]
    pub fn send_callback(self, data: impl Into<String>) -> Self {
        let update = self.factory.callback(self.next_id, data);
        self.send_update(update)
    }

    /// Click an inline button by its exact visible label from the most recently rendered
    /// keyboard in the current chat, pulling `message_id` from the mock response and
    /// `callback_data` from the rendered markup.
    ///
    /// Failed API calls do not overwrite tracked keyboards; deleting a message or sending
    /// a reply without inline markup clears the tracked keyboard for that chat. Fails if
    /// zero buttons or two or more buttons share `label`, listing all available labels so
    /// the caller can disambiguate via [`Self::click_nth`].
    #[track_caller]
    pub fn click(mut self, label: impl Into<String>) -> Self {
        let update_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.turns.push(Turn {
            action: TurnAction::Click {
                factory: self.factory.clone(),
                update_id,
                label: label.into(),
                occurrence: None,
            },
            at: Location::caller(),
            checks: Vec::new(),
            captures: Vec::new(),
        });
        self
    }

    /// Click the `index`-th (0-based) inline button matching `label` when duplicate labels exist.
    #[track_caller]
    pub fn click_nth(mut self, label: impl Into<String>, index: usize) -> Self {
        let update_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.turns.push(Turn {
            action: TurnAction::Click {
                factory: self.factory.clone(),
                update_id,
                label: label.into(),
                occurrence: Some(index),
            },
            at: Location::caller(),
            checks: Vec::new(),
            captures: Vec::new(),
        });
        self
    }

    /// Capture a button `(chat_id, message_id, callback_data)` from the current turn's rendered
    /// keyboard into `slot` so a later turn can click the old version via [`Self::click_captured`].
    ///
    /// Panics if called before any update has been added to the conversation.
    #[track_caller]
    pub fn capture_button(mut self, label: impl Into<String>, slot: &ButtonSlot) -> Self {
        let turn = self
            .turns
            .last_mut()
            .expect("send an update before capturing a button");
        turn.captures
            .push((label.into(), None, slot.clone(), Location::caller()));
        self
    }

    /// Capture the `index`-th (0-based) button matching `label` from the current turn's
    /// rendered keyboard into `slot`.
    ///
    /// Panics if called before any update has been added to the conversation.
    #[track_caller]
    pub fn capture_button_nth(
        mut self,
        label: impl Into<String>,
        index: usize,
        slot: &ButtonSlot,
    ) -> Self {
        let turn = self
            .turns
            .last_mut()
            .expect("send an update before capturing a button");
        turn.captures
            .push((label.into(), Some(index), slot.clone(), Location::caller()));
        self
    }

    /// Click a previously captured button handle with a fresh `callback_query.id`,
    /// preserving the captured `chat_id` and `message_id` under the current
    /// [`Self::as_user`] sender.
    ///
    /// Fails the turn if `slot` has not been populated by an earlier capture.
    #[track_caller]
    pub fn click_captured(mut self, slot: &ButtonSlot) -> Self {
        let update_id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.turns.push(Turn {
            action: TurnAction::ClickCaptured {
                factory: self.factory.clone(),
                update_id,
                slot: slot.clone(),
            },
            at: Location::caller(),
            checks: Vec::new(),
            captures: Vec::new(),
        });
        self
    }

    /// Send an inline query in the sender's own session.
    #[track_caller]
    pub fn send_inline_query(self, query: impl Into<String>) -> Self {
        let update = self.factory.inline_query(self.next_id, query);
        self.send_update(update)
    }

    media!(
        send_photo,
        send_photo_with,
        photo,
        Vec<PhotoSize>,
        vec![factory::photo_size("test_photo")]
    );
    media!(send_video, send_video_with, video, Video, factory::video());
    media!(send_audio, send_audio_with, audio, Audio, factory::audio());
    media!(send_voice, send_voice_with, voice, Voice, factory::voice());

    /// Send a media-group album of photos sharing `media_group_id`.
    ///
    /// Each item is delivered as an individual update carrying the same `media_group_id`
    /// in order; expectations chained immediately afterward apply to the final item.
    #[track_caller]
    pub fn send_album<I, P>(mut self, media_group_id: impl Into<String>, photos: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<AlbumPhoto>,
    {
        let group_id = media_group_id.into();
        for item in photos {
            let photo = item.into();
            let update = self.factory.media_group_photo(
                self.next_id,
                group_id.clone(),
                photo.file_id,
                photo.caption.as_deref(),
            );
            self = self.send_update(update);
        }
        self
    }

    /// Send an album of `count` synthetic photos sharing a fresh deterministic `media_group_id`.
    #[track_caller]
    pub fn send_photos(self, count: usize) -> Self {
        let group_id = format!("album_{}", self.next_id);
        let photos = (1..=count).map(|idx| AlbumPhoto::new(format!("test_album_photo_{idx}")));
        self.send_album(group_id, photos)
    }

    /// Wrap a custom message, preserving its id, sender and chat.
    #[track_caller]
    pub fn send_message(self, message: Message) -> Self {
        let update = factory::update(self.next_id, message);
        self.send_update(update)
    }

    /// Use a raw update. The next generated id follows this update's id.
    /// By default [`by_chat_and_sender`] selects the owner from the actual payload.
    /// A missing key fails the step before any session is initialized.
    #[track_caller]
    pub fn send_update(mut self, update: Update) -> Self {
        self.next_id = update.update_id.saturating_add(1);
        self.turns.push(Turn {
            action: TurnAction::Update(update),
            at: Location::caller(),
            checks: Vec::new(),
            captures: Vec::new(),
        });
        self
    }

    #[track_caller]
    fn expect(mut self, expected: Expected<S>) -> Self {
        let turn = self
            .turns
            .last_mut()
            .expect("send an update before expecting a result");
        turn.checks.push(Check {
            at: Location::caller(),
            expected,
        });
        self
    }

    /// Consume the next text reply and compare its entire text.
    #[track_caller]
    pub fn expect_reply(self, text: impl Into<String>) -> Self {
        self.expect(Expected::Reply(None, text.into()))
    }

    /// Check the exact text and destination of the next reply.
    #[track_caller]
    pub fn expect_reply_in(self, chat: impl Into<ChatId>, text: impl Into<String>) -> Self {
        self.expect(Expected::Reply(Some(chat.into()), text.into()))
    }

    /// Consume the next text reply and check for a substring.
    #[track_caller]
    pub fn expect_reply_containing(self, text: impl Into<String>) -> Self {
        self.expect(Expected::Contains(text.into()))
    }

    /// Consume the next text reply and look for all labels in its inline keyboard.
    #[track_caller]
    pub fn expect_keyboard(self, buttons: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.expect(Expected::Keyboard(
            None,
            buttons.into_iter().map(Into::into).collect(),
        ))
    }

    /// Check a substring and all button labels on the very same reply.
    #[track_caller]
    pub fn expect_reply_with_keyboard(
        self,
        part: impl Into<String>,
        buttons: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.expect(Expected::Keyboard(
            Some(part.into()),
            buttons.into_iter().map(Into::into).collect(),
        ))
    }

    /// Find the next method containing `method`, then check its compact JSON body.
    #[track_caller]
    pub fn expect_api_call(self, method: impl Into<String>, body: impl Into<String>) -> Self {
        self.expect(Expected::ApiCall(method.into(), body.into()))
    }

    /// Consume the next call matching `Req::METHOD` and assert exact JSON object equality.
    ///
    /// Unlike [`Self::expect_api_call`], this rejects mismatched methods (such as
    /// `sendMessageDraft` instead of `sendMessage`), swapped recipients, extra or
    /// missing fields, and substring matches inside unrelated fields like `callback_data`.
    #[track_caller]
    #[expect(
        clippy::needless_pass_by_value,
        reason = "ergonomic builder call site: expect_request(SendMessage::new(...))"
    )]
    pub fn expect_request<Req: Request>(self, request: Req) -> Self {
        request
            .validate()
            .unwrap_or_else(|why| panic!("invalid expected request `{}`: {why}", Req::METHOD));
        let body = serde_json::to_value(&request)
            .unwrap_or_else(|e| panic!("failed to serialize expected `{}`: {e}", Req::METHOD));
        self.expect(Expected::Request {
            method: Req::METHOD,
            body,
        })
    }

    /// Consume the next call matching `Req::METHOD`, deserialize it into `Req`, and pass it
    /// to `inspect` for flexible field-level assertions.
    #[track_caller]
    pub fn expect_call<Req: Request + DeserializeOwned + 'static>(
        self,
        inspect: impl FnOnce(Req) + 'static,
    ) -> Self {
        self.expect(Expected::TypedCall {
            method: Req::METHOD,
            check: Box::new(move |call| {
                let decoded = call.decode::<Req>().map_err(|err| err.to_string())?;
                inspect(decoded);
                Ok(())
            }),
        })
    }

    /// Count all API calls in this turn, including previously matched ones.
    #[track_caller]
    pub fn expect_call_count(self, count: usize) -> Self {
        self.expect(Expected::Count(count))
    }

    /// Check that the update produced no API calls.
    #[track_caller]
    pub fn expect_no_calls(self) -> Self {
        self.expect_call_count(0)
    }

    /// Check that the update produced no text replies. Other methods are allowed.
    #[track_caller]
    pub fn expect_no_reply(self) -> Self {
        self.expect(Expected::NoReply)
    }

    /// Check the actor's dispatch outcome without advancing the call cursor.
    #[track_caller]
    pub fn expect_outcome(self, outcome: Outcome) -> Self {
        self.expect(Expected::Outcome(outcome))
    }

    /// Check the committed session of the sender without cloning or serializing it.
    #[track_caller]
    pub fn expect_state(self, test: fn(&S) -> bool) -> Self {
        self.expect(Expected::State(test))
    }
}

impl<S, R, K> Conversation<S, R>
where
    R: Fn(&Update) -> Option<K>,
    K: Eq + Hash,
{
    /// Build a program with a fresh recording client and run an immediate script.
    /// Panics with the failing turn and source location on an unexpected result.
    #[track_caller]
    pub fn run<E: Debug + Send + 'static, D: Send + Sync + 'static, P: Program<S, E, D>>(
        self,
        build: impl FnOnce(MockClient) -> P,
        init: impl FnMut() -> S,
    ) -> Report<S, K>
    where
        S: Send + Sync + 'static,
    {
        let (client, calls) = mock::interactive_client();
        self.run_with(&build(client), init, &calls)
    }

    /// Build a program with a stateful offline Telegram simulator (tracking sent/edited/deleted
    /// messages and returning real `message is not modified` / `message to edit not found` errors)
    /// and run an immediate script.
    #[track_caller]
    pub fn run_stateful<E: Debug + Send + 'static, D: Send + Sync + 'static, P: Program<S, E, D>>(
        self,
        build: impl FnOnce(StatefulClient) -> P,
        init: impl FnMut() -> S,
    ) -> Report<S, K>
    where
        S: Send + Sync + 'static,
    {
        let (client, calls) = mock::interactive_stateful_client();
        self.run_with(&build(client), init, &calls)
    }

    /// Use a prebuilt program, including any services or custom mock. All
    /// futures must be immediately ready. For asynchronous work use [`Self::try_run_with`].
    #[track_caller]
    pub fn run_with<E: Debug + Send + 'static, D: Send + Sync + 'static>(
        self,
        program: &impl Program<S, E, D>,
        init: impl FnMut() -> S,
        calls: &Calls,
    ) -> Report<S, K>
    where
        S: Send + Sync + 'static,
    {
        match complete(self.try_run_with(program, init, calls)) {
            Ok(report) => report,
            Err(error) => panic!("{error}"),
        }
    }

    /// Await each actor turn before checking its calls. Supply a dedicated journal
    /// per test and await all relevant effects inside the program.
    ///
    /// # Errors
    /// Returns the first dispatch failure or failed expectation with its location.
    pub async fn try_run_with<E: Debug + Send + 'static, D: Send + Sync + 'static>(
        self,
        program: &impl Program<S, E, D>,
        mut init: impl FnMut() -> S,
        calls: &Calls,
    ) -> Result<Report<S, K>, Failure>
    where
        S: Send + Sync + 'static,
    {
        let mut actors = HashMap::new();
        let mut log = Vec::new();
        let mut keyboards_by_chat: HashMap<i64, (i64, Vec<ButtonHandle>)> = HashMap::new();

        for (index, turn) in self.turns.into_iter().enumerate() {
            let (update, turn_chat_id) =
                resolve_turn_action(turn.action, &keyboards_by_chat, index, turn.at)?;

            let key = (self.route)(&update).ok_or_else(|| {
                let reason = match update.event() {
                    Ok(_) => "no session key for this update".to_owned(),
                    Err(error) => error.to_string(),
                };
                Failure(format!(
                    "turn {} (update {}) at {}\n{reason}",
                    index + 1,
                    update.update_id,
                    turn.at
                ))
            })?;
            let actor = actors.entry(key).or_insert_with(|| ChatActor::new(init()));
            let start = calls.len();
            let result = actor.receive(program, &update).await;
            let offset = log.len();
            let turn_calls = calls.since_with_outcomes(start);
            let last_updated_chat =
                update_chat_keyboards(&mut keyboards_by_chat, &turn_calls, start, turn_chat_id);
            log.extend(turn_calls.into_iter().map(|recorded| recorded.call));
            let current = &log[offset..];
            let failure = |at: &Location<'_>, reason: String| {
                let transcript = if current.is_empty() {
                    "(no API calls)".into()
                } else {
                    mock::transcript(current)
                };
                let sender = match by_chat_and_sender(&update) {
                    Some(SessionKey::ChatSender(chat, user)) => {
                        format!(", chat {chat}, user {user}")
                    }
                    _ => String::new(),
                };
                Failure(format!(
                    "turn {} (update {}{sender}) at {at}\n{reason}\n{transcript}",
                    index + 1,
                    update.update_id,
                ))
            };
            let outcome = result.map_err(|e| failure(turn.at, format!("handler failed: {e:?}")))?;
            let mut cursor = current.iter();
            for check in turn.checks {
                check
                    .expected
                    .verify(&mut cursor, current, outcome, actor.session())
                    .map_err(|why| failure(check.at, why))?;
            }
            let capture_chat = turn_chat_id.or(last_updated_chat);
            let capture_keyboard = capture_chat.and_then(|chat_id| keyboards_by_chat.get(&chat_id));
            for (label, occurrence, slot, at) in turn.captures {
                let handle = resolve_button(capture_keyboard, &label, occurrence)
                    .map_err(|why| failure(at, why))?;
                slot.set(handle);
            }
        }
        Ok(Report { actors, calls: log })
    }
}

fn resolve_turn_action(
    action: TurnAction,
    keyboards_by_chat: &HashMap<i64, (i64, Vec<ButtonHandle>)>,
    index: usize,
    at: &'static Location<'static>,
) -> Result<(Update, Option<i64>), Failure> {
    match action {
        TurnAction::Update(update) => {
            let chat_id = by_chat(&update);
            Ok((update, chat_id))
        }
        TurnAction::Click {
            factory,
            update_id,
            label,
            occurrence,
        } => {
            let handle =
                resolve_button(keyboards_by_chat.get(&factory.chat_id), &label, occurrence)
                    .map_err(|reason| Failure(format!("turn {} at {at}\n{reason}", index + 1)))?;
            let chat_id = factory.chat_id;
            Ok((
                factory.callback_on_message(update_id, handle.message_id, handle.callback_data),
                Some(chat_id),
            ))
        }
        TurnAction::ClickCaptured {
            mut factory,
            update_id,
            slot,
        } => {
            let handle = slot.get().ok_or_else(|| {
                Failure(format!(
                    "turn {} at {at}\nbutton slot is empty (capture a button first)",
                    index + 1,
                ))
            })?;
            let chat_id = handle.chat_id;
            factory.chat_id = chat_id;
            Ok((
                factory.callback_on_message(update_id, handle.message_id, handle.callback_data),
                Some(chat_id),
            ))
        }
    }
}

pub(crate) fn is_keyboard_bearing_method(method: &str) -> bool {
    matches!(
        method,
        "sendMessage"
            | "sendPhoto"
            | "sendVideo"
            | "sendAnimation"
            | "sendDocument"
            | "sendAudio"
            | "sendVoice"
            | "sendSticker"
            | "sendDice"
            | "sendPoll"
            | "sendLocation"
            | "sendVenue"
            | "sendContact"
            | "sendGame"
            | "sendInvoice"
            | "sendPaidMedia"
            | "sendWidget"
            | "sendSharedWidget"
            | "editMessageText"
            | "editMessageCaption"
            | "editMessageMedia"
            | "editMessageReplyMarkup"
    )
}

pub(crate) fn is_message_send_method(method: &str) -> bool {
    matches!(
        method,
        "sendMessage"
            | "sendPhoto"
            | "sendVideo"
            | "sendAnimation"
            | "sendDocument"
            | "sendAudio"
            | "sendVoice"
            | "sendSticker"
            | "sendDice"
            | "sendPoll"
            | "sendLocation"
            | "sendVenue"
            | "sendContact"
            | "sendGame"
            | "sendInvoice"
            | "sendPaidMedia"
            | "sendWidget"
            | "sendSharedWidget"
    )
}

pub(crate) fn extract_inline_buttons_from_body(
    body: &Value,
    chat_id: i64,
    message_id: i64,
) -> Option<Vec<ButtonHandle>> {
    let rows = body
        .get("reply_markup")
        .and_then(|m| m.get("inline_keyboard"))
        .and_then(Value::as_array)?;
    let mut buttons = Vec::new();
    for row in rows {
        if let Some(cols) = row.as_array() {
            for btn in cols {
                if let (Some(text), Some(data)) = (
                    btn.get("text").and_then(Value::as_str),
                    btn.get("callback_data").and_then(Value::as_str),
                ) {
                    buttons.push(ButtonHandle {
                        label: text.to_owned(),
                        chat_id,
                        message_id,
                        callback_data: data.to_owned(),
                    });
                }
            }
        }
    }
    (!buttons.is_empty()).then_some(buttons)
}

fn update_chat_keyboards(
    keyboards_by_chat: &mut HashMap<i64, (i64, Vec<ButtonHandle>)>,
    turn_calls: &[RecordedCall],
    start: usize,
    turn_chat_id: Option<i64>,
) -> Option<i64> {
    let mut last_updated_chat = None;
    for (rel_idx, recorded) in turn_calls.iter().enumerate() {
        if !recorded.succeeded() {
            continue;
        }
        let call = &recorded.call;
        let target_chat = match call.body.get("chat_id") {
            Some(Value::Number(n)) => n.as_i64(),
            Some(_) => None,
            None => turn_chat_id,
        };
        let Some(chat_id) = target_chat else {
            continue;
        };
        if call.method == "deleteMessage" {
            if let Some(deleted_mid) = call.body.get("message_id").and_then(Value::as_i64)
                && keyboards_by_chat
                    .get(&chat_id)
                    .is_some_and(|(mid, _)| *mid == deleted_mid)
            {
                keyboards_by_chat.remove(&chat_id);
            }
            continue;
        }
        if !is_keyboard_bearing_method(call.method) {
            continue;
        }
        let message_id = recorded
            .response_message_id
            .or_else(|| call.body.get("message_id").and_then(Value::as_i64))
            .unwrap_or_else(|| {
                i64::try_from(start.saturating_add(rel_idx))
                    .unwrap_or(0)
                    .saturating_add(1)
            });
        last_updated_chat = Some(chat_id);
        if let Some(buttons) = extract_inline_buttons_from_body(&call.body, chat_id, message_id) {
            keyboards_by_chat.insert(chat_id, (message_id, buttons));
        } else if is_message_send_method(call.method)
            || keyboards_by_chat
                .get(&chat_id)
                .is_none_or(|(mid, _)| *mid == message_id)
        {
            keyboards_by_chat.remove(&chat_id);
        }
    }
    last_updated_chat
}

fn resolve_button(
    keyboard: Option<&(i64, Vec<ButtonHandle>)>,
    label: &str,
    occurrence: Option<usize>,
) -> Result<ButtonHandle, String> {
    let Some((_, buttons)) = keyboard else {
        return Err(format!(
            "cannot click {label:?}: no inline keyboard has been rendered yet"
        ));
    };
    let available: Vec<&str> = buttons.iter().map(|b| b.label.as_str()).collect();
    let matches: Vec<&ButtonHandle> = buttons.iter().filter(|b| b.label == label).collect();
    if let Some(idx) = occurrence {
        return matches.get(idx).copied().cloned().ok_or_else(|| {
            format!(
                "button {label:?} occurrence {idx} not found (matched {}, available labels: {available:?})",
                matches.len()
            )
        });
    }
    match matches.as_slice() {
        [] => Err(format!(
            "no button with label {label:?} (available labels: {available:?})"
        )),
        [single] => Ok((*single).clone()),
        _ => Err(format!(
            "ambiguous button label {label:?} matched {} buttons; use click_nth to disambiguate (available labels: {available:?})",
            matches.len()
        )),
    }
}

/// Session owners and recorded requests from a completed script.
#[derive(Debug)]
pub struct Report<S, K = SessionKey> {
    actors: HashMap<K, ChatActor<S>>,
    /// Calls in turn order, excluding any requests before this run.
    pub calls: Vec<Call>,
}

impl<S> Report<S> {
    /// Prefer the exact chat/user pair, then its anonymous and chatless equivalents.
    /// Use [`Self::session_by_key`] to distinguish equal numeric identifiers.
    pub fn session(&self, chat_id: i64, user_id: i64) -> Option<&S> {
        self.session_by_key(&SessionKey::ChatSender(chat_id, user_id))
            .or_else(|| self.session_by_key(&SessionKey::SenderChat(chat_id, user_id)))
            .or_else(|| {
                if chat_id != user_id {
                    return None;
                }
                self.session_by_key(&SessionKey::Chat(chat_id))
                    .or_else(|| self.session_by_key(&SessionKey::User(user_id)))
            })
    }
}

impl<S, K: Eq + Hash> Report<S, K> {
    /// Look up the exact owner selected by the configured session function.
    pub fn session_by_key(&self, key: &K) -> Option<&S> {
        self.actors.get(key).map(ChatActor::session)
    }

    /// Format the run's requests for a snapshot.
    pub fn transcript(&self) -> String {
        mock::transcript(&self.calls)
    }

    /// Decode every recorded call matching `Req::METHOD` into a typed [`Request`].
    ///
    /// # Errors
    /// Returns [`CallDecodeError`] if any matching call fails deserialization.
    pub fn calls_of<Req: Request + DeserializeOwned>(&self) -> Result<Vec<Req>, CallDecodeError> {
        self.calls
            .iter()
            .filter(|call| call.method == Req::METHOD)
            .map(Call::decode::<Req>)
            .collect()
    }

    /// Decode the first recorded call matching `Req::METHOD`, panicking with transcript context if absent.
    #[track_caller]
    #[must_use]
    pub fn expect_call<Req: Request + DeserializeOwned>(&self) -> Req {
        self.calls
            .iter()
            .find(|call| call.method == Req::METHOD)
            .map_or_else(
                || {
                    panic!(
                        "expected recorded call `{}`, found none\n{}",
                        Req::METHOD,
                        self.transcript()
                    )
                },
                Call::decode::<Req>,
            )
            .unwrap_or_else(|err| panic!("{err}\n{}", self.transcript()))
    }
}

/// Description of the first unexpected turn, with the original assertion location.
#[derive(Debug)]
pub struct Failure(String);

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Failure {}

#[cfg(test)]
mod tests {
    use relega_core::bot::{Bot, Change, Context, Plugin};
    use relega_telegram_client::requests::{
        AnswerCallbackQuery, EditMessageCaption, EditMessageReplyMarkup, SendMessage,
    };
    use relega_telegram_client::{Client, ClientError, Execute};
    use relega_telegram_types::model::{InlineKeyboardButton, InlineKeyboardMarkup};
    use serde_json::Error as JsonError;

    use crate::mock::{Mock, error_response, interactive_response, stateful_client};

    use super::*;

    struct MultiChatMenu;

    impl<F> Plugin<(), ClientError<JsonError>, Client<Mock<F>>> for MultiChatMenu
    where
        F: Fn(&Call, usize) -> Value + Send + Sync + 'static,
    {
        async fn handle(
            &self,
            ctx: Context<'_, (), Client<Mock<F>>>,
        ) -> Result<Change<()>, ClientError<JsonError>> {
            if let Some(cb) = &ctx.update.callback_query {
                let data = cb.data.as_deref().unwrap_or("");
                ctx.deps
                    .execute(AnswerCallbackQuery::new(cb.id.clone()).text(data))
                    .await?;
                if let Some(chat_id) = by_chat(ctx.update) {
                    match data {
                        "clear_markup" => {
                            let _ = ctx
                                .deps
                                .execute(
                                    EditMessageReplyMarkup::new().chat_id(chat_id).message_id(1),
                                )
                                .await;
                        }
                        "clear_caption" => {
                            let _ = ctx
                                .deps
                                .execute(
                                    EditMessageCaption::new()
                                        .chat_id(chat_id)
                                        .message_id(1)
                                        .caption("cleared"),
                                )
                                .await;
                        }
                        "clear_plain" => {
                            let _ = ctx.deps.execute(SendMessage::new(chat_id, "plain")).await;
                        }
                        _ => {}
                    }
                }
                return Ok(Change::Handled);
            }
            let Some(msg) = ctx.update.message.as_deref() else {
                return Ok(Change::Pass);
            };
            match msg.text.as_deref() {
                Some("/menu") => {
                    let label = format!("Btn{}", msg.chat.id);
                    let data = format!("go:{}", msg.chat.id);
                    let kb = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::new(label).callback_data(data),
                    ]]);
                    let _ = ctx
                        .deps
                        .execute(SendMessage::in_context(msg, "Menu").keyboard(kb))
                        .await;
                    Ok(Change::Handled)
                }
                Some("/clear_kb") => {
                    let kb = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::new("Clear").callback_data("clear_markup"),
                        InlineKeyboardButton::new("Caption").callback_data("clear_caption"),
                        InlineKeyboardButton::new("Plain").callback_data("clear_plain"),
                    ]]);
                    let _ = ctx
                        .deps
                        .execute(SendMessage::in_context(msg, "Actions").keyboard(kb))
                        .await;
                    Ok(Change::Handled)
                }
                Some("/fail_kb") => {
                    let kb = InlineKeyboardMarkup::new(vec![vec![
                        InlineKeyboardButton::new("Ghost").callback_data("ghost"),
                    ]]);
                    let _ = ctx
                        .deps
                        .execute(SendMessage::in_context(msg, "FAIL_ME").keyboard(kb))
                        .await;
                    Ok(Change::Handled)
                }
                _ => Ok(Change::Pass),
            }
        }
    }

    #[test]
    fn keyboards_are_isolated_per_chat() {
        let (client, calls) = mock::interactive_client();
        let bot = Bot::new(client).plugin(MultiChatMenu);

        conversation()
            .in_chat(10, "private")
            .as_user(1)
            .send("/menu")
            .in_chat(20, "private")
            .as_user(2)
            .send("/menu")
            .in_chat(10, "private")
            .as_user(1)
            .click("Btn10")
            .expect_api_call("answerCallbackQuery", "go:10")
            .in_chat(20, "private")
            .as_user(2)
            .click("Btn20")
            .expect_api_call("answerCallbackQuery", "go:20")
            .run_with(&bot, || (), &calls);
    }

    #[test]
    fn cleared_markup_removes_tracked_keyboard() {
        for action_label in ["Clear", "Caption", "Plain"] {
            let (client, calls) = mock::interactive_client();
            let bot = Bot::new(client).plugin(MultiChatMenu);
            let err = complete(
                conversation()
                    .in_chat(30, "private")
                    .as_user(1)
                    .send("/clear_kb")
                    .click(action_label)
                    .click(action_label)
                    .try_run_with(&bot, || (), &calls),
            )
            .expect_err("clicking after keyboard removal must fail");
            assert!(
                err.to_string()
                    .contains("no inline keyboard has been rendered yet"),
                "unexpected error for {action_label}: {err}"
            );
        }
    }

    #[test]
    fn failed_api_calls_do_not_overwrite_or_register_keyboards() {
        let (client, calls) = stateful_client(|call, index| {
            if call.method == "sendMessage" && call.body["text"] == "FAIL_ME" {
                error_response(400, "Bad Request: simulated failure")
            } else {
                interactive_response(call, index)
            }
        });
        let bot = Bot::new(client).plugin(MultiChatMenu);

        // Failed call does not overwrite an existing chat keyboard.
        conversation()
            .in_chat(40, "private")
            .as_user(1)
            .send("/menu")
            .send("/fail_kb")
            .click("Btn40")
            .expect_api_call("answerCallbackQuery", "go:40")
            .run_with(&bot, || (), &calls);

        // Failed call in a fresh chat does not register a clickable keyboard.
        let (client2, calls2) = stateful_client(|call, index| {
            if call.method == "sendMessage" && call.body["text"] == "FAIL_ME" {
                error_response(400, "Bad Request: simulated failure")
            } else {
                interactive_response(call, index)
            }
        });
        let bot2 = Bot::new(client2).plugin(MultiChatMenu);
        let err = complete(
            conversation()
                .in_chat(41, "private")
                .as_user(1)
                .send("/fail_kb")
                .click("Ghost")
                .try_run_with(&bot2, || (), &calls2),
        )
        .expect_err("failed sendMessage must not register keyboard");
        assert!(
            err.to_string()
                .contains("no inline keyboard has been rendered yet"),
            "{err}"
        );
    }
}
