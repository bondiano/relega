//! Shared pure types, `RenderCtx`, `WidgetStore`, `DialogCtx`, and API client contract for `D4`/`D5`.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use relega_client::reply::apply_send_message_target;
use relega_client::requests::{
    AnswerCallbackQuery, DeleteMessage, EditMessageMedia, EditMessageReplyMarkup, EditMessageText,
    MessageOrBoolean, SendAnimation, SendDocument, SendMessage, SendPhoto, SendVideo,
};
use relega_client::{ApiErrorKind, ClientError, Execute, Outcome};
use relega_core::format::RichText;
use relega_core::scope::TurnScope;
use relega_core::translate::Translator;
use relega_core::update::UpdateView;
use relega_types::ChatId;
use relega_types::model::{MaybeInaccessibleMessage, Message, Update};
use relega_types::target::ChatTarget;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::dialog::typed::DialogEnv;
use crate::engine::{FlowBuildError, FlowFuture};
use crate::instance::canonical_session_key;
use crate::step::{DynStep, FlowStep};

/// Window identifier accepted by dialog builders, windows, navigation buttons, and actions.
///
/// Implemented for string slices (`&str`, `String`), [`DynStep`], and every typed
/// `#[derive(FlowStep)]` enum so string-based and strongly typed dialogs share one engine.
pub trait WindowId: Sized {
    /// Stable wire identifier for this window.
    fn window_wire_name(&self) -> &str;

    /// Consume this identifier into an owned wire name without extra allocation when already owned.
    fn into_window_wire_name(self) -> String {
        self.window_wire_name().to_owned()
    }
}

impl<T: FlowStep> WindowId for T {
    fn window_wire_name(&self) -> &str {
        (*self).wire_name()
    }
}

impl WindowId for &str {
    fn window_wire_name(&self) -> &str {
        self
    }
}

impl WindowId for String {
    fn window_wire_name(&self) -> &str {
        self.as_str()
    }

    fn into_window_wire_name(self) -> String {
        self
    }
}

impl WindowId for &String {
    fn window_wire_name(&self) -> &str {
        self.as_str()
    }
}

impl WindowId for DynStep {
    fn window_wire_name(&self) -> &str {
        self.as_str()
    }

    fn into_window_wire_name(self) -> String {
        self.0
    }
}

impl WindowId for &DynStep {
    fn window_wire_name(&self) -> &str {
        self.as_str()
    }
}

/// Visible output of a strictly pure window `render(&State, &Data, &RenderCtx)` (`D4`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderedWindow {
    /// Formatted message text (or media caption when [`Self::media`] is `Some`).
    pub text: RichText,
    /// Inline button rows appended before any attached widget rows.
    pub buttons: Vec<Vec<DialogButton>>,
    /// Optional media attachment (photo, video, animation, or document).
    pub media: Option<DialogMedia>,
}

impl RenderedWindow {
    /// Build a text-only rendered window with `buttons`.
    #[must_use]
    pub const fn new(text: RichText, buttons: Vec<Vec<DialogButton>>) -> Self {
        Self {
            text,
            buttons,
            media: None,
        }
    }

    /// Attach a [`DialogMedia`] payload (the window's `text` becomes the media caption).
    #[must_use]
    pub fn with_media(mut self, media: DialogMedia) -> Self {
        self.media = Some(media);
        self
    }
}

/// Media attachment supported by dialog windows (`AC-D4.2`: URL or Telegram `file_id`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogMedia {
    /// Photo sent via `sendPhoto` / edited via `editMessageMedia`.
    Photo {
        /// Telegram `file_id` or HTTP URL.
        media: String,
        /// Whether to apply a spoiler cover.
        has_spoiler: bool,
    },
    /// Video sent via `sendVideo` / edited via `editMessageMedia`.
    Video {
        /// Telegram `file_id` or HTTP URL.
        media: String,
        /// Whether to apply a spoiler cover.
        has_spoiler: bool,
    },
    /// Animation (GIF/MP4) sent via `sendAnimation` / edited via `editMessageMedia`.
    Animation {
        /// Telegram `file_id` or HTTP URL.
        media: String,
    },
    /// Document sent via `sendDocument` / edited via `editMessageMedia`.
    Document {
        /// Telegram `file_id` or HTTP URL.
        media: String,
    },
}

impl DialogMedia {
    /// Construct a photo media attachment without a spoiler cover.
    #[must_use]
    pub fn photo(media: impl Into<String>) -> Self {
        Self::Photo {
            media: media.into(),
            has_spoiler: false,
        }
    }

    /// Construct a photo media attachment with a spoiler cover.
    #[must_use]
    pub fn photo_spoiler(media: impl Into<String>) -> Self {
        Self::Photo {
            media: media.into(),
            has_spoiler: true,
        }
    }

    /// Construct a video media attachment without a spoiler cover.
    #[must_use]
    pub fn video(media: impl Into<String>) -> Self {
        Self::Video {
            media: media.into(),
            has_spoiler: false,
        }
    }

    /// Construct a video media attachment with a spoiler cover.
    #[must_use]
    pub fn video_spoiler(media: impl Into<String>) -> Self {
        Self::Video {
            media: media.into(),
            has_spoiler: true,
        }
    }

    /// Construct an animation media attachment.
    #[must_use]
    pub fn animation(media: impl Into<String>) -> Self {
        Self::Animation {
            media: media.into(),
        }
    }

    /// Construct a document media attachment.
    #[must_use]
    pub fn document(media: impl Into<String>) -> Self {
        Self::Document {
            media: media.into(),
        }
    }
}

/// Interactive or inert inline button rendered inside a [`RenderedWindow`] (`AC-D4.1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialogButton {
    /// Action button encoded as `dlg:<dialog>:<window>@<rev>:<action_id>`.
    Action {
        /// Visible button text.
        text: String,
        /// Stable action identifier.
        action_id: String,
    },
    /// Action button with an argument encoded as `dlg:<dialog>:<window>@<rev>:<action_id>:<arg>`.
    ActionArg {
        /// Visible button text.
        text: String,
        /// Stable action identifier.
        action_id: String,
        /// String argument delivered in [`ActionEvent::arg`].
        arg: String,
    },
    /// External HTTP(S) URL button.
    Url {
        /// Visible button text.
        text: String,
        /// Target URL.
        url: String,
    },
    /// Telegram `WebApp` launch button.
    WebApp {
        /// Visible button text.
        text: String,
        /// Mini App HTTPS URL.
        url: String,
    },
    /// Inert label button rendered as a `copy_text` button copying its own label.
    Noop {
        /// Visible label text.
        text: String,
    },
    /// Built-in navigation button returning one step in dialog history (`n:back`),
    /// handled automatically by the dialog engine without writing an `on_action` arm.
    Back {
        /// Visible button text.
        text: String,
    },
    /// Built-in navigation button jumping to `target` in the current namespace (`n:to:<target>`),
    /// handled automatically by the dialog engine and validated against the rendered screen.
    Goto {
        /// Visible button text.
        text: String,
        /// Target window wire identifier.
        target: String,
        /// Optional snapshot/graph label override (defaults to `target` when `None`).
        label: Option<String>,
    },
    /// Built-in navigation button launching an attached child subdialog (`n:sub:<sub_id>`),
    /// handled automatically by the dialog engine and validated against the rendered screen.
    StartSub {
        /// Visible button text.
        text: String,
        /// Attached subdialog identifier.
        sub_id: String,
        /// Optional snapshot/graph label override (defaults to `sub_id` when `None`).
        label: Option<String>,
    },
    /// Built-in navigation button completing the current dialog or subdialog (`n:done`),
    /// handled automatically by the dialog engine and validated against the rendered screen.
    Done {
        /// Visible button text.
        text: String,
        /// Optional snapshot/graph label override (defaults to `"done"` when `None`).
        label: Option<String>,
    },
}

