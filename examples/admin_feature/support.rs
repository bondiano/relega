//! Local services and Telegram fixtures. This example never contacts Telegram.

use std::future::{Ready, ready};
use std::mem;
use std::sync::{Arc, Mutex};

use relega::bot::{Change, Context, Provides};
use relega::router::FromContext;
use relega::scope::TurnScope;
use relega::telegram::client::Execute;
use relega::telegram::client::requests::{
    AnswerCallbackQuery, EditMessageReplyMarkup, MessageOrBoolean, SendMessage,
};
use relega::telegram::model::{InlineKeyboardMarkup, MaybeInaccessibleMessage, Message, Update};
use relega::telegram::reply::{answer_alert_scoped, answer_toast_scoped};
pub(crate) use relega_testing::complete;
use relega_testing::factory::Factory;
use relega_testing::mock::{self, Call, MockClient};
use serde_json::Value;

use super::admin::{Media, Turn};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    RightsUnavailable,
    SendFailed,
}

#[derive(Clone, Default)]
pub(crate) struct Audit(pub(crate) Arc<Mutex<Vec<bool>>>);

impl Audit {
    pub(crate) fn record(&self, success: bool) {
        self.0.lock().expect("audit").push(success);
    }
}

#[derive(Clone)]
pub(crate) struct Admins(pub(crate) Arc<[i64]>);

impl Default for Admins {
    fn default() -> Self {
        Self(Arc::from([1, 2, 4]))
    }
}

#[derive(Default)]
pub(crate) struct Services {
    pub(crate) admins: Admins,
    pub(crate) api: Api,
    pub(crate) audit: Audit,
    pub(crate) collection: Arc<Mutex<Option<i64>>>,
}

impl Provides<Admins> for Services {
    fn provide(&self) -> &Admins {
        &self.admins
    }
}

impl Provides<Audit> for Services {
    fn provide(&self) -> &Audit {
        &self.audit
    }
}

#[derive(Clone)]
pub(crate) struct Api {
    client: MockClient,
    events: Arc<Mutex<Vec<String>>>,
}

impl Default for Api {
    fn default() -> Self {
        let respond: fn(&Call, usize) -> Value = |call, index| {
            if call.body["text"] == "fail" {
                mock::error_response(403, "delivery failed")
            } else {
                mock::interactive_response(call, index)
            }
        };
        Self::new(mock::stateful_client(respond).0)
    }
}

impl Api {
    pub(crate) fn new(client: MockClient) -> Self {
        Self {
            client,
            events: Arc::default(),
        }
    }

    pub(crate) fn record(&self, call: impl Into<String>) {
        self.events.lock().expect("call log").push(call.into());
    }

    pub(crate) fn take(&self) -> Vec<String> {
        mem::take(&mut *self.events.lock().expect("call log"))
    }
}

impl Execute<SendMessage> for Api {
    type Error = Failure;

    async fn execute(&self, request: SendMessage) -> Result<Message, Failure> {
        self.record(request.text.clone());
        self.client
            .execute(request)
            .await
            .map_err(|_| Failure::SendFailed)
    }
}

impl Execute<AnswerCallbackQuery> for Api {
    type Error = Failure;

    async fn execute(&self, request: AnswerCallbackQuery) -> Result<bool, Failure> {
        let label = request.text.as_deref().unwrap_or("");
        self.record(format!("answer:{label}"));
        self.client
            .execute(request)
            .await
            .map_err(|_| Failure::SendFailed)
    }
}

impl Execute<EditMessageReplyMarkup> for Api {
    type Error = Failure;

    async fn execute(&self, request: EditMessageReplyMarkup) -> Result<MessageOrBoolean, Failure> {
        if let Some(mid) = request.message_id {
            self.record(format!("edit_markup:{mid}"));
        }
        self.client
            .execute(request)
            .await
            .map_err(|_| Failure::SendFailed)
    }
}

/// A custom extractor captures the reply destination and small shared handles.
pub(crate) struct Chat {
    pub(crate) sender: i64,
    pub(crate) id: i64,
    pub(crate) update_id: i64,
    pub(crate) date: i64,
    pub(crate) callback_id: Option<String>,
    pub(crate) callback_message_id: Option<i64>,
    scope: TurnScope,
    api: Api,
    collection: Arc<Mutex<Option<i64>>>,
    target: SendMessage,
}

