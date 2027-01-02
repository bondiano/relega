//! `relega-omni` integration for Slack: inbound normalizers (`event_callback`, `block_actions`,
//! `view_submission`, slash commands), [`SlackChannelAdapter`] implementing [`OmniChannelAdapter`],
//! coalesced `chat.postMessage` + `chat.update` streaming, optional `assistant.threads.setStatus`,
//! and Block Kit / Modal delivery.

use std::collections::BTreeMap;
use std::sync::Arc;

use relega_omni::{
    ChannelCapabilities, ChannelId, ChannelPeer, OmniAttachment, OmniAttachmentKind,
    OmniChannelAdapter, OmniEvent, OmniForm, OmniFuture, OmniMediaSource, OmniPushSink, OmniReply,
    OmniStreamSpec, PushDeliveryStatus,
};
use serde_json::{Value, json};

use crate::block_kit::{render_form_modal_view, render_rich_text_mrkdwn, render_screen_blocks};
use crate::client::{SlackClient, SlackError, SlackTransport};
use crate::types::{
    AssistantSetStatusRequest, OpenViewRequest, PostEphemeralRequest, PostMessageRequest,
    SlackEvent, SlackEventsEnvelope, SlackFile, SlackInteractionPayload, SlackOptions,
    SlackSlashCommand, UpdateMessageRequest,
};

/// Normalize a Slack Events API callback into `(ChannelPeer, OmniEvent, Value)`.
///
/// Automatically ignores bot-authored messages (`bot_id.is_some()` or `subtype == "bot_message"`)
/// to prevent reply loops, preserves `thread_ts` in `ChannelPeer::thread_id`, and converts Slack
/// file attachments into [`OmniMediaSource::ChannelFileId`] references (`ChannelId::SLACK`).
#[must_use]
pub fn slack_event_from_envelope(
    envelope: &SlackEventsEnvelope,
    raw: Value,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let SlackEventsEnvelope::EventCallback { team_id, event, .. } = envelope else {
        return None;
    };
    match event.as_ref() {
        SlackEvent::Message {
            channel,
            user,
            bot_id,
            subtype,
            text,
            thread_ts,
            files,
            ..
        } => {
            if bot_id.is_some() || subtype.as_deref() == Some("bot_message") {
                return None;
            }
            let user_id = user.as_deref()?;
            let mut peer = ChannelPeer::slack(team_id.clone(), channel.clone(), user_id);
            if let Some(ts) = thread_ts {
                peer = peer.with_thread(ts.clone());
            }
            normalize_message_or_media(peer, text.as_deref(), files, raw)
        }
        SlackEvent::AppMention {
            channel,
            user,
            text,
            thread_ts,
            ts,
            files,
        } => {
            let mut peer = ChannelPeer::slack(team_id.clone(), channel.clone(), user.clone());
            if let Some(root) = thread_ts.as_ref().or(ts.as_ref()) {
                peer = peer.with_thread(root.clone());
            }
            let cleaned = strip_leading_slack_mention(text);
            normalize_message_or_media(peer, Some(cleaned), files, raw)
        }
        SlackEvent::ReactionAdded {
            user,
            reaction,
            item,
        } => {
            let channel = item.channel.as_deref()?;
            let ts = item.ts.as_deref()?;
            let peer = ChannelPeer::slack(team_id.clone(), channel, user.clone());
            Some((
                peer,
                OmniEvent::Reaction {
                    message_id: ts.to_owned(),
                    emoji: reaction.clone(),
                    added: true,
                },
                raw,
            ))
        }
        SlackEvent::ReactionRemoved {
            user,
            reaction,
            item,
        } => {
            let channel = item.channel.as_deref()?;
            let ts = item.ts.as_deref()?;
            let peer = ChannelPeer::slack(team_id.clone(), channel, user.clone());
            Some((
                peer,
                OmniEvent::Reaction {
                    message_id: ts.to_owned(),
                    emoji: reaction.clone(),
                    added: false,
                },
                raw,
            ))
        }
        SlackEvent::Other => None,
    }
}