impl DialogButton {
    /// Construct an [`Self::Action`] button.
    #[must_use]
    pub fn action(text: impl Into<String>, action_id: impl Into<String>) -> Self {
        Self::Action {
            text: text.into(),
            action_id: action_id.into(),
        }
    }

    /// Construct an [`Self::ActionArg`] button.
    #[must_use]
    pub fn action_arg(
        text: impl Into<String>,
        action_id: impl Into<String>,
        arg: impl Into<String>,
    ) -> Self {
        Self::ActionArg {
            text: text.into(),
            action_id: action_id.into(),
            arg: arg.into(),
        }
    }

    /// Construct a [`Self::Url`] button.
    #[must_use]
    pub fn url(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self::Url {
            text: text.into(),
            url: url.into(),
        }
    }

    /// Construct a [`Self::WebApp`] button.
    #[must_use]
    pub fn web_app(text: impl Into<String>, url: impl Into<String>) -> Self {
        Self::WebApp {
            text: text.into(),
            url: url.into(),
        }
    }

    /// Construct a [`Self::Noop`] inert label button.
    #[must_use]
    pub fn noop(text: impl Into<String>) -> Self {
        Self::Noop { text: text.into() }
    }

    /// Construct a built-in [`Self::Back`] navigation button.
    #[must_use]
    pub fn back(text: impl Into<String>) -> Self {
        Self::Back { text: text.into() }
    }

    /// Construct a built-in [`Self::Goto`] navigation button targeting `target`.
    #[must_use]
    pub fn goto(text: impl Into<String>, target: impl WindowId) -> Self {
        Self::Goto {
            text: text.into(),
            target: target.into_window_wire_name(),
            label: None,
        }
    }

    /// Construct a built-in [`Self::Goto`] button with an explicit snapshot/graph `label`.
    #[must_use]
    pub fn goto_as(
        text: impl Into<String>,
        label: impl Into<String>,
        target: impl WindowId,
    ) -> Self {
        Self::Goto {
            text: text.into(),
            target: target.into_window_wire_name(),
            label: Some(label.into()),
        }
    }

    /// Construct a built-in [`Self::StartSub`] navigation button launching `sub_id`.
    #[must_use]
    pub fn start_sub(text: impl Into<String>, sub_id: impl Into<String>) -> Self {
        Self::StartSub {
            text: text.into(),
            sub_id: sub_id.into(),
            label: None,
        }
    }

    /// Construct a built-in [`Self::StartSub`] button with an explicit snapshot/graph `label`.
    #[must_use]
    pub fn start_sub_as(
        text: impl Into<String>,
        label: impl Into<String>,
        sub_id: impl Into<String>,
    ) -> Self {
        Self::StartSub {
            text: text.into(),
            sub_id: sub_id.into(),
            label: Some(label.into()),
        }
    }

    /// Construct a built-in [`Self::Done`] navigation button.
    #[must_use]
    pub fn done(text: impl Into<String>) -> Self {
        Self::Done {
            text: text.into(),
            label: None,
        }
    }

    /// Construct a built-in [`Self::Done`] button with an explicit snapshot/graph `label`.
    #[must_use]
    pub fn done_as(text: impl Into<String>, label: impl Into<String>) -> Self {
        Self::Done {
            text: text.into(),
            label: Some(label.into()),
        }
    }

    /// Built-in navigation token persisted in `DialogInstanceData::allowed_nav` for forge resistance.
    #[must_use]
    pub fn nav_token(&self) -> Option<String> {
        match self {
            Self::Back { .. } => Some(String::from("back")),
            Self::Goto { target, .. } => Some(format!("to:{target}")),
            Self::StartSub { sub_id, .. } => Some(format!("sub:{sub_id}")),
            Self::Done { .. } => Some(String::from("done")),
            Self::Action { .. }
            | Self::ActionArg { .. }
            | Self::Url { .. }
            | Self::WebApp { .. }
            | Self::Noop { .. } => None,
        }
    }

    /// Borrow the visible label text of this button.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Action { text, .. }
            | Self::ActionArg { text, .. }
            | Self::Url { text, .. }
            | Self::WebApp { text, .. }
            | Self::Noop { text }
            | Self::Back { text }
            | Self::Goto { text, .. }
            | Self::StartSub { text, .. }
            | Self::Done { text, .. } => text.as_str(),
        }
    }
}

/// Display policy deciding whether a dialog edits or replaces its live message (`AC-D4.2`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShowMode {
    /// Always edit the tracked live message in place (default).
    #[default]
    EditLive,
    /// Edit on button presses and background refreshes; delete-and-resend after a user message.
    ResendOnUserMessage,
    /// Always delete the live message (best effort) and send a fresh one.
    AlwaysResend,
}

/// Control decision returned by dialog window handlers (`D4`, `D5`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub enum DialogAction<State> {
    /// Re-render the current window in place without growing history.
    Stay(State),
    /// Re-render the current window with a persisted validation error key or message.
    ///
    /// Automatically cleared on the next non-reject transition or action.
    Reject {
        /// Preserved or updated state.
        state: State,
        /// Translation key or plain-text error banner rendered via [`RenderCtx::validation_error`].
        error: String,
    },
    /// Push current window onto history and open `window_id` with `state`.
    Goto {
        /// Target window identifier within the current dialog/subdialog namespace.
        window_id: String,
        /// Updated state.
        state: State,
    },
    /// Return one step in history (on first window: stays at root; in subdialog: cancels top level).
    Back(State),
    /// Finish the dialog (or return typed state from an active subdialog to its parent).
    Done(State),
    /// Enter an attached child subdialog sharing the parent's live message, storage, and TTL (`D5`).
    StartSub {
        /// Attached subdialog identifier.
        sub_id: String,
        /// Optional key-value arguments handed to the subdialog initializer.
        args: BTreeMap<String, String>,
        /// Parent state preserved across subdialog execution.
        state: State,
    },
    /// Override the display mode for this single transition (stronger than window & dialog mode).
    Shown {
        /// One-off [`ShowMode`] applied to the next render caused by `action`.
        mode: ShowMode,
        /// Wrapped dialog action.
        action: Box<Self>,
    },
}