impl FromContext<Media, Services> for Chat {
    fn from_context(ctx: &Context<'_, Media, Services>, update: &Update) -> Self {
        let (sender, chat_id, date, callback_id, callback_message_id, target) =
            if let Some(msg) = update.message.as_deref() {
                (
                    msg.from.as_ref().map_or(0, |user| user.id),
                    msg.chat.id,
                    msg.date,
                    None,
                    None,
                    SendMessage::in_context(msg, ""),
                )
            } else if let Some(cb) = update.callback_query.as_deref() {
                let (cid, mid, cb_date) = match cb.message.as_deref() {
                    Some(MaybeInaccessibleMessage::Message(m)) => {
                        (m.chat.id, Some(m.message_id), m.date)
                    }
                    Some(MaybeInaccessibleMessage::Inaccessible(m)) => {
                        (m.chat.id, Some(m.message_id), m.date)
                    }
                    _ => (cb.from.id, None, 0),
                };
                (
                    cb.from.id,
                    cid,
                    cb_date,
                    Some(cb.id.clone()),
                    mid,
                    SendMessage::new(cid, ""),
                )
            } else {
                (0, 0, 0, None, None, SendMessage::new(0, ""))
            };
        Self {
            sender,
            id: chat_id,
            update_id: ctx.update.update_id,
            date,
            callback_id,
            callback_message_id,
            scope: ctx.scope().clone(),
            api: ctx.deps.api.clone(),
            collection: ctx.deps.collection.clone(),
            target,
        }
    }
}

impl Chat {
    pub(crate) fn collection(&self) -> Ready<Result<Option<i64>, Failure>> {
        self.api.record("rights");
        ready(match self.sender {
            1 => Ok(*self.collection.lock().expect("rights")),
            4 => Err(Failure::RightsUnavailable),
            _ => Ok(None),
        })
    }

    pub(crate) async fn send(&self, text: impl Into<String>) -> Result<Message, Failure> {
        let mut request = self.target.clone();
        request.text = text.into();
        self.api.execute(request).await
    }

    pub(crate) async fn send_with_keyboard(
        &self,
        text: impl Into<String>,
        keyboard: InlineKeyboardMarkup,
    ) -> Result<Message, Failure> {
        let mut request = self.target.clone();
        request.text = text.into();
        request = request.reply_markup(keyboard);
        self.api.execute(request).await
    }

    pub(crate) async fn reply(self, text: impl Into<String>) -> Turn {
        self.send(text).await?;
        Ok(Change::Handled)
    }

    pub(crate) async fn answer_toast(&self, text: impl Into<String>) -> Result<(), Failure> {
        if let Some(id) = self.callback_id.as_deref() {
            let _ = answer_toast_scoped(&self.api, &self.scope, id, text).await?;
        } else {
            self.send(text).await?;
        }
        Ok(())
    }

    pub(crate) async fn answer_alert(&self, text: impl Into<String>) -> Result<(), Failure> {
        if let Some(id) = self.callback_id.as_deref() {
            let _ = answer_alert_scoped(&self.api, &self.scope, id, text).await?;
        } else {
            self.send(text).await?;
        }
        Ok(())
    }

    pub(crate) async fn clear_markup(&self, message_id: i64) -> Result<(), Failure> {
        let _ = self
            .api
            .execute(
                EditMessageReplyMarkup::new()
                    .chat_id(self.id)
                    .message_id(message_id),
            )
            .await?;
        Ok(())
    }

    pub(crate) fn typing(&self) -> Typing {
        Typing::start(self.api.clone())
    }

    pub(crate) fn save(&self, collection: i64, album: &str, file: &str) {
        self.api.record(format!("save:{collection}:{album}:{file}"));
    }

    pub(crate) fn clear(&self, collection: i64, revision: i64) {
        self.api.record(format!("clear:{collection}:{revision}"));
    }
}

pub(crate) struct Typing(Api);

impl Typing {
    pub(crate) fn start(api: Api) -> Self {
        api.record("typing:start");
        Self(api)
    }
}

impl Drop for Typing {
    fn drop(&mut self) {
        self.0.record("typing:stop");
    }
}

pub(crate) fn incoming(id: i64, sender: i64, kind: &str, body: &str) -> Update {
    Factory {
        user_id: sender,
        chat_id: 20,
        chat_type: kind.into(),
        date: 10,
    }
    .text(id, body)
}

#[allow(
    dead_code,
    reason = "used by the runnable admin_feature binary and tests/dsl confirmation checks"
)]
pub(crate) fn callback_click(
    id: i64,
    sender: i64,
    message_id: i64,
    date: i64,
    payload: &str,
) -> Update {
    Factory {
        user_id: sender,
        chat_id: 20,
        chat_type: "private".into(),
        date,
    }
    .callback_on_message(id, message_id, payload)
}
