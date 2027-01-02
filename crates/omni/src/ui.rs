//! Portable rich text, interactive screens, forms, and per-channel override options that
//! compile cleanly to Telegram, Discord (Components V2 / Modals V2), and Web JSON.

use std::collections::BTreeMap;
use std::fmt::Write as _;

#[cfg(feature = "discord")]
use relega_discord_types::components::{
    ActionRowChild, ContainerChild, MessageComponent, ModalComponent, ModalLabelChild, action_row,
    button, container, link_button, modal, modal_label, modal_text_input, text_display,
};
#[cfg(feature = "discord")]
use relega_discord_types::models::{
    ButtonStyleTypes, CreateInteractionResponseBodyUnion, MessageComponentTypes,
    ModalInteractionCallbackRequest, StringSelectComponentForModalRequest,
    StringSelectOptionForRequest, TextInputStyleTypes,
};
use relega_storage::{FileIdCacheKey, MediaCacheKey};
#[cfg(feature = "telegram")]
use relega_telegram_types::model::{InlineKeyboardButton, InlineKeyboardMarkup};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::adapter::{ChannelCapabilities, adapt_screen_to_capabilities};
use crate::channel::ChannelId;

/// Per-channel presentation overrides for Telegram replies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramOptions {
    /// Deliver message silently without notification sound.
    pub disable_notification: bool,
    /// Prevent forwarding/saving message content.
    pub protect_content: bool,
    /// Optional forum topic / thread ID.
    pub message_thread_id: Option<i64>,
    /// Optional target Telegram `message_id` to reply to (`reply_parameters`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<i64>,
    /// Disable URL link preview expansion.
    pub disable_web_page_preview: bool,
}

/// Per-channel presentation overrides for Discord replies.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordOptions {
    /// Send reply visible only to the invoking user (`MessageFlags::EPHEMERAL`).
    pub ephemeral: bool,
    /// Suppress link embeds (`MessageFlags::SUPPRESS_EMBEDS`).
    pub suppress_embeds: bool,
    /// Render screens using Discord Components V2 containers (`IS_COMPONENTS_V2`).
    pub use_components_v2: bool,
    /// Optional accent color for Components V2 `Container` (`0xRRGGBB`).
    pub accent_color: Option<u32>,
}

/// Per-channel presentation overrides for Web UI frames.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebOptions {
    /// Render as a transient toast notification instead of appending to chat history.
    pub toast: bool,
    /// Optional frontend event channel/tag (e.g. `"notification"`, `"wizard"`).
    pub event_tag: Option<String>,
}

/// Extension trait implemented by channel-specific option types (such as `SlackOptions`,
/// `WhatsAppOptions`, or `MatrixOptions`) stored inside [`ChannelOptions::extensions`].
pub trait ChannelOptionExt: Serialize + DeserializeOwned + Default {
    /// Canonical [`ChannelId`] owning this options extension.
    fn channel_id() -> ChannelId;
}

/// Extra per-channel settings attached to any portable [`OmniScreen`] or [`crate::OmniReply`].
///
/// Write business logic once while keeping full fine-grained control over Telegram, Discord,
/// Web, Slack, `WhatsApp`, Matrix, and custom channel behavior.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelOptions {
    /// Telegram-specific delivery flags.
    pub telegram: TelegramOptions,
    /// Discord-specific delivery flags.
    pub discord: DiscordOptions,
    /// Web-specific rendering flags.
    pub web: WebOptions,
    /// Open extension map storing typed per-channel option bags for add-on adapters
    /// (Slack, `WhatsApp`, Matrix, custom channels).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub extensions: BTreeMap<ChannelId, Value>,
}

impl ChannelOptions {
    /// Create default channel options (Components V2 enabled for Discord screens).
    #[must_use]
    pub fn new() -> Self {
        Self {
            discord: DiscordOptions {
                use_components_v2: true,
                ..DiscordOptions::default()
            },
            ..Self::default()
        }
    }

    /// Configure Telegram-specific overrides.
    #[must_use]
    pub fn with_telegram(mut self, f: impl FnOnce(&mut TelegramOptions)) -> Self {
        f(&mut self.telegram);
        self
    }