impl<State> DialogAction<State> {
    /// Stay on the current window and re-render with `state`.
    pub const fn stay(state: State) -> Self {
        Self::Stay(state)
    }

    /// Stay on the current window and display a validation `error` (translation key or plain text).
    pub fn reject(state: State, error: impl Into<String>) -> Self {
        Self::Reject {
            state,
            error: error.into(),
        }
    }

    /// Navigate to `window_id` with `state`.
    pub fn goto(window_id: impl WindowId, state: State) -> Self {
        Self::Goto {
            window_id: window_id.into_window_wire_name(),
            state,
        }
    }

    /// Navigate one step back with `state`.
    pub const fn back(state: State) -> Self {
        Self::Back(state)
    }

    /// Complete the current dialog or subdialog with `state`.
    pub const fn done(state: State) -> Self {
        Self::Done(state)
    }

    /// Start an attached subdialog `sub_id` with `args` and saved parent `state`.
    pub fn start_sub(
        sub_id: impl Into<String>,
        args: BTreeMap<String, String>,
        state: State,
    ) -> Self {
        Self::StartSub {
            sub_id: sub_id.into(),
            args,
            state,
        }
    }

    /// Apply a one-off [`ShowMode`] override to `action`.
    pub fn shown(mode: ShowMode, action: Self) -> Self {
        Self::Shown {
            mode,
            action: Box::new(action),
        }
    }

    /// Transform the carried state while preserving navigation structure.
    pub fn map_state<T>(self, mut f: impl FnMut(State) -> T) -> DialogAction<T> {
        self.map_state_ref(&mut f)
    }

    fn map_state_ref<T>(self, f: &mut impl FnMut(State) -> T) -> DialogAction<T> {
        match self {
            Self::Stay(s) => DialogAction::Stay(f(s)),
            Self::Reject { state, error } => DialogAction::Reject {
                state: f(state),
                error,
            },
            Self::Goto { window_id, state } => DialogAction::Goto {
                window_id,
                state: f(state),
            },
            Self::Back(s) => DialogAction::Back(f(s)),
            Self::Done(s) => DialogAction::Done(f(s)),
            Self::StartSub {
                sub_id,
                args,
                state,
            } => DialogAction::StartSub {
                sub_id,
                args,
                state: f(state),
            },
            Self::Shown { mode, action } => DialogAction::Shown {
                mode,
                action: Box::new(action.map_state_ref(f)),
            },
        }
    }
}

/// Parsed inline button press delivered to a window's `on_action` handler (`AC-D4.1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionEvent {
    /// Action identifier from the callback payload.
    pub action_id: String,
    /// Optional trailing argument (may contain `:` characters).
    pub arg: Option<String>,
}

/// Non-text incoming message delivered to a window's `on_message` handler (`AC-D4.1`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum MessageInput {
    /// Photo upload with all available `file_id` sizes.
    Photo {
        /// Largest photo `file_id`.
        file_id: String,
        /// All supplied photo `file_id` sizes.
        file_ids: Vec<String>,
    },
    /// Video upload `file_id`.
    Video {
        /// Telegram video `file_id`.
        file_id: String,
    },
    /// Voice note `file_id`.
    Voice {
        /// Telegram voice `file_id`.
        file_id: String,
    },
    /// Audio file `file_id`.
    Audio {
        /// Telegram audio `file_id`.
        file_id: String,
    },
    /// Geographic location coordinates.
    Location {
        /// Latitude in degrees.
        latitude: f64,
        /// Longitude in degrees.
        longitude: f64,
    },
    /// Document file upload `file_id`.
    Document {
        /// Telegram document `file_id`.
        file_id: String,
    },
    /// Animation (GIF/MP4) upload `file_id`.
    Animation {
        /// Telegram animation `file_id`.
        file_id: String,
    },
    /// Sticker upload `file_id`.
    Sticker {
        /// Telegram sticker `file_id`.
        file_id: String,
    },
    /// Any other non-text Telegram message kind (for example contact, poll, venue, dice).
    Other {
        /// Normalized message kind label (for example `"contact"` or `"venue"`).
        kind: String,
        /// Optional primary Telegram `file_id` when the payload carries a file.
        file_id: Option<String>,
    },
}

/// Kind of the currently tracked live dialog message (`AC-D4.2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    /// Standard text message (`sendMessage` / `editMessageText`).
    Text,
    /// Media message (`sendPhoto` / `sendVideo` / `sendAnimation` / `sendDocument` / `editMessageMedia`).
    Media,
}

/// Currently tracked live message owned by one dialog instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveMessage {
    /// Telegram `message_id`.
    pub message_id: i64,
    /// Whether the message is text or media (drives `text <-> media` recreation).
    pub kind: MessageKind,
    /// Chat hosting this live message (guards against cross-chat clicks under `by_user` sessions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
}

impl LiveMessage {
    /// Construct a tracked live message without a bound `chat_id`.
    #[must_use]
    pub const fn new(message_id: i64, kind: MessageKind) -> Self {
        Self {
            message_id,
            kind,
            chat_id: None,
        }
    }

    /// Construct a tracked text live message (`chat_id: None`).
    #[must_use]
    pub const fn text(message_id: i64) -> Self {
        Self::new(message_id, MessageKind::Text)
    }

    /// Construct a tracked media live message (`chat_id: None`).
    #[must_use]
    pub const fn media(message_id: i64) -> Self {
        Self::new(message_id, MessageKind::Media)
    }

    /// Bind this live message to the Telegram `chat_id` where it was rendered.
    #[must_use]
    pub fn with_chat_id(mut self, chat_id: impl Into<ChatId>) -> Self {
        self.chat_id = Some(chat_id.into());
        self
    }
}

/// Localized engine & widget labels (`AC-D4.4`, `AC-D5.5`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    /// Previous page / month button label.
    pub prev: String,
    /// Next page / month button label.
    pub next: String,
    /// Page indicator template supporting `{current}` and `{total}`.
    pub page_info: String,
    /// Radio selected prefix.
    pub checked: String,
    /// Radio unselected prefix.
    pub unchecked: String,
    /// Multiselect checked prefix.
    pub checkbox_on: String,
    /// Multiselect unchecked prefix.
    pub checkbox_off: String,
    /// Multiselect confirmation button text.
    pub done: String,
    /// Counter decrement button label.
    pub decrement: String,
    /// Counter increment button label.
    pub increment: String,
    /// Calendar weekday column headers (Monday first, 7 entries).
    pub weekdays: [String; 7],
    /// Calendar month names (January first, 12 entries).
    pub months: [String; 12],
    /// Callback toast text shown for stale clicks on outdated windows/messages/revisions/closed dialogs.
    pub stale: String,
}

impl Default for Labels {
    fn default() -> Self {
        Self::default_labels()
    }
}