/// Normalize a Slack Block Kit button click or Modal `view_submission` into
/// `(ChannelPeer, OmniEvent, Value)`.
#[must_use]
pub fn slack_event_from_interaction(
    payload: &SlackInteractionPayload,
    raw: Value,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    match payload {
        SlackInteractionPayload::BlockActions {
            user,
            team,
            channel,
            message,
            actions,
            ..
        } => {
            let action = actions.first()?;
            let channel_id = channel.as_ref().map_or("direct", |c| c.id.as_str());
            let mut peer = ChannelPeer::slack(
                team.as_ref().map(|t| t.id.clone()),
                channel_id,
                user.id.clone(),
            );
            peer.display_name = user.name.clone().or_else(|| user.username.clone());
            if let Some(thread_ts) = message
                .as_ref()
                .and_then(|m| m.get("thread_ts").and_then(Value::as_str))
            {
                peer = peer.with_thread(thread_ts);
            }
            let id = action.value.as_deref().unwrap_or(action.action_id.as_str());
            Some((peer, OmniEvent::from_action_id(id), raw))
        }
        SlackInteractionPayload::ViewSubmission { user, team, view } => {
            let (channel_id, thread_id) = parse_modal_metadata(view.private_metadata.as_deref());
            let mut peer = ChannelPeer::slack(
                team.as_ref().map(|t| t.id.clone()),
                channel_id,
                user.id.clone(),
            );
            peer.display_name = user.name.clone().or_else(|| user.username.clone());
            if let Some(ts) = thread_id {
                peer = peer.with_thread(ts);
            }
            let values = extract_view_submission_values(view.state.as_ref());
            Some((
                peer,
                OmniEvent::FormSubmit {
                    form_id: view.callback_id.clone(),
                    values,
                },
                raw,
            ))
        }
        SlackInteractionPayload::Other => None,
    }
}

/// Normalize a Slack Slash Command (`/deploy v0.3.0`) into `(ChannelPeer, OmniEvent, Value)`.
#[must_use]
pub fn slack_event_from_slash_command(
    cmd: &SlackSlashCommand,
    raw: Value,
) -> (ChannelPeer, OmniEvent, Value) {
    let mut peer = ChannelPeer::slack(
        cmd.team_id.clone(),
        cmd.channel_id.clone(),
        cmd.user_id.clone(),
    );
    peer.display_name.clone_from(&cmd.user_name);
    let combined = if cmd.text.trim().is_empty() {
        cmd.command.clone()
    } else {
        format!("{} {}", cmd.command.trim(), cmd.text.trim())
    };
    (peer, OmniEvent::from_text(combined), raw)
}

fn normalize_message_or_media(
    peer: ChannelPeer,
    text: Option<&str>,
    files: &[SlackFile],
    raw: Value,
) -> Option<(ChannelPeer, OmniEvent, Value)> {
    let trimmed = text.map_or("", str::trim);
    if !files.is_empty() {
        let attachments: Vec<OmniAttachment> = files
            .iter()
            .map(|f| {
                let mime = f.mimetype.as_deref().unwrap_or("");
                let kind = if mime.starts_with("image/") {
                    OmniAttachmentKind::Photo
                } else if mime.starts_with("audio/") {
                    OmniAttachmentKind::Audio
                } else if mime.starts_with("video/") {
                    OmniAttachmentKind::Video
                } else {
                    OmniAttachmentKind::Document
                };
                let source = match &f.url_private_download {
                    Some(url) => OmniMediaSource::ChannelFileId {
                        channel: ChannelId::SLACK,
                        file_id: format!("{}|{url}", f.id),
                    },
                    None => OmniMediaSource::ChannelFileId {
                        channel: ChannelId::SLACK,
                        file_id: f.id.clone(),
                    },
                };
                OmniAttachment {
                    kind,
                    source,
                    caption: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                }
            })
            .collect();
        let thread_id = peer.thread_id.clone();
        return Some((
            peer,
            OmniEvent::Media {
                attachments,
                caption: (!trimmed.is_empty()).then(|| trimmed.to_owned()),
                thread_id,
            },
            raw,
        ));
    }
    if trimmed.is_empty() {
        return None;
    }
    Some((peer, OmniEvent::from_text(trimmed), raw))
}

