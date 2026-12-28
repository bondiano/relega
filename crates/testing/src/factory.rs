//! Deterministic Telegram updates with the same default identities as Telega.
//! The caller supplies the update id. Generated messages reuse it as their id.

use relega_telegram_types::model::{
    Audio, BotFullInfo, Chat, Message, PhotoSize, Update, User, Video, Voice,
};
use serde_json::{Value, from_value, json};

/// Sender, conversation and timestamp shared by the generated fixtures.
#[derive(Clone, Debug)]
pub struct Factory {
    /// User sending the message or query.
    pub user_id: i64,
    /// Destination of messages and callback queries.
    pub chat_id: i64,
    /// Telegram chat kind, such as `private` or `supergroup`.
    pub chat_type: String,
    /// Timestamp in seconds since the Unix epoch.
    pub date: i64,
}

impl Default for Factory {
    fn default() -> Self {
        Self {
            user_id: 987_654_321,
            chat_id: 123_456_789,
            chat_type: "private".into(),
            date: 1_640_995_200,
        }
    }
}

impl Factory {
    fn sender(&self) -> Value {
        json!({
            "id": self.user_id, "is_bot": false, "first_name": "TestUser", "username": "testuser"
        })
    }

    fn envelope(&self, id: i64) -> Message {
        from_value(json!({
            "message_id": id, "date": self.date, "from": self.sender(),
            "chat": {"id": self.chat_id, "type": self.chat_type, "first_name": "TestUser"}
        }))
        .expect("valid Telegram message fixture")
    }

    /// Build a text message. A leading `/command@bot` gets a `bot_command` entity
    /// covering only the first token. The original text and payload stay intact.
    pub fn message(&self, id: i64, text: impl Into<String>) -> Message {
        let mut msg = self.envelope(id);
        let text = text.into();
        if text.starts_with('/')
            && let Some(token) = text.split_whitespace().next()
            && token.len() > 1
        {
            msg.entities = Some(vec![
                from_value(json!({
                    "type": "bot_command", "offset": 0, "length": token.encode_utf16().count()
                }))
                .expect("valid command entity"),
            ]);
        }
        msg.text = Some(text);
        msg
    }

    /// Send text or a command from this user and chat.
    pub fn text(&self, id: i64, text: impl Into<String>) -> Update {
        update(id, self.message(id, text))
    }

    /// Send a leading command (adding `/` automatically if omitted).
    pub fn command(&self, id: i64, command: impl Into<String>) -> Update {
        let command = command.into();
        let text = if command.starts_with('/') {
            command
        } else {
            format!("/{command}")
        };
        self.text(id, text)
    }

    /// Send a forum topic message (`is_topic_message = true`, `message_thread_id = Some(thread_id)`).
    pub fn forum_text(&self, id: i64, thread_id: i64, text: impl Into<String>) -> Update {
        let mut msg = self.message(id, text);
        msg.is_topic_message = Some(true);
        msg.message_thread_id = Some(thread_id);
        update(id, msg)
    }

    /// Send a `business_message` update carrying `business_connection_id`.
    pub fn business_text(
        &self,
        id: i64,
        connection_id: impl Into<String>,
        text: impl Into<String>,
    ) -> Update {
        let mut msg = self.message(id, text);
        msg.business_connection_id = Some(connection_id.into());
        let mut event: Update = from_value(json!({"update_id": id})).expect("valid update id");
        event.business_message = Some(Box::new(msg));
        event
    }

    /// Send an `edited_message` update.
    pub fn edited_text(&self, id: i64, text: impl Into<String>) -> Update {
        let mut event: Update = from_value(json!({"update_id": id})).expect("valid update id");
        event.edited_message = Some(Box::new(self.message(id, text)));
        event
    }

    /// Send a `channel_post` update without a `from` user.
    pub fn channel_post(&self, id: i64, text: impl Into<String>) -> Update {
        let mut msg = self.message(id, text);
        msg.from = None;
        let mut event: Update = from_value(json!({"update_id": id})).expect("valid update id");
        event.channel_post = Some(Box::new(msg));
        event
    }

    /// Send a photo with the supplied sizes in their original order.
    pub fn photo(&self, id: i64, photos: Vec<PhotoSize>) -> Update {
        let mut msg = self.envelope(id);
        msg.photo = Some(photos);
        update(id, msg)
    }

    /// Send a photo with a media caption (leaving `text` unset).
    pub fn caption_photo(
        &self,
        id: i64,
        photos: Vec<PhotoSize>,
        caption: impl Into<String>,
    ) -> Update {
        let mut msg = self.envelope(id);
        msg.photo = Some(photos);
        msg.caption = Some(caption.into());
        update(id, msg)
    }