impl Labels {
    /// Locale-neutral default labels matching Telega's symbols.
    #[must_use]
    pub fn default_labels() -> Self {
        Self {
            prev: String::from("‹"),
            next: String::from("›"),
            page_info: String::from("{current}/{total}"),
            checked: String::from("● "),
            unchecked: String::from("○ "),
            checkbox_on: String::from("☑ "),
            checkbox_off: String::from("☐ "),
            done: String::from("✓"),
            decrement: String::from("−"),
            increment: String::from("+"),
            weekdays: [
                String::from("Mo"),
                String::from("Tu"),
                String::from("We"),
                String::from("Th"),
                String::from("Fr"),
                String::from("Sa"),
                String::from("Su"),
            ],
            months: [
                String::from("January"),
                String::from("February"),
                String::from("March"),
                String::from("April"),
                String::from("May"),
                String::from("June"),
                String::from("July"),
                String::from("August"),
                String::from("September"),
                String::from("October"),
                String::from("November"),
                String::from("December"),
            ],
            stale: String::from("⏳"),
        }
    }

    /// Built-in localized defaults for common language codes (currently `"ru"` and English fallback).
    #[must_use]
    pub fn for_locale(locale: &str) -> Self {
        let mut labels = Self::default_labels();
        let lang = locale
            .trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if lang == "ru" {
            labels.weekdays = [
                String::from("Пн"),
                String::from("Вт"),
                String::from("Ср"),
                String::from("Чт"),
                String::from("Пт"),
                String::from("Сб"),
                String::from("Вс"),
            ];
            labels.months = [
                String::from("Январь"),
                String::from("Февраль"),
                String::from("Март"),
                String::from("Апрель"),
                String::from("Май"),
                String::from("Июнь"),
                String::from("Июль"),
                String::from("Август"),
                String::from("Сентябрь"),
                String::from("Октябрь"),
                String::from("Ноябрь"),
                String::from("Декабрь"),
            ];
        }
        labels
    }

    /// Build localized labels from a [`Translator`] catalog, overriding `labels.prev`,
    /// `labels.next`, `labels.page_info`, `labels.done`, and `labels.stale` when present.
    #[must_use]
    pub fn from_translator(translator: &(impl Translator + ?Sized), locale: &str) -> Self {
        let mut labels = Self::for_locale(locale);
        if let Some(prev) = translator.lookup(locale, "labels.prev") {
            prev.clone_into(&mut labels.prev);
        }
        if let Some(next) = translator.lookup(locale, "labels.next") {
            next.clone_into(&mut labels.next);
        }
        if let Some(page_info) = translator.lookup(locale, "labels.page_info") {
            page_info.clone_into(&mut labels.page_info);
        }
        if let Some(done) = translator.lookup(locale, "labels.done") {
            done.clone_into(&mut labels.done);
        }
        if let Some(stale) = translator.lookup(locale, "labels.stale") {
            stale.clone_into(&mut labels.stale);
        }
        labels
    }
}

/// Per-widget private key-value store persisted under `__dialog_widget:<window_id>:<widget_id>` (`AC-D5.2`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidgetStore {
    entries: BTreeMap<String, String>,
}

impl WidgetStore {
    /// Create an empty widget store.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Read a stored string value by `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.get(key).map(String::as_str)
    }

    /// Return a new store with `key` set to `value`.
    #[must_use]
    pub fn set(&self, key: impl Into<String>, value: impl Into<String>) -> Self {
        let mut next = self.clone();
        next.entries.insert(key.into(), value.into());
        next
    }

    /// Return a new store with `key` removed.
    #[must_use]
    pub fn remove(&self, key: &str) -> Self {
        let mut next = self.clone();
        next.entries.remove(key);
        next
    }

    /// Whether this store has no persisted entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Storage key scoping a widget store within a dialog instance (`AC-D5.2`).
#[must_use]
pub fn widget_store_key(window_id: &str, widget_id: &str) -> String {
    format!("__dialog_widget:{window_id}:{widget_id}")
}

/// Strictly pure read-only render context passed to every window `render(&State, &Data, &RenderCtx)` (`D4`).
///
/// Deliberately carries **no** Telegram client, database handle, or async hooks so
/// every window can be snapshot-tested offline without mocks or actors.
#[derive(Clone)]
pub struct RenderCtx<'a> {
    locale: &'a str,
    labels: &'a Labels,
    stores: BTreeMap<String, WidgetStore>,
    namespace: Option<String>,
    translator: Option<&'a dyn Translator>,
    validation_error: Option<&'a str>,
}

impl fmt::Debug for RenderCtx<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderCtx")
            .field("locale", &self.locale)
            .field("labels", &self.labels)
            .field("stores", &self.stores)
            .field("namespace", &self.namespace)
            .field("has_translator", &self.translator.is_some())
            .field("validation_error", &self.validation_error)
            .finish()
    }
}

impl<'a> RenderCtx<'a> {
    /// Construct a pure render context backed by `locale`, `labels`, and persisted widget stores.
    #[must_use]
    pub const fn new(
        locale: &'a str,
        labels: &'a Labels,
        stores: BTreeMap<String, WidgetStore>,
    ) -> Self {
        Self {
            locale,
            labels,
            stores,
            namespace: None,
            translator: None,
            validation_error: None,
        }
    }

    /// Construct an empty pure render context for offline snapshot tests (`T3`).
    #[must_use]
    pub const fn for_test(locale: &'a str, labels: &'a Labels) -> Self {
        Self {
            locale,
            labels,
            stores: BTreeMap::new(),
            namespace: None,
            translator: None,
            validation_error: None,
        }
    }

    /// Attach a read-only [`Translator`] for [`Self::t`], [`Self::t_args`], and [`Self::tn`].
    #[must_use]
    pub fn with_translator(mut self, translator: &'a dyn Translator) -> Self {
        self.translator = Some(translator);
        self
    }

    /// Attach an optional read-only [`Translator`].
    #[must_use]
    pub fn with_optional_translator(mut self, translator: Option<&'a dyn Translator>) -> Self {
        self.translator = translator;
        self
    }

    /// Attach the active window's persisted validation error key or message.
    #[must_use]
    pub const fn with_validation_error(mut self, error: Option<&'a str>) -> Self {
        self.validation_error = error;
        self
    }

    /// Scope [`Self::widget_store`] lookups to an active subdialog `namespace` (`AC-D5.2`).
    #[must_use]
    pub fn with_namespace(mut self, namespace: Option<String>) -> Self {
        self.namespace = namespace;
        self
    }

    /// Seed a widget store for `(window_id, widget_id)` in pure render tests.
    #[must_use]
    pub fn with_store(mut self, window_id: &str, widget_id: &str, store: WidgetStore) -> Self {
        self.stores
            .insert(widget_store_key(window_id, widget_id), store);
        self
    }