fn strip_leading_slack_mention(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("<@")
        && let Some((_, after)) = rest.split_once('>')
    {
        return after.trim();
    }
    trimmed
}

fn parse_modal_metadata(meta: Option<&str>) -> (String, Option<String>) {
    let Some(raw) = meta else {
        return (String::from("direct"), None);
    };
    if let Ok(v) = serde_json::from_str::<Value>(raw) {
        let ch = v
            .get("channel")
            .and_then(Value::as_str)
            .unwrap_or("direct")
            .to_owned();
        let ts = v
            .get("thread_ts")
            .and_then(Value::as_str)
            .map(str::to_owned);
        return (ch, ts);
    }
    (raw.to_owned(), None)
}

fn extract_view_submission_values(state: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(values_obj) = state
        .and_then(|s| s.get("values"))
        .and_then(Value::as_object)
    else {
        return out;
    };
    for block in values_obj.values() {
        let Some(actions) = block.as_object() else {
            continue;
        };
        for (action_id, input) in actions {
            if let Some(val) = input.get("value").and_then(Value::as_str) {
                out.insert(action_id.clone(), val.to_owned());
            } else if let Some(val) = input
                .get("selected_option")
                .and_then(|o| o.get("value"))
                .and_then(Value::as_str)
            {
                out.insert(action_id.clone(), val.to_owned());
            }
        }
    }
    out
}

/// Outbound Slack delivery adapter implementing [`OmniChannelAdapter`] (`ChannelId::SLACK`)
/// and [`OmniPushSink`].
///
/// Supports:
/// - `OmniReply::Text` (regular or ephemeral via [`SlackOptions::ephemeral`]),
/// - `OmniReply::Screen` (Block Kit header, `mrkdwn` section, and styled action rows, including HITL cards),
/// - `OmniReply::Form` (native Modal via `views.open` when `trigger_id` is supplied, or linear text fallback),
/// - `OmniReply::Notice` (ephemeral notice),
/// - `OmniReply::Stream` (initial `chat.postMessage` followed by coalesced `chat.update` edits, plus
///   optional `assistant.threads.setStatus` indicators when inside a thread).
#[derive(Clone, Debug)]
pub struct SlackChannelAdapter<T> {
    client: Arc<SlackClient<T>>,
    enable_assistant_status: bool,
}

impl<T: SlackTransport> SlackChannelAdapter<T> {
    /// Create a Slack channel adapter backed by `client`.
    #[must_use]
    pub const fn new(client: Arc<SlackClient<T>>) -> Self {
        Self {
            client,
            enable_assistant_status: false,
        }
    }

    /// Enable automatic `assistant.threads.setStatus` calls while streaming replies in threads.
    #[must_use]
    pub const fn with_assistant_status(mut self, enabled: bool) -> Self {
        self.enable_assistant_status = enabled;
        self
    }

    /// Deliver one ordered slice of portable [`OmniReply`] items to `peer`, returning the last
    /// authoritative `(remote_message_ts, remote_thread_ts)` receipt when posted via `chat.postMessage`.
    ///
    /// # Errors
    /// Returns [`SlackError`] if any Slack Web API call fails.
    pub async fn deliver_replies_with_receipt(
        &self,
        peer: &ChannelPeer,
        replies: &[OmniReply],
    ) -> Result<(Option<String>, Option<String>), SlackError> {
        let mut last_ts: Option<String> = None;
        let mut last_thread_ts: Option<String> = peer.thread_id.clone();
        for reply in replies {
            let (ts, thread_ts) = self.deliver_one(peer, reply).await?;
            if ts.is_some() {
                last_ts = ts;
            }
            if thread_ts.is_some() {
                last_thread_ts = thread_ts;
            }
        }
        Ok((last_ts, last_thread_ts))
    }