    /// Configure Discord-specific overrides.
    #[must_use]
    pub fn with_discord(mut self, f: impl FnOnce(&mut DiscordOptions)) -> Self {
        f(&mut self.discord);
        self
    }

    /// Configure Web-specific overrides.
    #[must_use]
    pub fn with_web(mut self, f: impl FnOnce(&mut WebOptions)) -> Self {
        f(&mut self.web);
        self
    }

    /// Mutate or insert a typed channel extension bag `T: ChannelOptionExt`.
    #[must_use]
    pub fn with_ext<T: ChannelOptionExt>(mut self, f: impl FnOnce(&mut T)) -> Self {
        let mut val = self.ext::<T>();
        f(&mut val);
        if let Ok(encoded) = serde_json::to_value(&val) {
            self.extensions.insert(T::channel_id(), encoded);
        }
        self
    }

    /// Store a typed channel extension bag `T: ChannelOptionExt`.
    pub fn set_ext<T: ChannelOptionExt>(&mut self, value: &T) -> Result<(), serde_json::Error> {
        let encoded = serde_json::to_value(value)?;
        self.extensions.insert(T::channel_id(), encoded);
        Ok(())
    }

    /// Read a typed channel extension bag `T: ChannelOptionExt`, returning `T::default()` if absent
    /// or incompatible.
    #[must_use]
    pub fn ext<T: ChannelOptionExt>(&self) -> T {
        self.extensions
            .get(&T::channel_id())
            .and_then(|raw| serde_json::from_value::<T>(raw.clone()).ok())
            .unwrap_or_default()
    }

    /// Borrow the raw JSON extension value for `channel`, if present.
    #[must_use]
    pub fn raw_ext(&self, channel: &ChannelId) -> Option<&Value> {
        self.extensions.get(channel)
    }
}

/// One formatted span inside an [`OmniRichText`] document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OmniTextSpan {
    /// Escaped plain text.
    Plain {
        /// Literal text.
        text: String,
    },
    /// Bold emphasis.
    Bold {
        /// Text content.
        text: String,
    },
    /// Italic emphasis.
    Italic {
        /// Text content.
        text: String,
    },
    /// Inline monospace code.
    Code {
        /// Code text.
        text: String,
    },
    /// Fenced code block.
    CodeBlock {
        /// Optional language tag (e.g. `"rust"`).
        lang: Option<String>,
        /// Block source.
        code: String,
    },
    /// Hyperlink with visible label.
    Link {
        /// Visible anchor text.
        label: String,
        /// Target URL.
        url: String,
    },
    /// Line break.
    Newline,
}

/// Portable formatted text AST compiling cleanly to Telegram HTML, Discord Markdown, Web HTML,
/// and plain text with automatic per-platform escaping.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniRichText {
    /// Ordered text spans.
    pub spans: Vec<OmniTextSpan>,
}

impl OmniRichText {
    /// Start an empty rich text builder.
    #[must_use]
    pub const fn new() -> Self {
        Self { spans: Vec::new() }
    }