    /// Active locale string resolved for this render.
    #[must_use]
    pub const fn locale(&self) -> &'a str {
        self.locale
    }

    /// Localized engine & widget labels.
    #[must_use]
    pub const fn labels(&self) -> &'a Labels {
        self.labels
    }

    /// Translate `key` using the attached [`Translator`] (returns `key` unchanged if none attached).
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        self.t_args(key, &[])
    }

    /// Translate `key` interpolating `{placeholder}` values from `args`.
    #[must_use]
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        match self.translator {
            Some(tr) => tr.translate(self.locale, key, args),
            None => key.to_owned(),
        }
    }

    /// Pluralizing translation for `count` using the attached [`Translator`].
    #[must_use]
    pub fn tn(&self, key: &str, count: i64) -> String {
        self.tn_args(key, count, &[])
    }

    /// Pluralizing translation for `count` with additional interpolation `args`.
    #[must_use]
    pub fn tn_args(&self, key: &str, count: i64, args: &[(&str, &str)]) -> String {
        match self.translator {
            Some(tr) => tr.translate_count(self.locale, key, count, args),
            None => key.to_owned(),
        }
    }

    /// Raw validation error key or message attached via [`DialogAction::Reject`], if any.
    #[must_use]
    pub const fn validation_error(&self) -> Option<&'a str> {
        self.validation_error
    }

    /// Localized validation error text (translated if a [`Translator`] is attached), if any.
    #[must_use]
    pub fn validation_error_text(&self) -> Option<String> {
        self.validation_error.map(|err| self.t(err))
    }

    /// Translate `prompt_key` and append [`Self::validation_error_text`] on a new line if present.
    #[must_use]
    pub fn prompt_text(&self, prompt_key: &str) -> String {
        self.prompt_text_args(prompt_key, &[])
    }

    /// Translate `prompt_key` with `args` and append [`Self::validation_error_text`] if present.
    #[must_use]
    pub fn prompt_text_args(&self, prompt_key: &str, args: &[(&str, &str)]) -> String {
        let mut text = self.t_args(prompt_key, args);
        if let Some(err) = self.validation_error_text() {
            text.push('\n');
            text.push_str(&err);
        }
        text
    }

    /// Read a widget's persisted store scoped to `(window_id, widget_id)` (`AC-D5.2`).
    ///
    /// Automatically applies the active subdialog namespace when running inside an
    /// embedded subdialog so reusable child windows stay isolated from parent windows.
    #[must_use]
    pub fn widget_store(&self, window_id: &str, widget_id: &str) -> WidgetStore {
        let resolved = resolve_namespaced_window(self.namespace.as_deref(), window_id);
        self.stores
            .get(&widget_store_key(&resolved, widget_id))
            .cloned()
            .unwrap_or_default()
    }
}

fn resolve_namespaced_window(namespace: Option<&str>, window_id: &str) -> String {
    match namespace {
        Some(ns) => {
            let prefix = format!("{ns}.");
            if window_id.starts_with(&prefix) {
                window_id.to_owned()
            } else {
                format!("{ns}.{window_id}")
            }
        }
        None => window_id.to_owned(),
    }
}

/// Context passed into a managed widget's `render` callback (`D5`).
#[derive(Clone)]
pub struct WidgetRenderCtx<'a, State> {
    /// Current window state.
    pub state: &'a State,
    /// This widget's persisted [`WidgetStore`].
    pub store: &'a WidgetStore,
    /// Localized labels.
    pub labels: &'a Labels,
    /// Active locale.
    pub locale: &'a str,
    /// Optional read-only [`Translator`] attached to the enclosing dialog.
    pub translator: Option<&'a dyn Translator>,
}

impl<State: fmt::Debug> fmt::Debug for WidgetRenderCtx<'_, State> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WidgetRenderCtx")
            .field("state", &self.state)
            .field("store", &self.store)
            .field("labels", &self.labels)
            .field("locale", &self.locale)
            .field("has_translator", &self.translator.is_some())
            .finish()
    }
}

impl<'a, State> WidgetRenderCtx<'a, State> {
    /// Construct a pure widget render context without a translator.
    #[must_use]
    pub const fn new(
        state: &'a State,
        store: &'a WidgetStore,
        labels: &'a Labels,
        locale: &'a str,
    ) -> Self {
        Self {
            state,
            store,
            labels,
            locale,
            translator: None,
        }
    }

    /// Attach an optional [`Translator`] to this widget render context.
    #[must_use]
    pub fn with_translator(mut self, translator: Option<&'a dyn Translator>) -> Self {
        self.translator = translator;
        self
    }

    /// Translate `key` using the dialog's attached [`Translator`].
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        self.t_args(key, &[])
    }

    /// Translate `key` with `{placeholder}` interpolation `args`.
    #[must_use]
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        match self.translator {
            Some(tr) => tr.translate(self.locale, key, args),
            None => key.to_owned(),
        }
    }

    /// Pluralizing translation for `count`.
    #[must_use]
    pub fn tn(&self, key: &str, count: i64) -> String {
        match self.translator {
            Some(tr) => tr.translate_count(self.locale, key, count, &[]),
            None => key.to_owned(),
        }
    }
}

/// Context passed into a managed widget's `on_event` handler (`D5`).
pub struct WidgetEventCtx<'a, State, A, D> {
    /// Current window state.
    pub state: State,
    /// This widget's persisted [`WidgetStore`].
    pub store: WidgetStore,
    /// Localized labels.
    pub labels: &'a Labels,
    /// Active dialog turn context (for accessing dependencies, `TurnScope`, toast/alert).
    pub ctx: &'a DialogCtx<A, D>,
    /// Optional read-only [`Translator`] attached to the enclosing dialog.
    pub translator: Option<&'a dyn Translator>,
}

impl<State, A, D> WidgetEventCtx<'_, State, A, D> {
    /// Borrow a [`WidgetRenderCtx`] matching this event's state, store, labels, locale, and translator.
    #[must_use]
    pub fn render_ctx(&self) -> WidgetRenderCtx<'_, State> {
        WidgetRenderCtx {
            state: &self.state,
            store: &self.store,
            labels: self.labels,
            locale: &self.ctx.locale,
            translator: self.translator,
        }
    }
}

/// Decision returned by a managed widget's `on_event` handler (`D5`).
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub enum WidgetResult<State> {
    /// Persist the updated [`WidgetStore`] and re-render the current window in place.
    StoreUpdated(WidgetStore),
    /// Persist the updated dialog `State` and re-render the current window in place.
    StateUpdated(State),
    /// Emit a [`DialogAction`] outward (for example `Goto` on item pick or `multiselect` confirm).
    Emit(DialogAction<State>),
}

