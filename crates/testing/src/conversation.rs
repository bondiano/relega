//! Scripted conversations through real programs and session owners.

use std::collections::HashMap;
use std::error::Error;
use std::fmt::{self, Debug};
use std::hash::Hash;
use std::panic::Location;

use relega_client::Request;
use relega_core::bot::{ChatActor, Outcome, Program};
use relega_core::session::{SessionKey, by_chat_and_sender};
use relega_types::ChatId;
use relega_types::model::{Audio, Message, PhotoSize, Update, Video, Voice};

use crate::check::{Check, Expected};
use crate::complete;
use crate::factory::{self, Factory};
use crate::mock::{self, Call, Calls, MockClient};

struct Turn<S> {
    update: Update,
    at: &'static Location<'static>,
    checks: Vec<Check<S>>,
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

    /// Press a button with the given callback data.
    #[track_caller]
    pub fn send_callback(self, data: impl Into<String>) -> Self {
        let update = self.factory.callback(self.next_id, data);
        self.send_update(update)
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
            update,
            at: Location::caller(),
            checks: Vec::new(),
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
        let (client, calls) = mock::message_client();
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
        for (index, turn) in self.turns.into_iter().enumerate() {
            let key = (self.route)(&turn.update).ok_or_else(|| {
                let reason = match turn.update.event() {
                    Ok(_) => "no session key for this update".to_owned(),
                    Err(error) => error.to_string(),
                };
                Failure(format!(
                    "turn {} (update {}) at {}\n{reason}",
                    index + 1,
                    turn.update.update_id,
                    turn.at
                ))
            })?;
            let actor = actors.entry(key).or_insert_with(|| ChatActor::new(init()));
            let start = calls.len();
            let result = actor.receive(program, &turn.update).await;
            let offset = log.len();
            log.extend(calls.since(start));
            let current = &log[offset..];
            let failure = |at: &Location<'_>, reason: String| {
                let transcript = if current.is_empty() {
                    "(no API calls)".into()
                } else {
                    mock::transcript(current)
                };
                let sender = match by_chat_and_sender(&turn.update) {
                    Some(SessionKey::ChatSender(chat, user)) => {
                        format!(", chat {chat}, user {user}")
                    }
                    _ => String::new(),
                };
                Failure(format!(
                    "turn {} (update {}{sender}) at {at}\n{reason}\n{transcript}",
                    index + 1,
                    turn.update.update_id,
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
        }
        Ok(Report { actors, calls: log })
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
