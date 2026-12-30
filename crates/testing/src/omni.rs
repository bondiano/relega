//! Deterministic cross-channel conversation testing harness (`omni_conversation()`).
//!
//! Switch seamlessly between Telegram, Discord, and Web peers inside a single test script,
//! exercise `/link <code>` account linking, and verify both shared actor state and channel-native
//! renderings (Telegram HTML/InlineKeyboard, Discord Components V2/Modals V2, Web JSON).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use relega_omni::{
    ChannelPeer, OmniActor, OmniChannel, OmniEvent, OmniKey, OmniReply, OmniRuntime,
};
use relega_storage::KeyValueStore;

/// Recorded result of one simulated omni-channel turn.
#[derive(Clone, Debug)]
pub struct RecordedOmniTurn<St> {
    /// Channel where the turn originated.
    pub channel: OmniChannel,
    /// Human-readable step label (e.g. `"telegram:/start"`).
    pub label: String,
    /// Resolved canonical actor key (`PerChannel` or `LinkedAccount`).
    pub key: OmniKey,
    /// Actor state after the turn completed.
    pub state: St,
    /// Portable replies produced during the turn.
    pub replies: Vec<OmniReply>,
}

/// Offline cross-channel conversation harness driving an [`OmniRuntime`].
pub struct OmniConversation<A: OmniActor, S: KeyValueStore + Clone> {
    runtime: OmniRuntime<A, S>,
    active_peer: ChannelPeer,
    turns: Vec<RecordedOmniTurn<A::State>>,
}

/// Start a new [`OmniConversation`] defaulting to a Telegram peer `(chat=100, user=100)`.
#[must_use]
pub fn omni_conversation<A: OmniActor, S: KeyValueStore + Clone>(
    runtime: OmniRuntime<A, S>,
) -> OmniConversation<A, S> {
    OmniConversation {
        runtime,
        active_peer: ChannelPeer::telegram(100, 100),
        turns: Vec::new(),
    }
}

impl<A: OmniActor, S: KeyValueStore + Clone> OmniConversation<A, S> {
    /// Switch active user to a Telegram peer.
    pub fn as_telegram(&mut self, chat_id: i64, user_id: i64) -> &mut Self {
        self.active_peer = ChannelPeer::telegram(chat_id, user_id);
        self
    }

    /// Switch active user to a Discord peer.
    pub fn as_discord(
        &mut self,
        guild_id: Option<u64>,
        channel_id: u64,
        user_id: u64,
    ) -> &mut Self {
        self.active_peer = ChannelPeer::discord(guild_id, channel_id, user_id);
        self
    }

    /// Switch active user to a Web peer.
    pub fn as_web(&mut self, room_id: impl Into<String>, user_id: impl Into<String>) -> &mut Self {
        self.active_peer = ChannelPeer::web(room_id, user_id);
        self
    }

    /// Switch active user to a Slack peer.
    pub fn as_slack(
        &mut self,
        team_id: Option<String>,
        channel_id: impl Into<String>,
        user_id: impl Into<String>,
    ) -> &mut Self {
        self.active_peer = ChannelPeer::slack(team_id, channel_id, user_id);
        self
    }

    /// Switch active user to any custom [`ChannelPeer`].
    pub fn as_peer(&mut self, peer: ChannelPeer) -> &mut Self {
        self.active_peer = peer;
        self
    }

    /// Send a text message or `/command ...` from the currently active channel peer.
    pub async fn send(&mut self, text: impl Into<String>) -> &mut Self {
        let text = text.into();
        let label = format!("{}:{text}", self.active_peer.channel());
        self.dispatch(label, OmniEvent::from_text(text)).await
    }

    /// Click an interactive button (`callback_data` / `custom_id` / Web action).
    pub async fn click(&mut self, action_id: impl Into<String>) -> &mut Self {
        let action_id = action_id.into();
        let label = format!("{}:click:{action_id}", self.active_peer.channel());
        self.dispatch(label, OmniEvent::from_action_id(action_id))
            .await
    }

    /// Submit a form (`Discord Modals V2` / `Web form` / `Telegram sequential form`).
    pub async fn submit_form(
        &mut self,
        form_id: impl Into<String>,
        values: &[(&str, &str)],
    ) -> &mut Self {
        let form_id = form_id.into();
        let map: BTreeMap<String, String> = values
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let label = format!("{}:form:{form_id}", self.active_peer.channel());
        self.dispatch(
            label,
            OmniEvent::FormSubmit {
                form_id,
                values: map,
            },
        )
        .await
    }