    /// Create rich text containing a single plain-text span.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            spans: vec![OmniTextSpan::Plain { text: text.into() }],
        }
    }

    /// Append plain text.
    #[must_use]
    pub fn push_plain(mut self, text: impl Into<String>) -> Self {
        self.spans.push(OmniTextSpan::Plain { text: text.into() });
        self
    }

    /// Append bold text.
    #[must_use]
    pub fn push_bold(mut self, text: impl Into<String>) -> Self {
        self.spans.push(OmniTextSpan::Bold { text: text.into() });
        self
    }

    /// Append italic text.
    #[must_use]
    pub fn push_italic(mut self, text: impl Into<String>) -> Self {
        self.spans.push(OmniTextSpan::Italic { text: text.into() });
        self
    }

    /// Append inline monospace code.
    #[must_use]
    pub fn push_code(mut self, text: impl Into<String>) -> Self {
        self.spans.push(OmniTextSpan::Code { text: text.into() });
        self
    }

    /// Append a hyperlink.
    #[must_use]
    pub fn push_link(mut self, label: impl Into<String>, url: impl Into<String>) -> Self {
        self.spans.push(OmniTextSpan::Link {
            label: label.into(),
            url: url.into(),
        });
        self
    }

    /// Append a line break.
    #[must_use]
    pub fn push_newline(mut self) -> Self {
        self.spans.push(OmniTextSpan::Newline);
        self
    }

    /// Render as Telegram `ParseMode::Html` with strict HTML entity escaping.
    #[must_use]
    pub fn to_telegram_html(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            match span {
                OmniTextSpan::Plain { text } => out.push_str(&escape_html(text)),
                OmniTextSpan::Bold { text } => {
                    let _ = write!(out, "<b>{}</b>", escape_html(text));
                }
                OmniTextSpan::Italic { text } => {
                    let _ = write!(out, "<i>{}</i>", escape_html(text));
                }
                OmniTextSpan::Code { text } => {
                    let _ = write!(out, "<code>{}</code>", escape_html(text));
                }
                OmniTextSpan::CodeBlock { lang, code } => {
                    if let Some(l) = lang {
                        let _ = write!(
                            out,
                            "<pre><code class=\"language-{}\">{}</code></pre>",
                            escape_html(l),
                            escape_html(code)
                        );
                    } else {
                        let _ = write!(out, "<pre>{}</pre>", escape_html(code));
                    }
                }
                OmniTextSpan::Link { label, url } => {
                    let _ = write!(
                        out,
                        "<a href=\"{}\">{}</a>",
                        escape_html(url),
                        escape_html(label)
                    );
                }
                OmniTextSpan::Newline => out.push('\n'),
            }
        }
        out
    }

    /// Render as Discord Markdown with automatic escaping.
    #[must_use]
    pub fn to_discord_markdown(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            match span {
                OmniTextSpan::Plain { text } => out.push_str(&escape_discord_md(text)),
                OmniTextSpan::Bold { text } => {
                    let _ = write!(out, "**{}**", escape_discord_md(text));
                }
                OmniTextSpan::Italic { text } => {
                    let _ = write!(out, "*{}*", escape_discord_md(text));
                }
                OmniTextSpan::Code { text } => {
                    let _ = write!(out, "`{}`", text.replace('`', "'"));
                }
                OmniTextSpan::CodeBlock { lang, code } => {
                    let _ = write!(
                        out,
                        "```{}\n{}\n```",
                        lang.as_deref().unwrap_or(""),
                        code.replace("```", "` ` `")
                    );
                }
                OmniTextSpan::Link { label, url } => {
                    let _ = write!(out, "[{}](<{}>)", escape_discord_md(label), url);
                }
                OmniTextSpan::Newline => out.push('\n'),
            }
        }
        out
    }

    /// Render as plain unformatted text.
    #[must_use]
    pub fn to_plain_text(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            match span {
                OmniTextSpan::Plain { text }
                | OmniTextSpan::Bold { text }
                | OmniTextSpan::Italic { text }
                | OmniTextSpan::Code { text } => out.push_str(text),
                OmniTextSpan::CodeBlock { code, .. } => out.push_str(code),
                OmniTextSpan::Link { label, url } => {
                    let _ = write!(out, "{label} ({url})");
                }
                OmniTextSpan::Newline => out.push('\n'),
            }
        }
        out
    }
}

/// Visual button emphasis shared across Discord button styles and Web UI components.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OmniButtonStyle {
    /// Primary call-to-action.
    #[default]
    Primary,
    /// Secondary neutral action.
    Secondary,
    /// Confirm / approve action.
    Success,
    /// Destructive / cancel action.
    Danger,
}

/// Interactive button inside an [`OmniScreen`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniButton {
    /// Wire action identifier (`<= 64` bytes to stay portable across Telegram & Discord).
    pub action_id: String,
    /// Visible button label.
    pub label: String,
    /// Visual style hint.
    pub style: OmniButtonStyle,
    /// Optional external URL (renders as a link button instead of a callback action).
    pub url: Option<String>,
}