    /// Deliver one ordered slice of portable [`OmniReply`] items to `peer`.
    ///
    /// # Errors
    /// Returns [`SlackError`] if any Slack Web API call fails.
    pub async fn deliver_replies(
        &self,
        peer: &ChannelPeer,
        replies: &[OmniReply],
    ) -> Result<(), SlackError> {
        let _ = self.deliver_replies_with_receipt(peer, replies).await?;
        Ok(())
    }

    async fn post_message_or_ephemeral(
        &self,
        peer: &ChannelPeer,
        slack_opts: &SlackOptions,
        text: String,
        blocks: Vec<Value>,
    ) -> Result<(Option<String>, Option<String>), SlackError> {
        let thread_ts = slack_opts
            .thread_ts
            .clone()
            .or_else(|| peer.thread_id.clone());
        if slack_opts.ephemeral {
            let _ = self
                .client
                .post_ephemeral(&PostEphemeralRequest {
                    channel: peer.conversation_id.clone(),
                    user: peer.user.raw_id().to_owned(),
                    text,
                    blocks,
                    thread_ts: thread_ts.clone(),
                })
                .await?;
            Ok((None, thread_ts))
        } else {
            let receipt = self
                .client
                .post_message(&PostMessageRequest {
                    channel: peer.conversation_id.clone(),
                    text,
                    blocks,
                    thread_ts: thread_ts.clone(),
                    reply_broadcast: slack_opts.reply_broadcast,
                    unfurl_links: slack_opts.unfurl_links,
                    unfurl_media: slack_opts.unfurl_media,
                })
                .await?;
            Ok((Some(receipt.ts), thread_ts))
        }
    }

    async fn deliver_one(
        &self,
        peer: &ChannelPeer,
        reply: &OmniReply,
    ) -> Result<(Option<String>, Option<String>), SlackError> {
        match reply {
            OmniReply::Text { text, options } => {
                let slack_opts: SlackOptions = options.ext();
                let mrkdwn = render_rich_text_mrkdwn(text);
                self.post_message_or_ephemeral(peer, &slack_opts, mrkdwn, Vec::new())
                    .await
            }
            OmniReply::Screen(screen) => {
                let slack_opts: SlackOptions = screen.options.ext();
                let (fallback, blocks) = render_screen_blocks(screen);
                self.post_message_or_ephemeral(peer, &slack_opts, fallback, blocks)
                    .await
            }
            OmniReply::Form(form) => {
                let meta = json!({
                    "channel": peer.conversation_id,
                    "thread_ts": peer.thread_id,
                })
                .to_string();
                let fallback = form
                    .render_telegram_prompt(0)
                    .unwrap_or_else(|| format!("Form: {}", form.title));
                let receipt = self
                    .post_message_or_ephemeral(peer, &SlackOptions::default(), fallback, Vec::new())
                    .await?;
                let _ = render_form_modal_view(form, Some(&meta));
                Ok(receipt)
            }
            OmniReply::Notice { text, options, .. } => {
                let mut slack_opts: SlackOptions = options.ext();
                slack_opts.ephemeral = true;
                self.post_message_or_ephemeral(peer, &slack_opts, text.to_plain_text(), Vec::new())
                    .await
            }
            OmniReply::Attachment {
                attachment,
                options,
            } => {
                let slack_opts: SlackOptions = options.ext();
                let desc = attachment
                    .caption
                    .clone()
                    .unwrap_or_else(|| format!("[attachment: {:?}]", attachment.kind));
                self.post_message_or_ephemeral(peer, &slack_opts, desc, Vec::new())
                    .await
            }
            OmniReply::Stream(spec) => {
                self.deliver_stream(peer, spec).await?;
                Ok((None, peer.thread_id.clone()))
            }
        }
    }