/// Pure button-row render closure owned by a [`KeyboardWidget`].
pub type WidgetRenderFn<State> =
    Arc<dyn Fn(&WidgetRenderCtx<'_, State>) -> Vec<Vec<DialogButton>> + Send + Sync>;

/// Context-aware button-row render closure reading live dependencies from [`DialogCtx`].
pub type WidgetCtxRenderFn<State, A, D> = Arc<
    dyn Fn(&WidgetRenderCtx<'_, State>, &DialogCtx<A, D>) -> Vec<Vec<DialogButton>> + Send + Sync,
>;

/// Event callback owned by a [`KeyboardWidget`].
pub type WidgetEventFn<State, A, D, E> = Arc<
    dyn for<'a> Fn(
            WidgetEventCtx<'a, State, A, D>,
            &'a str,
            Option<&'a str>,
        ) -> FlowFuture<'a, Result<WidgetResult<State>, E>>
        + Send
        + Sync,
>;

/// Managed keyboard widget attached to a dialog window (`D5`).
pub struct KeyboardWidget<State, A, D, E> {
    /// Widget identifier unique within its window (must not contain `:` or `@`).
    pub id: String,
    /// Pure button-row renderer appended after the window's own rows.
    pub render: WidgetRenderFn<State>,
    /// Optional context-aware button-row renderer overriding [`Self::render`] when live deps are needed.
    pub render_with_ctx: Option<WidgetCtxRenderFn<State, A, D>>,
    /// Event handler invoked on `w:<widget_id>:<cmd>[:<arg>]` presses.
    pub on_event: WidgetEventFn<State, A, D, E>,
    /// Window IDs this widget may emit `Goto` to (validated at `DialogBuilder::build`).
    pub goto_targets: Vec<String>,
    /// Full static widget action IDs (`w:<id>:<cmd>`) checked against the 64-byte budget at build time.
    pub static_actions: Vec<String>,
}

impl<State, A, D, E> KeyboardWidget<State, A, D, E> {
    /// Render this widget's button rows using [`Self::render_with_ctx`] when configured,
    /// falling back to the pure [`Self::render`] callback.
    #[must_use]
    pub fn render_rows(
        &self,
        wctx: &WidgetRenderCtx<'_, State>,
        ctx: &DialogCtx<A, D>,
    ) -> Vec<Vec<DialogButton>> {
        match &self.render_with_ctx {
            Some(ctx_render) => (ctx_render)(wctx, ctx),
            None => (self.render)(wctx),
        }
    }
}

impl<State, A, D, E> Clone for KeyboardWidget<State, A, D, E> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            render: Arc::clone(&self.render),
            render_with_ctx: self.render_with_ctx.clone(),
            on_event: Arc::clone(&self.on_event),
            goto_targets: self.goto_targets.clone(),
            static_actions: self.static_actions.clone(),
        }
    }
}

impl<State, A, D, E> fmt::Debug for KeyboardWidget<State, A, D, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyboardWidget")
            .field("id", &self.id)
            .field("goto_targets", &self.goto_targets)
            .field("static_actions", &self.static_actions)
            .finish_non_exhaustive()
    }
}

/// Validation errors returned by `DialogBuilder::build` (`AC-D5.3`).
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum DialogBuildError {
    /// Dialog has zero windows registered.
    #[error("dialog must declare at least one window")]
    NoWindows,
    /// Dialog ID, window ID, subdialog ID, or widget ID was empty or contained a reserved character (`:`, `.`, `@`).
    #[error("invalid {kind} id `{id}`: must be non-empty and must not contain reserved characters")]
    ReservedIdCharacter {
        /// Kind of identifier (`"dialog"`, `"window"`, `"subdialog"`, or `"widget"`).
        kind: &'static str,
        /// Offending identifier.
        id: String,
    },
    /// Two windows shared the same identifier.
    #[error("duplicate window id `{id}`")]
    DuplicateWindowId {
        /// Duplicated window ID.
        id: String,
    },
    /// Initial window was omitted or does not match any registered window.
    #[error("unknown initial window `{id}`")]
    UnknownInitialWindow {
        /// Missing or unregistered initial window ID.
        id: String,
    },
    /// A typed [`FlowStep`] variant declared for this dialog has no registered window.
    #[error("missing window for declared step `{id}`")]
    MissingWindow {
        /// Unregistered step wire ID.
        id: String,
    },
    /// A widget target, `on_sub_result`, `on_message`, or `show_mode` referenced an unknown window.
    #[error("unknown window reference `{to}` from `{from}`")]
    UnknownWindowReference {
        /// Source site referencing the missing window.
        from: String,
        /// Unknown target window ID.
        to: String,
    },
    /// Static callback-data prefix (with full nesting path and 4-byte `@zzz` revision headroom) exceeds 64 bytes.
    #[error(
        "callback data for window `{window}` action `{action}` is {bytes} bytes (max 64, including @rev headroom)"
    )]
    CallbackDataTooLong {
        /// Window path (including subdialog prefixes).
        window: String,
        /// Action ID whose static prefix overflowed.
        action: String,
        /// Measured UTF-8 byte length.
        bytes: usize,
    },
    /// Two widgets on the same window shared the same ID.
    #[error("duplicate widget id `{id}` on window `{window}`")]
    DuplicateWidgetId {
        /// Window containing the duplicate widgets.
        window: String,
        /// Duplicated widget ID.
        id: String,
    },
    /// Two subdialogs attached to the same parent shared the same ID.
    #[error("duplicate subdialog id `{id}`")]
    DuplicateSubDialogId {
        /// Duplicated subdialog ID.
        id: String,
    },
    /// `on_sub_result` named a subdialog that is not attached to this dialog.
    #[error("unattached subdialog `{sub}` referenced in `on_sub_result` on window `{window}`")]
    UnattachedSubDialog {
        /// Window registering the hook.
        window: String,
        /// Unattached subdialog ID.
        sub: String,
    },
    /// Two actions inside the same widget declared the same action ID.
    #[error("duplicate widget action `{action}` on widget `{widget}` in window `{window}`")]
    DuplicateWidgetActionId {
        /// Window containing the widget.
        window: String,
        /// Widget containing the duplicate action.
        widget: String,
        /// Duplicated action ID.
        action: String,
    },
    /// Two `on_sub_result` handlers were registered for the same `(window, subdialog)` pair.
    #[error("duplicate `on_sub_result` handler for subdialog `{sub}` on window `{window}`")]
    DuplicateSubResultHandler {
        /// Window registering the duplicate hook.
        window: String,
        /// Subdialog ID.
        sub: String,
    },
    /// Static target or direct jump attempted to cross into another window namespace (`AC-D5.4`).
    #[error("cross-namespace window target `{target}` is forbidden from `{from}`")]
    CrossNamespaceJump {
        /// Source window.
        from: String,
        /// Forbidden target containing `.`.
        target: String,
    },
    /// Underlying flow builder rejected the compiled flow.
    #[error("failed to compile dialog flow: {0}")]
    FlowBuild(#[from] FlowBuildError),
}

/// Classification contract for Telegram Bot API errors encountered during dialog rendering (`AC-D4.3`).
pub trait DialogApiError: fmt::Display + fmt::Debug + Send + Sync + 'static {
    /// Returns `true` when Telegram reported `"message is not modified"`.
    fn is_message_not_modified(&self) -> bool;
    /// Returns `true` when Telegram reported `"message to edit not found"` / deleted message.
    fn is_message_not_found(&self) -> bool;
    /// Returns `true` when Telegram reported `"message can't be edited"`.
    fn is_message_cant_be_edited(&self) -> bool;
    /// Returns `true` when the request definitely failed (not an ambiguous delivery outcome),
    /// allowing a claimed callback-answer slot to roll back safely for retry or fallback.
    fn is_definite_error(&self) -> bool {
        true
    }
}