impl OmniButton {
    /// Construct a primary callback action button.
    #[must_use]
    pub fn primary(action_id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            action_id: action_id.into(),
            label: label.into(),
            style: OmniButtonStyle::Primary,
            url: None,
        }
    }

    /// Construct a styled callback action button.
    #[must_use]
    pub fn styled(
        style: OmniButtonStyle,
        action_id: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            action_id: action_id.into(),
            label: label.into(),
            style,
            url: None,
        }
    }

    /// Construct an external URL link button.
    #[must_use]
    pub fn link(url: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            action_id: String::new(),
            label: label.into(),
            style: OmniButtonStyle::Secondary,
            url: Some(url.into()),
        }
    }
}

/// Portable interactive screen rendering to Telegram `InlineKeyboardMarkup`, Discord Components V2
/// `Container`, and Web JSON frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniScreen {
    /// Screen heading / title.
    pub title: String,
    /// Rich formatted body.
    pub body: OmniRichText,
    /// Button rows.
    pub rows: Vec<Vec<OmniButton>>,
    /// Per-channel extra presentation settings.
    pub options: ChannelOptions,
    /// Prefer editing the originating interactive message in place when possible.
    #[serde(default = "default_true")]
    pub edit_in_place: bool,
}

const fn default_true() -> bool {
    true
}

impl OmniScreen {
    /// Create a portable screen with default channel options.
    #[must_use]
    pub fn new(title: impl Into<String>, body: OmniRichText) -> Self {
        Self {
            title: title.into(),
            body,
            rows: Vec::new(),
            options: ChannelOptions::new(),
            edit_in_place: true,
        }
    }

    /// Append a row of buttons.
    #[must_use]
    pub fn row(mut self, buttons: Vec<OmniButton>) -> Self {
        if !buttons.is_empty() {
            self.rows.push(buttons);
        }
        self
    }

    /// Attach per-channel options.
    #[must_use]
    pub fn with_options(mut self, options: ChannelOptions) -> Self {
        self.options = options;
        self
    }

    /// Request sending a fresh message instead of editing in place.
    #[must_use]
    pub const fn send_new(mut self) -> Self {
        self.edit_in_place = false;
        self
    }

    /// Adapt this screen to target [`ChannelCapabilities`], degrading excess or unsupported
    /// buttons into numbered text hints and clipping text to `max_message_chars`.
    #[must_use]
    pub fn adapt_to_capabilities(&self, caps: &ChannelCapabilities) -> Self {
        adapt_screen_to_capabilities(self, caps)
    }

    /// Render this screen into Telegram HTML text + [`InlineKeyboardMarkup`].
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn render_telegram(&self) -> (String, InlineKeyboardMarkup) {
        let text = format!(
            "<b>{}</b>\n\n{}",
            escape_html(&self.title),
            self.body.to_telegram_html()
        );
        let inline_keyboard: Vec<Vec<InlineKeyboardButton>> = self
            .rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|b| {
                        let mut btn = InlineKeyboardButton::new(b.label.clone());
                        if let Some(url) = &b.url {
                            btn.url = Some(url.clone());
                        } else {
                            btn.callback_data = Some(b.action_id.clone());
                        }
                        btn
                    })
                    .collect()
            })
            .collect();
        (text, InlineKeyboardMarkup::new(inline_keyboard))
    }

    /// Render this screen into a Discord Components V2 `Container` tree (`IS_COMPONENTS_V2`).
    #[cfg(feature = "discord")]
    #[must_use]
    pub fn render_discord_v2(&self) -> Vec<MessageComponent> {
        let mut children = vec![ContainerChild::TextDisplay(text_display(format!(
            "### {}\n{}",
            escape_discord_md(&self.title),
            self.body.to_discord_markdown()
        )))];

        for row in &self.rows {
            let btns: Vec<ActionRowChild> = row
                .iter()
                .take(5)
                .map(|b| {
                    if let Some(url) = &b.url {
                        ActionRowChild::Button(link_button(url.clone(), b.label.clone()))
                    } else {
                        let style = match b.style {
                            OmniButtonStyle::Primary => ButtonStyleTypes::Primary,
                            OmniButtonStyle::Secondary => ButtonStyleTypes::Secondary,
                            OmniButtonStyle::Success => ButtonStyleTypes::Success,
                            OmniButtonStyle::Danger => ButtonStyleTypes::Danger,
                        };
                        ActionRowChild::Button(button(style, b.action_id.clone(), b.label.clone()))
                    }
                })
                .collect();
            if !btns.is_empty() {
                children.push(ContainerChild::ActionRow(action_row(btns)));
            }
        }
        let accent = self
            .options
            .discord
            .accent_color
            .map_or(Some(0x58_65F2), |c| Some(i64::from(c)));
        vec![MessageComponent::Container(container(children, accent))]
    }

    /// Render this screen into a structured JSON frame for Web / WebSocket clients.
    #[must_use]
    pub fn render_web_json(&self) -> Value {
        json!({
            "kind": "screen",
            "title": self.title,
            "html": self.body.to_telegram_html(),
            "plain": self.body.to_plain_text(),
            "rows": self.rows,
            "edit_in_place": self.edit_in_place,
            "accent_color": self.options.discord.accent_color,
            "web": self.options.web,
        })
    }
}