    /// Send a video message.
    pub fn video(&self, id: i64, video: Video) -> Update {
        let mut msg = self.envelope(id);
        msg.video = Some(Box::new(video));
        update(id, msg)
    }

    /// Send an audio file.
    pub fn audio(&self, id: i64, audio: Audio) -> Update {
        let mut msg = self.envelope(id);
        msg.audio = Some(Box::new(audio));
        update(id, msg)
    }

    /// Send a voice note.
    pub fn voice(&self, id: i64, voice: Voice) -> Update {
        let mut msg = self.envelope(id);
        msg.voice = Some(Box::new(voice));
        update(id, msg)
    }

    /// Press a callback button attached to a message in this chat.
    pub fn callback(&self, id: i64, data: impl Into<String>) -> Update {
        self.callback_on_message(id, id, data)
    }

    /// Press a callback button attached to a specific `message_id` in this chat.
    pub fn callback_on_message(&self, id: i64, message_id: i64, data: impl Into<String>) -> Update {
        from_value(json!({
            "update_id": id,
            "callback_query": {
                "id": format!("test_callback_query_{id}"), "from": self.sender(),
                "message": self.message(message_id, ""), "chat_instance": "test_chat_instance",
                "data": data.into()
            }
        }))
        .expect("valid callback query fixture")
    }

    /// Send a geographic location message in this chat.
    pub fn location(&self, id: i64, latitude: f64, longitude: f64) -> Update {
        let mut msg = self.envelope(id);
        msg.location = Some(
            from_value(json!({ "latitude": latitude, "longitude": longitude }))
                .expect("valid location fixture"),
        );
        update(id, msg)
    }

    /// Press a callback button attached to an inline message (no `chat` or `message`).
    pub fn inline_callback(
        &self,
        id: i64,
        inline_message_id: impl Into<String>,
        data: impl Into<String>,
    ) -> Update {
        from_value(json!({
            "update_id": id,
            "callback_query": {
                "id": format!("test_callback_query_{id}"), "from": self.sender(),
                "inline_message_id": inline_message_id.into(),
                "chat_instance": "test_chat_instance",
                "data": data.into()
            }
        }))
        .expect("valid inline callback query fixture")
    }

    /// Create an inline query, which has a sender but no chat.
    pub fn inline_query(&self, id: i64, query: impl Into<String>) -> Update {
        self.inline_query_with_offset(id, query, "")
    }

    /// Create an inline query with an explicit pagination `offset`.
    pub fn inline_query_with_offset(
        &self,
        id: i64,
        query: impl Into<String>,
        offset: impl Into<String>,
    ) -> Update {
        from_value(json!({
            "update_id": id,
            "inline_query": {
                "id": format!("test_inline_query_{id}"), "from": self.sender(),
                "query": query.into(), "offset": offset.into()
            }
        }))
        .expect("valid inline query fixture")
    }

    /// Create a `chosen_inline_result` update from this sender.
    pub fn chosen_inline_result(
        &self,
        id: i64,
        result_id: impl Into<String>,
        query: impl Into<String>,
    ) -> Update {
        from_value(json!({
            "update_id": id,
            "chosen_inline_result": {
                "result_id": result_id.into(),
                "from": self.sender(),
                "query": query.into()
            }
        }))
        .expect("valid chosen_inline_result fixture")
    }

    /// Create a photo message belonging to an album (`media_group_id`).
    pub fn media_group_photo(
        &self,
        id: i64,
        media_group_id: impl Into<String>,
        file_id: impl Into<String>,
        caption: Option<&str>,
    ) -> Update {
        let mut msg = self.envelope(id);
        msg.media_group_id = Some(media_group_id.into());
        msg.photo = Some(vec![photo_size(file_id)]);
        msg.caption = caption.map(str::to_owned);
        update(id, msg)
    }

    /// Create a `shipping_query` update with a sample US shipping address.
    pub fn shipping_query(&self, id: i64, payload: impl Into<String>) -> Update {
        from_value(json!({
            "update_id": id,
            "shipping_query": {
                "id": format!("ship_{id}"),
                "from": self.sender(),
                "invoice_payload": payload.into(),
                "shipping_address": {
                    "country_code": "US",
                    "state": "CA",
                    "city": "San Francisco",
                    "street_line1": "1 Market St",
                    "street_line2": "",
                    "post_code": "94105"
                }
            }
        }))
        .expect("valid shipping_query fixture")
    }