impl<E: fmt::Display + fmt::Debug + Send + Sync + 'static> DialogApiError for ClientError<E> {
    fn is_message_not_modified(&self) -> bool {
        self.classify() == ApiErrorKind::MessageNotModified
    }

    fn is_message_not_found(&self) -> bool {
        self.classify() == ApiErrorKind::MessageNotFound
    }

    fn is_message_cant_be_edited(&self) -> bool {
        self.classify() == ApiErrorKind::MessageCantBeEdited
    }

    fn is_definite_error(&self) -> bool {
        self.outcome() != Outcome::Unknown
    }
}

/// Bot API executor contract required by the dialog renderer (`D4`).
///
/// Automatically implemented for any `relega_client::Client<T>` (including `MockClient`)
/// and `Arc<A>` wrapping a `DialogApi`.
pub trait DialogApi: Send + Sync {
    /// Underlying API error type carrying Telegram classification (`AC-D4.3`).
    type Error: DialogApiError;

    /// Execute `sendMessage`.
    fn send_message(&self, req: SendMessage) -> FlowFuture<'_, Result<Message, Self::Error>>;
    /// Execute `editMessageText`.
    fn edit_message_text(
        &self,
        req: EditMessageText,
    ) -> FlowFuture<'_, Result<MessageOrBoolean, Self::Error>>;
    /// Execute `editMessageMedia`.
    fn edit_message_media(
        &self,
        req: EditMessageMedia,
    ) -> FlowFuture<'_, Result<MessageOrBoolean, Self::Error>>;
    /// Execute `editMessageReplyMarkup`.
    fn edit_message_reply_markup(
        &self,
        req: EditMessageReplyMarkup,
    ) -> FlowFuture<'_, Result<MessageOrBoolean, Self::Error>>;
    /// Execute `deleteMessage`.
    fn delete_message(&self, req: DeleteMessage) -> FlowFuture<'_, Result<bool, Self::Error>>;
    /// Execute `sendPhoto`.
    fn send_photo(&self, req: SendPhoto) -> FlowFuture<'_, Result<Message, Self::Error>>;
    /// Execute `sendVideo`.
    fn send_video(&self, req: SendVideo) -> FlowFuture<'_, Result<Message, Self::Error>>;
    /// Execute `sendAnimation`.
    fn send_animation(&self, req: SendAnimation) -> FlowFuture<'_, Result<Message, Self::Error>>;
    /// Execute `sendDocument`.
    fn send_document(&self, req: SendDocument) -> FlowFuture<'_, Result<Message, Self::Error>>;
    /// Execute `answerCallbackQuery`.
    fn answer_callback_query(
        &self,
        req: AnswerCallbackQuery,
    ) -> FlowFuture<'_, Result<bool, Self::Error>>;
}

impl<A, Err> DialogApi for A
where
    Err: DialogApiError,
    A: Execute<SendMessage, Error = Err>
        + Execute<EditMessageText, Error = Err>
        + Execute<EditMessageMedia, Error = Err>
        + Execute<EditMessageReplyMarkup, Error = Err>
        + Execute<DeleteMessage, Error = Err>
        + Execute<SendPhoto, Error = Err>
        + Execute<SendVideo, Error = Err>
        + Execute<SendAnimation, Error = Err>
        + Execute<SendDocument, Error = Err>
        + Execute<AnswerCallbackQuery, Error = Err>
        + Send
        + Sync,
{
    type Error = Err;

    fn send_message(&self, req: SendMessage) -> FlowFuture<'_, Result<Message, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn edit_message_text(
        &self,
        req: EditMessageText,
    ) -> FlowFuture<'_, Result<MessageOrBoolean, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn edit_message_media(
        &self,
        req: EditMessageMedia,
    ) -> FlowFuture<'_, Result<MessageOrBoolean, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn edit_message_reply_markup(
        &self,
        req: EditMessageReplyMarkup,
    ) -> FlowFuture<'_, Result<MessageOrBoolean, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn delete_message(&self, req: DeleteMessage) -> FlowFuture<'_, Result<bool, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn send_photo(&self, req: SendPhoto) -> FlowFuture<'_, Result<Message, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn send_video(&self, req: SendVideo) -> FlowFuture<'_, Result<Message, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn send_animation(&self, req: SendAnimation) -> FlowFuture<'_, Result<Message, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn send_document(&self, req: SendDocument) -> FlowFuture<'_, Result<Message, Self::Error>> {
        Box::pin(self.execute(req))
    }

    fn answer_callback_query(
        &self,
        req: AnswerCallbackQuery,
    ) -> FlowFuture<'_, Result<bool, Self::Error>> {
        Box::pin(self.execute(req))
    }
}

/// Owned turn context passed to dialog loaders, action handlers, and completion hooks (`D4`).
#[derive(Clone)]
pub struct DialogCtx<A, D = ()> {
    /// Bot API client implementing [`DialogApi`].
    pub api: A,
    /// Application dependencies (database handles, i18n catalogs, services).
    pub deps: D,
    /// Shared per-turn [`TurnScope`] (callback answer dedup, webhook-reply bypass, caller/widget stashes).
    pub scope: TurnScope,
    /// Destination chat / topic / business connection target.
    pub target: ChatTarget,
    /// Sender user ID, when available.
    pub user_id: Option<i64>,
    /// Active callback query ID when handling an inline button click.
    pub callback_query_id: Option<String>,
    /// Message ID carrying the pressed inline button, when available (`AC-D4.4`).
    pub pressed_message_id: Option<i64>,
    /// Whether this turn originated from an incoming user message (drives `ResendOnUserMessage`).
    pub incoming_is_user_message: bool,
    /// Resolved active locale for this turn (`E3`, `AC-D5.5`).
    pub locale: String,
    /// Bot namespace key.
    pub bot_key: String,
    /// Canonical session owner key.
    pub session_key: String,
}

impl<A, D> fmt::Debug for DialogCtx<A, D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DialogCtx")
            .field("target", &self.target)
            .field("user_id", &self.user_id)
            .field("callback_query_id", &self.callback_query_id)
            .field("pressed_message_id", &self.pressed_message_id)
            .field("incoming_is_user_message", &self.incoming_is_user_message)
            .field("locale", &self.locale)
            .field("bot_key", &self.bot_key)
            .field("session_key", &self.session_key)
            .finish_non_exhaustive()
    }
}