/// One selectable option for a [`OmniFormFieldKind::Select`] form field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniSelectOption {
    /// Machine wire value submitted in `FormSubmit::values`.
    pub value: String,
    /// Human-visible option label.
    pub label: String,
}

impl OmniSelectOption {
    /// Construct a select option with `value` and visible `label`.
    #[must_use]
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
        }
    }
}

/// Input control type of one [`OmniFormField`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OmniFormFieldKind {
    /// Single-line text input.
    #[default]
    ShortText,
    /// Multi-line paragraph textarea.
    MultilineText,
    /// Single-choice dropdown / inline option list (Discord Modals V2 `StringSelect`, Web `<select>`, TG buttons).
    Select {
        /// Selectable choices.
        options: Vec<OmniSelectOption>,
    },
}

/// One field in a portable [`OmniForm`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniFormField {
    /// Machine field identifier.
    pub id: String,
    /// Human-visible label.
    pub label: String,
    /// Optional placeholder hint.
    pub placeholder: Option<String>,
    /// Whether the field is required.
    pub required: bool,
    /// Whether to render as a multiline paragraph textarea.
    pub multiline: bool,
    /// Control widget kind (`ShortText`, `MultilineText`, or `Select`).
    #[serde(default)]
    pub kind: OmniFormFieldKind,
}

/// Portable input form compiling to Discord Modals V2 (`TextInput` + `StringSelect`),
/// Telegram automatic step-by-step prompts, and Web JSON form schemas.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniForm {
    /// Form identifier echoed on submission.
    pub id: String,
    /// Form modal / dialog title.
    pub title: String,
    /// Ordered input fields (up to 5 for Discord modal compatibility).
    pub fields: Vec<OmniFormField>,
}