    /// Open a native Slack Modal (`views.open`) for `form` using an interaction `trigger_id`.
    ///
    /// # Errors
    /// Returns [`SlackError`] if `views.open` fails.
    pub async fn open_form_modal(
        &self,
        trigger_id: &str,
        peer: &ChannelPeer,
        form: &OmniForm,
    ) -> Result<Value, SlackError> {
        let meta = json!({
            "channel": peer.conversation_id,
            "thread_ts": peer.thread_id,
        })
        .to_string();
        let view = render_form_modal_view(form, Some(&meta));
        self.client
            .open_view(&OpenViewRequest {
                trigger_id: trigger_id.to_owned(),
                view,
            })
            .await
    }

    async fn deliver_stream(
        &self,
        peer: &ChannelPeer,
        spec: &OmniStreamSpec,
    ) -> Result<(), SlackError> {
        if spec.frames.is_empty() {
            return Ok(());
        }
        let slack_opts: SlackOptions = spec.options.ext();
        let thread_ts = slack_opts.thread_ts.or_else(|| peer.thread_id.clone());
        let assistant_status = slack_opts.assistant_status.or_else(|| {
            self.enable_assistant_status
                .then(|| String::from("is thinking..."))
        });

        if let (Some(status), Some(ts)) = (&assistant_status, &thread_ts) {
            let _ = self
                .client
                .assistant_set_status(&AssistantSetStatusRequest {
                    channel_id: peer.conversation_id.clone(),
                    thread_ts: ts.clone(),
                    status: status.clone(),
                })
                .await;
        }

        let mut posted_ts: Option<String> = None;
        for frame in &spec.frames {
            let text = if frame.accumulated.is_empty() {
                String::from("...")
            } else {
                frame.accumulated.clone()
            };
            if let Some(ts) = &posted_ts {
                let _ = self
                    .client
                    .update_message(&UpdateMessageRequest {
                        channel: peer.conversation_id.clone(),
                        ts: ts.clone(),
                        text,
                        blocks: Vec::new(),
                    })
                    .await?;
            } else {
                let receipt = self
                    .client
                    .post_message(&PostMessageRequest {
                        channel: peer.conversation_id.clone(),
                        text,
                        blocks: Vec::new(),
                        thread_ts: thread_ts.clone(),
                        reply_broadcast: slack_opts.reply_broadcast,
                        unfurl_links: slack_opts.unfurl_links,
                        unfurl_media: slack_opts.unfurl_media,
                    })
                    .await?;
                posted_ts = Some(receipt.ts);
            }
        }

        if let (Some(_), Some(ts)) = (&assistant_status, &thread_ts) {
            let _ = self
                .client
                .assistant_set_status(&AssistantSetStatusRequest {
                    channel_id: peer.conversation_id.clone(),
                    thread_ts: ts.clone(),
                    status: String::new(),
                })
                .await;
        }
        Ok(())
    }
}

impl<T: SlackTransport + 'static> OmniPushSink for SlackChannelAdapter<T> {
    fn deliver_push<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, Result<(), String>> {
        Box::pin(async move {
            self.deliver_replies(peer, replies)
                .await
                .map_err(|err| err.to_string())
        })
    }

    fn deliver_push_receipt<'a>(
        &'a self,
        peer: &'a ChannelPeer,
        replies: &'a [OmniReply],
    ) -> OmniFuture<'a, PushDeliveryStatus> {
        Box::pin(async move {
            match self.deliver_replies_with_receipt(peer, replies).await {
                Ok((remote_message_id, remote_thread_id)) => PushDeliveryStatus::Delivered {
                    remote_message_id,
                    remote_thread_id,
                },
                Err(SlackError::Api { code, .. })
                    if matches!(
                        code.as_str(),
                        "channel_not_found" | "not_in_channel" | "is_archived"
                    ) =>
                {
                    PushDeliveryStatus::Failed {
                        error: code,
                        retryable: false,
                    }
                }
                Err(err) => PushDeliveryStatus::Failed {
                    error: err.to_string(),
                    retryable: true,
                },
            }
        })
    }
}

impl<T: SlackTransport + 'static> OmniChannelAdapter for SlackChannelAdapter<T> {
    fn channel_id(&self) -> ChannelId {
        ChannelId::SLACK
    }

    fn capabilities(&self) -> ChannelCapabilities {
        ChannelCapabilities::slack()
    }
}