impl<A, D> DialogCtx<A, D> {
    /// Build a [`DialogCtx`] from a real Telegram [`Update`].
    ///
    /// Returns `None` for updates without a chat destination (including chatless or inline
    /// callback queries without a backing `message`), never fabricating a private chat target
    /// from `callback_query.from.id`.
    #[must_use]
    pub fn from_update(
        api: A,
        deps: D,
        update: &Update,
        scope: TurnScope,
        locale: impl Into<String>,
        bot_key: impl Into<String>,
    ) -> Option<Self> {
        let view = UpdateView::parse(update).ok()?;
        let session_key = canonical_session_key(&view.session_key());
        let (target, user_id, callback_query_id, pressed_message_id, incoming_is_user_message) =
            if let Some(cb) = view.callback_query() {
                let (chat_target, msg_id) = match cb.message.as_deref() {
                    Some(MaybeInaccessibleMessage::Message(msg)) => {
                        (ChatTarget::from_message(msg), Some(msg.message_id))
                    }
                    Some(MaybeInaccessibleMessage::Inaccessible(msg)) => (
                        ChatTarget::from_inaccessible_message(msg),
                        Some(msg.message_id),
                    ),
                    _ => return None,
                };
                (
                    chat_target,
                    Some(cb.from.id),
                    Some(cb.id.clone()),
                    msg_id,
                    false,
                )
            } else {
                let msg = view.message()?;
                (
                    ChatTarget::from_message(msg),
                    msg.from.as_deref().map(|u| u.id),
                    None,
                    None,
                    true,
                )
            };

        Some(Self {
            api,
            deps,
            scope,
            target,
            user_id,
            callback_query_id,
            pressed_message_id,
            incoming_is_user_message,
            locale: locale.into(),
            bot_key: bot_key.into(),
            session_key,
        })
    }

    /// Build a background [`DialogCtx`] for out-of-band `dialog::refresh` calls (`AC-D3.1`, `AC-D4.2`).
    ///
    /// Sets `incoming_is_user_message = false` so `ResendOnUserMessage` edits in place.
    #[must_use]
    pub fn background(
        api: A,
        deps: D,
        target: ChatTarget,
        locale: impl Into<String>,
        bot_key: impl Into<String>,
        session_key: impl Into<String>,
    ) -> Self {
        Self {
            api,
            deps,
            scope: TurnScope::new(),
            target,
            user_id: None,
            callback_query_id: None,
            pressed_message_id: None,
            incoming_is_user_message: false,
            locale: locale.into(),
            bot_key: bot_key.into(),
            session_key: session_key.into(),
        }
    }

    /// Read a persisted widget store stashed on this turn's [`TurnScope`] (`AC-D5.2`).
    ///
    /// Automatically scopes lookups to the active subdialog namespace when inside a child dialog.
    #[must_use]
    pub fn widget_store(&self, window_id: &str, widget_id: &str) -> WidgetStore {
        self.scope
            .get::<StashedWidgetStores>()
            .and_then(|stashed| {
                let resolved = resolve_namespaced_window(stashed.namespace.as_deref(), window_id);
                stashed
                    .stores
                    .get(&widget_store_key(&resolved, widget_id))
                    .cloned()
            })
            .unwrap_or_default()
    }

    /// Programmatically replace or restore a widget's persisted [`WidgetStore`] (`AC-D5.2`).
    ///
    /// Automatically scoped by the active subdialog namespace; visible immediately to
    /// subsequent [`Self::widget_store`] calls in the same turn and persisted atomically
    /// when the handler returns `Ok(...)`.
    pub fn set_widget_store(&self, window_id: &str, widget_id: &str, store: WidgetStore) {
        let mut stashed = self.scope.get::<StashedWidgetStores>().unwrap_or_default();
        let resolved = resolve_namespaced_window(stashed.namespace.as_deref(), window_id);
        let key = widget_store_key(&resolved, widget_id);
        if store.is_empty() {
            stashed.stores.remove(&key);
        } else {
            stashed.stores.insert(key, store);
        }
        stashed.dirty = true;
        self.scope.insert(stashed);
    }

    /// Reset a single widget's persisted [`WidgetStore`] back to empty (`AC-D5.2`).
    ///
    /// Automatically scoped by the active subdialog namespace and applied atomically
    /// when the handler succeeds.
    pub fn reset_widget_store(&self, window_id: &str, widget_id: &str) {
        self.set_widget_store(window_id, widget_id, WidgetStore::new());
    }

    /// Reset every persisted widget store belonging to `window_id` (`AC-D5.2`).
    ///
    /// Automatically scoped by the active subdialog namespace without affecting sibling
    /// windows or parent/child subdialog namespaces.
    pub fn reset_window_widgets(&self, window_id: &str) {
        let mut stashed = self.scope.get::<StashedWidgetStores>().unwrap_or_default();
        let resolved = resolve_namespaced_window(stashed.namespace.as_deref(), window_id);
        let prefix = widget_store_key(&resolved, "");
        stashed.stores.retain(|key, _| !key.starts_with(&prefix));
        stashed.dirty = true;
        self.scope.insert(stashed);
    }

    /// Update a widget's store on the currently executing full-namespaced window (used by
    /// built-in widgets such as `multiselect` to clean stale selections on `done`).
    pub(crate) fn set_current_window_widget_store(&self, widget_id: &str, store: WidgetStore) {
        let Some(mut stashed) = self.scope.get::<StashedWidgetStores>() else {
            return;
        };
        let Some(window_id) = stashed.current_window.clone() else {
            return;
        };
        let key = widget_store_key(&window_id, widget_id);
        if store.is_empty() {
            stashed.stores.remove(&key);
        } else {
            stashed.stores.insert(key, store);
        }
        stashed.dirty = true;
        self.scope.insert(stashed);
    }

    /// Send a plain text message to this dialog's active [`ChatTarget`] (preserving topic
    /// and business connection bindings).
    pub async fn send_text(&self, text: impl Into<String>) -> Result<Message, A::Error>
    where
        A: DialogApi,
    {
        let req = apply_send_message_target(
            SendMessage::new(self.target.chat_id.clone(), text.into()),
            &self.target,
        );
        self.api.send_message(req).await
    }
}

impl<A, D: DialogEnv> DialogCtx<A, D> {
    /// Translate `key` using the environment's [`Translator`] for this turn's active locale.
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        self.deps.translator().translate(&self.locale, key, &[])
    }

    /// Translate `key` interpolating `{placeholder}` values from `args`.
    #[must_use]
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.deps.translator().translate(&self.locale, key, args)
    }

    /// Pluralizing translation for `count` using the environment's [`Translator`].
    #[must_use]
    pub fn tn(&self, key: &str, count: i64) -> String {
        self.deps
            .translator()
            .translate_count(&self.locale, key, count, &[])
    }
}

/// Internal per-turn stash of all active dialog widget stores inside `TurnScope`.
#[derive(Clone, Debug, Default)]
pub(crate) struct StashedWidgetStores {
    pub(crate) stores: BTreeMap<String, WidgetStore>,
    pub(crate) namespace: Option<String>,
    pub(crate) current_window: Option<String>,
    pub(crate) dirty: bool,
}