    /// Create a `pre_checkout_query` update for `currency`, `total_amount`, and `payload`.
    pub fn pre_checkout_query(
        &self,
        id: i64,
        currency: impl Into<String>,
        total_amount: i64,
        payload: impl Into<String>,
    ) -> Update {
        from_value(json!({
            "update_id": id,
            "pre_checkout_query": {
                "id": format!("pcq_{id}"),
                "from": self.sender(),
                "currency": currency.into(),
                "total_amount": total_amount,
                "invoice_payload": payload.into()
            }
        }))
        .expect("valid pre_checkout_query fixture")
    }

    /// Create a message carrying `successful_payment` with Telegram and provider charge IDs.
    pub fn successful_payment(
        &self,
        id: i64,
        currency: impl Into<String>,
        total_amount: i64,
        payload: impl Into<String>,
        telegram_charge_id: impl Into<String>,
        provider_charge_id: impl Into<String>,
    ) -> Update {
        let mut msg = self.envelope(id);
        msg.successful_payment = Some(
            from_value(json!({
                "currency": currency.into(),
                "total_amount": total_amount,
                "invoice_payload": payload.into(),
                "telegram_payment_charge_id": telegram_charge_id.into(),
                "provider_payment_charge_id": provider_charge_id.into()
            }))
            .expect("valid successful_payment fixture"),
        );
        update(id, msg)
    }

    /// Create a `purchased_paid_media` update from this sender.
    pub fn purchased_paid_media(&self, id: i64, payload: impl Into<String>) -> Update {
        from_value(json!({
            "update_id": id,
            "purchased_paid_media": {
                "from": self.sender(),
                "paid_media_payload": payload.into()
            }
        }))
        .expect("valid purchased_paid_media fixture")
    }

    /// Create a message carrying Mini App `web_app_data`.
    pub fn web_app_data(
        &self,
        id: i64,
        button_text: impl Into<String>,
        data: impl Into<String>,
    ) -> Update {
        let mut msg = self.envelope(id);
        msg.web_app_data = Some(
            from_value(json!({
                "data": data.into(),
                "button_text": button_text.into()
            }))
            .expect("valid web_app_data fixture"),
        );
        update(id, msg)
    }

    /// Create a `message_reaction` update transitioning from `old_emojis` to `new_emojis`.
    pub fn message_reaction(
        &self,
        id: i64,
        message_id: i64,
        old_emojis: &[&str],
        new_emojis: &[&str],
    ) -> Update {
        let to_json = |list: &[&str]| -> Vec<Value> {
            list.iter()
                .map(|e| json!({ "type": "emoji", "emoji": e }))
                .collect()
        };
        from_value(json!({
            "update_id": id,
            "message_reaction": {
                "chat": { "id": self.chat_id, "type": self.chat_type },
                "message_id": message_id,
                "user": self.sender(),
                "date": self.date,
                "old_reaction": to_json(old_emojis),
                "new_reaction": to_json(new_emojis)
            }
        }))
        .expect("valid message_reaction fixture")
    }
}

/// Wrap a custom message, preserving its original id, sender, chat and timestamp.
pub fn update(id: i64, message: Message) -> Update {
    let mut event: Update = from_value(json!({"update_id": id})).expect("valid update id");
    event.message = Some(Box::new(message));
    event
}

/// Build a raw [`Update`] from a JSON object, overriding `update_id` with `id`.
pub fn raw_update(id: i64, mut payload: Value) -> Update {
    if let Some(object) = payload.as_object_mut() {
        object.insert("update_id".into(), json!(id));
    }
    from_value(payload).expect("valid raw update JSON")
}

/// Build a deterministic Telegram [`User`] fixture.
pub fn user(id: i64) -> User {
    from_value(json!({
        "id": id,
        "is_bot": false,
        "first_name": format!("User{id}"),
        "username": format!("user_{id}")
    }))
    .expect("valid user fixture")
}

/// Build a deterministic Bot API 10.5 [`BotFullInfo`] fixture for `getMe` stubs.
pub fn bot(id: i64) -> BotFullInfo {
    from_value(json!({
        "id": id,
        "is_bot": true,
        "first_name": format!("Bot{id}"),
        "username": format!("bot_{id}"),
        "can_join_groups": true,
        "can_read_all_group_messages": false,
        "supports_guest_queries": false,
        "supports_inline_queries": false,
        "needs_inline_query_location": false,
        "can_connect_to_business": false,
        "has_main_web_app": false,
        "has_topics_enabled": false,
        "allows_users_to_create_topics": false,
        "has_topic_sidebar": false,
        "can_manage_bots": false,
        "supports_join_request_queries": false
    }))
    .expect("valid bot info fixture")
}

/// Build a deterministic Telegram [`Chat`] fixture.
pub fn chat(id: i64, kind: impl Into<String>) -> Chat {
    from_value(json!({
        "id": id,
        "type": kind.into(),
        "title": format!("Chat{id}")
    }))
    .expect("valid chat fixture")
}