    /// Extract the most recently issued `RLG-...` `/link` code from the last turn's replies.
    #[track_caller]
    #[must_use]
    pub fn extract_link_code(&self) -> String {
        let turn = self.last_turn();
        for reply in &turn.replies {
            if let OmniReply::Text { text, .. } = reply
                && let Some(code) = text
                    .to_plain_text()
                    .split_whitespace()
                    .find(|tok| tok.starts_with("RLG-"))
            {
                return code.to_owned();
            }
        }
        panic!(
            "no RLG-* link code found in turn `{}` replies: {:?}",
            turn.label, turn.replies
        );
    }

    /// Assert the last turn emitted a reply whose plain/rendered output contains `needle`.
    #[track_caller]
    pub fn expect_reply_contains(&self, needle: &str) -> &Self {
        let turn = self.last_turn();
        let matched = turn.replies.iter().any(|r| match r {
            OmniReply::Text { text, .. } | OmniReply::Notice { text, .. } => {
                text.to_plain_text().contains(needle)
            }
            OmniReply::Screen(s) => {
                s.title.contains(needle) || s.body.to_plain_text().contains(needle)
            }
            OmniReply::Form(f) => f.title.contains(needle) || f.id.contains(needle),
            OmniReply::Attachment { attachment, .. } => {
                attachment
                    .caption
                    .as_deref()
                    .is_some_and(|c| c.contains(needle))
                    || match &attachment.source {
                        relega_omni::OmniMediaSource::Bytes { filename, .. } => {
                            filename.contains(needle)
                        }
                        relega_omni::OmniMediaSource::Url { url, .. } => url.contains(needle),
                        relega_omni::OmniMediaSource::ChannelFileId { file_id, .. } => {
                            file_id.contains(needle)
                        }
                    }
            }
            OmniReply::Stream(spec) => spec.final_text().contains(needle),
        });
        assert!(
            matched,
            "turn `{}` did not contain `{needle}` in {:?}",
            turn.label, turn.replies
        );
        self
    }

    /// Assert the last turn resolved to a shared [`OmniKey::LinkedAccount`].
    #[track_caller]
    pub fn expect_linked(&self) -> &Self {
        let turn = self.last_turn();
        assert!(
            matches!(turn.key, OmniKey::LinkedAccount(_)),
            "expected LinkedAccount key on turn `{}`, got {:?}",
            turn.label,
            turn.key
        );
        self
    }

    /// Assert every reply screen in the last turn renders cleanly for Telegram, Discord V2, and Web.
    #[track_caller]
    pub fn expect_screen_renders_all_channels(&self) -> &Self {
        let turn = self.last_turn();
        let mut saw_screen = false;
        for reply in &turn.replies {
            if let OmniReply::Screen(screen) = reply {
                saw_screen = true;
                let (tg_html, _) = screen.render_telegram();
                assert!(!tg_html.is_empty());
                let dc_v2 = screen.render_discord_v2();
                assert!(!dc_v2.is_empty());
                assert_eq!(screen.render_web_json()["kind"], "screen");
            }
        }
        assert!(saw_screen, "turn `{}` emitted no OmniScreen", turn.label);
        self
    }

    /// Inspect the most recent recorded turn.
    #[track_caller]
    #[must_use]
    pub fn last_turn(&self) -> &RecordedOmniTurn<A::State> {
        self.turns
            .last()
            .expect("no omni turns recorded yet in OmniConversation")
    }

    /// Render a deterministic snapshot transcript of every cross-channel turn.
    #[must_use]
    pub fn transcript(&self) -> String {
        let mut out = String::new();
        for (idx, t) in self.turns.iter().enumerate() {
            let _ = writeln!(
                out,
                "[{}] {} (key={}) -> {} replies",
                idx + 1,
                t.label,
                t.key,
                t.replies.len()
            );
        }
        out
    }

    async fn dispatch(&mut self, label: String, event: OmniEvent) -> &mut Self {
        let channel = self.active_peer.channel();
        let res = self
            .runtime
            .dispatch(self.active_peer.clone(), event, None)
            .await
            .expect("omni dispatch");
        self.turns.push(RecordedOmniTurn {
            channel,
            label,
            key: res.key,
            state: res.state,
            replies: res.replies,
        });
        self
    }
}