impl OmniForm {
    /// Create an empty portable form.
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            fields: Vec::new(),
        }
    }

    /// Append a text field.
    #[must_use]
    pub fn field(
        mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        required: bool,
        multiline: bool,
    ) -> Self {
        let kind = if multiline {
            OmniFormFieldKind::MultilineText
        } else {
            OmniFormFieldKind::ShortText
        };
        self.fields.push(OmniFormField {
            id: id.into(),
            label: label.into(),
            placeholder: None,
            required,
            multiline,
            kind,
        });
        self
    }

    /// Append a single-choice select field (renders as Discord Modals V2 `StringSelect`, Web `<select>`,
    /// and Telegram inline option buttons).
    #[must_use]
    pub fn select_field(
        mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        required: bool,
        options: Vec<OmniSelectOption>,
    ) -> Self {
        self.fields.push(OmniFormField {
            id: id.into(),
            label: label.into(),
            placeholder: None,
            required,
            multiline: false,
            kind: OmniFormFieldKind::Select { options },
        });
        self
    }

    /// Render as a raw Discord Modals V2 [`ModalInteractionCallbackRequest`].
    #[cfg(feature = "discord")]
    #[must_use]
    pub fn render_discord_modal_request(&self) -> ModalInteractionCallbackRequest {
        let children: Vec<ModalComponent> = self
            .fields
            .iter()
            .take(5)
            .map(|f| {
                let child = match &f.kind {
                    OmniFormFieldKind::Select { options } => {
                        let select_opts: Vec<StringSelectOptionForRequest> = options
                            .iter()
                            .take(25)
                            .map(|opt| StringSelectOptionForRequest {
                                default: None,
                                description: None,
                                emoji: None,
                                label: opt.label.clone(),
                                value: opt.value.clone(),
                            })
                            .collect();
                        ModalLabelChild::StringSelect(StringSelectComponentForModalRequest {
                            custom_id: f.id.clone(),
                            disabled: None,
                            id: None,
                            max_values: Some(1),
                            min_values: Some(i64::from(f.required)),
                            options: select_opts,
                            placeholder: f.placeholder.clone(),
                            required: Some(f.required),
                            r#type: MessageComponentTypes::StringSelect,
                        })
                    }
                    OmniFormFieldKind::ShortText | OmniFormFieldKind::MultilineText => {
                        let style =
                            if f.multiline || matches!(f.kind, OmniFormFieldKind::MultilineText) {
                                TextInputStyleTypes::Paragraph
                            } else {
                                TextInputStyleTypes::Short
                            };
                        let mut input = modal_text_input(f.id.clone(), style, f.required);
                        input.placeholder.clone_from(&f.placeholder);
                        ModalLabelChild::TextInput(input)
                    }
                };
                ModalComponent::Label(modal_label(f.label.clone(), None, child))
            })
            .collect();
        modal(self.id.clone(), self.title.clone(), children)
    }

    /// Render as a Discord Modals V2 (`type: 9`, `Label` + `TextInput`/`StringSelect`) callback union.
    #[cfg(feature = "discord")]
    #[must_use]
    pub fn render_discord_modal(&self) -> CreateInteractionResponseBodyUnion {
        CreateInteractionResponseBodyUnion::ModalInteractionCallback(
            self.render_discord_modal_request(),
        )
    }

    /// Render the `index`-th prompt for a linear Telegram text dialog fallback.
    #[must_use]
    pub fn render_telegram_prompt(&self, index: usize) -> Option<String> {
        let f = self.fields.get(index)?;
        let req = if f.required { "" } else { " (optional)" };
        Some(format!(
            "<b>{}</b> ({}/{}): Please enter {}{req}:",
            escape_html(&self.title),
            index + 1,
            self.fields.len(),
            escape_html(&f.label)
        ))
    }

    /// Render as a Web JSON form schema.
    #[must_use]
    pub fn render_web_json(&self) -> Value {
        json!({
            "kind": "form",
            "id": self.id,
            "title": self.title,
            "fields": self.fields,
        })
    }
}

/// Media category carried by [`OmniAttachment`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OmniAttachmentKind {
    /// Raster photo / image.
    Photo,
    /// Arbitrary file / document.
    Document,
    /// Voice note (OGG Opus / PTT).
    Voice,
    /// Music / audio track.
    Audio,
    /// Video clip.
    Video,
}

/// Source payload for an [`OmniAttachment`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum OmniMediaSource {
    /// Raw bytes uploaded directly (hashed automatically or keyed by `cache_key` in [`relega_storage::FileIdCache`]).
    Bytes {
        /// Raw media bytes.
        data: Vec<u8>,
        /// Filename presented to the target channel.
        filename: String,
        /// Optional MIME content type (e.g. `"image/png"`, `"audio/ogg"`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mime_type: Option<String>,
        /// Optional logical cache key override (defaults to SHA-256 of `data`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_key: Option<String>,
    },
    /// Public HTTP(S) URL.
    Url {
        /// Remote media URL.
        url: String,
        /// Optional logical cache key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cache_key: Option<String>,
    },
    /// Channel-native `file_id` (e.g. Telegram `file_id`, Slack private file ID, or Discord attachment reference).
    ChannelFileId {
        /// Channel that issued `file_id`.
        channel: ChannelId,
        /// Native remote file identifier.
        file_id: String,
    },
}