/// A 640×480 photo size with an identifier chosen by the test.
pub fn photo_size(file_id: impl Into<String>) -> PhotoSize {
    let file_id = file_id.into();
    PhotoSize {
        file_unique_id: format!("{file_id}_unique"),
        file_id,
        width: 640,
        height: 480,
        file_size: Some(12_345),
    }
}

/// A one-minute video.
pub fn video() -> Video {
    from_value(json!({
        "file_id": "test_video", "file_unique_id": "test_video_unique",
        "width": 1280, "height": 720, "duration": 60, "mime_type": "video/mp4"
    }))
    .expect("valid video fixture")
}

/// A thirty-second audio file.
pub fn audio() -> Audio {
    from_value(json!({
        "file_id": "test_audio", "file_unique_id": "test_audio_unique",
        "duration": 30, "mime_type": "audio/mpeg"
    }))
    .expect("valid audio fixture")
}

/// A five-second voice note.
pub fn voice() -> Voice {
    from_value(json!({
        "file_id": "test_voice", "file_unique_id": "test_voice_unique",
        "duration": 5, "mime_type": "audio/ogg"
    }))
    .expect("valid voice fixture")
}

#[cfg(test)]
mod tests {
    use relega_telegram_types::model::MaybeInaccessibleMessage;

    use super::*;

    #[test]
    fn command_entity_stops_before_payload_and_uses_utf16() {
        let f = Factory::default();
        let event = f.text(12, "/media@Demo_Bot\nSummer 🌊");
        let msg = event.message.expect("message");
        assert_eq!(msg.text.as_deref(), Some("/media@Demo_Bot\nSummer 🌊"));
        assert_eq!(msg.message_id, 12);
        assert_eq!(msg.date, 1_640_995_200);
        assert_eq!(msg.chat.id, 123_456_789);
        assert_eq!(msg.from.expect("sender").id, 987_654_321);
        let entities = msg.entities.expect("command");
        assert_eq!(entities[0].kind, "bot_command");
        assert_eq!((entities[0].offset, entities[0].length), (0, 15));
        let entity = f.message(13, "/🌊 payload").entities.expect("UTF-16 test");
        assert_eq!(entity[0].length, 3);
        for plain in ["", "/", " /start", "a /start"] {
            assert!(f.message(14, plain).entities.is_none());
        }
    }

    #[test]
    fn raw_message_keeps_its_identity() {
        let f = Factory {
            chat_type: "group".into(),
            chat_id: -7,
            user_id: 42,
            date: 99,
        };
        let mut msg = f.message(1, "custom");
        msg.message_thread_id = Some(78);
        let event = update(17, msg.clone());
        assert_eq!(event.update_id, 17);
        assert_eq!(event.message.as_deref(), Some(&msg));
        assert_eq!(msg.chat.kind, "group");
        assert_eq!(
            (msg.chat.id, msg.date, msg.from.expect("sender").id),
            (-7, 99, 42)
        );
    }

    #[test]
    fn media_preserve_custom_payloads_without_text() {
        let f = Factory::default();
        let photos = vec![photo_size("thumb"), photo_size("large")];
        let msg = f.photo(1, photos.clone()).message.expect("photo message");
        assert!(msg.text.is_none() && msg.entities.is_none());
        assert_eq!(msg.photo, Some(photos));
        let mut clip = video();
        clip.duration = 2;
        assert_eq!(
            f.video(2, clip.clone())
                .message
                .expect("video")
                .video
                .as_deref(),
            Some(&clip)
        );
        assert_eq!(
            f.audio(3, audio()).message.expect("audio").audio.as_deref(),
            Some(&audio())
        );
        assert_eq!(
            f.voice(4, voice()).message.expect("voice").voice.as_deref(),
            Some(&voice())
        );
    }

    #[test]
    fn queries_do_not_also_trigger_message_handlers() {
        let f = Factory {
            chat_id: -7,
            user_id: 42,
            ..Factory::default()
        };
        let event = f.callback(19, "confirm:yes");
        assert!(event.message.is_none());
        let callback = event.callback_query.expect("callback");
        assert_eq!(callback.data.as_deref(), Some("confirm:yes"));
        assert_eq!(callback.from.id, 42);
        let Some(MaybeInaccessibleMessage::Message(source)) = callback.message.as_deref() else {
            panic!("expected an accessible message")
        };
        assert_eq!(source.chat.id, -7);
        let inline = f.inline_query(20, "Rust");
        assert!(inline.message.is_none() && inline.callback_query.is_none());
        let query = inline.inline_query.expect("query");
        assert_eq!(query.from.id, 42);
        assert_eq!(query.query, "Rust");
    }
}