/// Portable media attachment for inbound [`crate::OmniEvent::Media`] and outbound [`crate::OmniReply::Attachment`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniAttachment {
    /// Media category (`Photo`, `Document`, `Voice`, `Audio`, `Video`).
    pub kind: OmniAttachmentKind,
    /// Underlying bytes, URL, or channel `file_id`.
    pub source: OmniMediaSource,
    /// Optional caption accompanying the media.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

impl OmniAttachment {
    /// Create a photo attachment from raw bytes.
    #[must_use]
    pub fn photo_bytes(filename: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            kind: OmniAttachmentKind::Photo,
            source: OmniMediaSource::Bytes {
                data,
                filename: filename.into(),
                mime_type: Some(String::from("image/png")),
                cache_key: None,
            },
            caption: None,
        }
    }

    /// Create a document attachment from raw bytes.
    #[must_use]
    pub fn document_bytes(
        filename: impl Into<String>,
        data: Vec<u8>,
        mime_type: Option<String>,
    ) -> Self {
        Self {
            kind: OmniAttachmentKind::Document,
            source: OmniMediaSource::Bytes {
                data,
                filename: filename.into(),
                mime_type,
                cache_key: None,
            },
            caption: None,
        }
    }

    /// Create a voice/audio attachment from raw bytes.
    #[must_use]
    pub fn voice_bytes(filename: impl Into<String>, data: Vec<u8>) -> Self {
        Self {
            kind: OmniAttachmentKind::Voice,
            source: OmniMediaSource::Bytes {
                data,
                filename: filename.into(),
                mime_type: Some(String::from("audio/ogg")),
                cache_key: None,
            },
            caption: None,
        }
    }

    /// Create an attachment pointing to a remote URL.
    #[must_use]
    pub fn from_url(kind: OmniAttachmentKind, url: impl Into<String>) -> Self {
        Self {
            kind,
            source: OmniMediaSource::Url {
                url: url.into(),
                cache_key: None,
            },
            caption: None,
        }
    }

    /// Attach a caption to this media item.
    #[must_use]
    pub fn with_caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// Compute the [`FileIdCacheKey`] for caching this attachment on `(channel, bot_id)`.
    #[must_use]
    pub fn cache_key(&self, channel: &ChannelId, bot_id: &str) -> Option<FileIdCacheKey> {
        let media = match &self.source {
            OmniMediaSource::Bytes {
                data, cache_key, ..
            } => cache_key.as_ref().map_or_else(
                || MediaCacheKey::from_bytes(data),
                |logical| MediaCacheKey::logical(logical.clone()),
            ),
            OmniMediaSource::Url { url, cache_key } => cache_key.as_ref().map_or_else(
                || MediaCacheKey::from_bytes(url.as_bytes()),
                |logical| MediaCacheKey::logical(logical.clone()),
            ),
            OmniMediaSource::ChannelFileId { .. } => return None,
        };
        Some(FileIdCacheKey::new(channel.as_str(), bot_id, media))
    }

    /// Render a metadata JSON summary safe for Web / WebSocket clients.
    #[must_use]
    pub fn render_web_json(&self) -> Value {
        let source_summary = match &self.source {
            OmniMediaSource::Bytes {
                data,
                filename,
                mime_type,
                ..
            } => json!({
                "source": "bytes",
                "filename": filename,
                "mime_type": mime_type,
                "size_bytes": data.len(),
            }),
            OmniMediaSource::Url { url, .. } => json!({
                "source": "url",
                "url": url,
            }),
            OmniMediaSource::ChannelFileId { channel, file_id } => json!({
                "source": "channel_file_id",
                "channel": channel.as_str(),
                "file_id": file_id,
            }),
        };
        json!({
            "kind": "attachment",
            "media_kind": self.kind,
            "caption": self.caption,
            "media": source_summary,
        })
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
    }
    out
}

fn escape_discord_md(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '*' | '_' | '~' | '`' | '|' | '>') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
