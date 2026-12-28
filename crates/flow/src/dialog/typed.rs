//! Strongly typed DSL runtime primitives, binding traits, scoped navigation/UI builders,
//! and compile-time `const` validators for `#[derive(DialogForm)]`, `#[derive(RadioChoice)]`,
//! and the typed `dialog!` macro.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use relega_core::keyboard::TELEGRAM_MAX_CALLBACK_DATA_BYTES;
use relega_core::translate::Translator;
use relega_core::wait::{is_valid_email, parse_phone};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

#[doc(hidden)]
pub use relega_core::format::StyledText;

use crate::dialog::Dialog;
use crate::dialog::render::{DIALOG_CALLBACK_SCHEME, REVISION_HEADROOM_TOKEN};
use crate::dialog::types::{
    DialogAction, DialogButton, DialogCtx, DialogMedia, KeyboardWidget, Labels, RenderCtx,
    RenderedWindow, ShowMode, WidgetRenderCtx,
};
use crate::dialog::widget::{
    CalendarDate, SelectItem, counter_for, multiselect_for, paged_select_ctx, paged_select_sync,
    radio_for, select_sync,
};
use crate::step::FlowStep;

// ---------------------------------------------------------------------------
// 1. App-level dialog environment (`DialogEnv`)
// ---------------------------------------------------------------------------

/// No-op [`Translator`] used by [`DialogEnv`] when no localization catalog is attached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoTranslator;

impl Translator for NoTranslator {
    fn lookup(&self, _locale: &str, _key: &str) -> Option<&str> {
        None
    }

    fn translate(&self, _locale: &str, key: &str, _args: &[(&str, &str)]) -> String {
        key.to_owned()
    }

    fn translate_count(
        &self,
        _locale: &str,
        key: &str,
        _count: i64,
        _args: &[(&str, &str)],
    ) -> String {
        key.to_owned()
    }
}

static NO_TRANSLATOR: NoTranslator = NoTranslator;

/// Shared application-level dialog defaults implemented once on a bot's `Deps` type.
///
/// Supplies the [`Translator`] projection and default `Back` button localization key
/// automatically to `#[derive(DialogForm)]` forms and `dialog!` definitions so individual
/// dialogs never repeat `.i18n_from_deps(...)` or `.back_key(...)`.
pub trait DialogEnv: Send + Sync + 'static {
    /// Localization translator projected from `&self`.
    type Translator: Translator + 'static;

    /// Default translation key (or literal text) for built-in `Back` buttons.
    const BACK_KEY: &'static str = "common.back";

    /// Borrow the translator for this environment.
    fn translator(&self) -> &Self::Translator;
}

impl DialogEnv for () {
    type Translator = NoTranslator;

    const BACK_KEY: &'static str = "Back";

    fn translator(&self) -> &Self::Translator {
        &NO_TRANSLATOR
    }
}

// ---------------------------------------------------------------------------
// 2. Compile-time dialog & form specifications (`DialogSpec`, `DialogForm`)
// ---------------------------------------------------------------------------

/// Static metadata contract implemented by every `#[derive(DialogForm)]` struct and
/// typed `dialog!` specification.
///
/// Powers compile-time nested 64-byte callback budget checks across modules/crates,
/// typed [`crate::dialog::DialogHandle::start_spec`], and typed subdialog `Output` delivery.
pub trait DialogSpec: 'static {
    /// Stable wire identifier of this dialog (validated at compile time).
    const ID: &'static str;

    /// Worst-case byte length of `<window_path><action>` (i.e. `window_path.len() + action.len()`)
    /// across all own windows, static actions, widgets, and recursively attached subdialogs.
    ///
    /// Combined with the 10-byte framing (`dlg:` + `:` + `@zzz` + `:`) and `dialog_id.len()`,
    /// guarantees `10 + dialog_id.len() + MAX_WINDOW_ACTION_BYTES <= 64`.
    const MAX_WINDOW_ACTION_BYTES: usize;

    /// Persisted serializable state while this dialog is running.
    type State: Serialize + DeserializeOwned + Send + Sync + 'static;

    /// Validated output delivered to a parent dialog when this dialog completes as a subdialog.
    type Output: Send + Sync + 'static;

    /// Exhaustive typed step enum of this dialog's windows.
    type Step: FlowStep;

    /// Convert persisted active state into the completed [`Self::Output`].
    fn into_output(state: Self::State) -> Option<Self::Output>;
}

/// Completed linear form contract implemented by `#[derive(DialogForm)]`.
pub trait DialogForm:
    DialogSpec<State = Self::Draft, Output = Self> + Sized + Send + Sync + 'static
{
    /// Serializable partial state persisted while the user fills out the form step by step.
    type Draft: Serialize + DeserializeOwned + Send + Sync + 'static;
}

/// Convenience alias for the [`Dialog`] compiled from any [`DialogSpec`].
pub type SpecDialog<Spec, A, D, E> = Dialog<<Spec as DialogSpec>::State, A, D, E>;

/// Convenience alias for the [`Dialog`] compiled from any `#[derive(DialogForm)]` struct.
pub type FormDialogOf<F, A, D, E> = Dialog<<F as DialogForm>::Draft, A, D, E>;

/// Outcome returned from a `#[derive(DialogForm)]` confirmation commit handler.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub enum ConfirmOutcome {
    /// Commit succeeded; finish the form dialog (`Done`).
    Done,
    /// Soft-reject confirmation and re-render the confirm screen with a localized error banner.
    Reject(String),
}

/// Conversion allowing `#[derive(DialogForm)]` `.on_confirm(...)` handlers to return either
/// `Result<(), E>` (implicitly completing the form) or `Result<ConfirmOutcome, E>`.
pub trait IntoConfirmOutcome {
    /// Convert this success value into a [`ConfirmOutcome`].
    fn into_confirm_outcome(self) -> ConfirmOutcome;
}

impl IntoConfirmOutcome for () {
    fn into_confirm_outcome(self) -> ConfirmOutcome {
        ConfirmOutcome::Done
    }
}

impl IntoConfirmOutcome for ConfirmOutcome {
    fn into_confirm_outcome(self) -> ConfirmOutcome {
        self
    }
}

/// Typed UI builder passed to custom `#[derive(DialogForm)]` `.confirm_view(...)` renderers.
///
/// Guarantees that the confirmation button always uses the macro-owned action ID while
/// allowing arbitrary additional layout, formatting, or inert/URL rows.
pub struct ConfirmUi<'a> {
    rctx: &'a RenderCtx<'a>,
    confirm_action_id: &'static str,
    confirm_btn_key: &'static str,
    back_key: &'static str,
    text: StyledText,
    rows: Vec<Vec<DialogButton>>,
    media: Option<DialogMedia>,
}

impl<'a> ConfirmUi<'a> {
    /// Construct a confirmation UI builder bound to `confirm_action_id` and default label keys.
    #[must_use]
    pub fn new(
        rctx: &'a RenderCtx<'a>,
        confirm_action_id: &'static str,
        confirm_btn_key: &'static str,
        back_key: &'static str,
    ) -> Self {
        Self {
            rctx,
            confirm_action_id,
            confirm_btn_key,
            back_key,
            text: StyledText::new(),
            rows: Vec::new(),
            media: None,
        }
    }

    /// Borrow the underlying [`RenderCtx`].
    #[must_use]
    pub const fn rctx(&self) -> &'a RenderCtx<'a> {
        self.rctx
    }

    /// Active locale string.
    #[must_use]
    pub const fn locale(&self) -> &'a str {
        self.rctx.locale()
    }

    /// Translate `key` using the dialog's translator.
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        self.rctx.t(key)
    }

    /// Translate `key` interpolating `{placeholder}` values from `args`.
    #[must_use]
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.rctx.t_args(key, args)
    }

    /// Set plain message text (automatically appending any validation/rejection banner).
    pub fn text(&mut self, text: impl Into<String>) {
        let mut s = text.into();
        if let Some(err) = self.rctx.validation_error_text() {
            s.push('\n');
            s.push_str(&err);
        }
        self.text = StyledText::plain(s);
    }

    /// Set formatted [`StyledText`] message content.
    pub fn styled_text(&mut self, text: StyledText) {
        self.text = text;
    }

    /// Alias for [`Self::styled_text`] setting formatted [`StyledText`] message content.
    pub fn rich_text(&mut self, text: StyledText) {
        self.text = text;
    }

    /// Attach media to this confirmation screen.
    pub fn media(&mut self, media: DialogMedia) {
        self.media = Some(media);
    }

    /// Append the typed confirmation button row using the form's default confirmation label key.
    pub fn btn_confirm(&mut self) {
        let label = self.rctx.t(self.confirm_btn_key);
        self.rows
            .push(vec![DialogButton::action(label, self.confirm_action_id)]);
    }

    /// Append the typed confirmation button row with a custom visible label.
    pub fn btn_confirm_labeled(&mut self, label: impl Into<String>) {
        self.rows
            .push(vec![DialogButton::action(label, self.confirm_action_id)]);
    }

    /// Append the built-in `Back` button row using the dialog's default back key.
    pub fn btn_back(&mut self) {
        let label = self.rctx.t(self.back_key);
        self.rows.push(vec![DialogButton::back(label)]);
    }

    /// Append an external URL button row.
    pub fn btn_url(&mut self, label: impl Into<String>, url: impl Into<String>) {
        self.rows.push(vec![DialogButton::url(label, url)]);
    }

    /// Finalize into a pure [`RenderedWindow`].
    #[must_use]
    pub fn finish(self) -> RenderedWindow {
        let mut frame = RenderedWindow::new(self.text, self.rows);
        if let Some(media) = self.media {
            frame = frame.with_media(media);
        }
        frame
    }
}

/// Typestate marker: form requires a confirm view (`.summary(...)` or `.confirm_view(...)`).
#[derive(Clone, Copy, Debug)]
pub struct NeedsConfirmView;

/// Typestate marker: form requires a confirm handler (`.on_confirm(...)`).
#[derive(Clone, Copy, Debug)]
pub struct NeedsConfirmCommit;

/// Typestate marker: form is complete and ready for infallible `.finish()`.
#[derive(Clone, Copy, Debug)]
pub struct FormReady;

// ---------------------------------------------------------------------------
// 3. Validated input & state field binding traits
// ---------------------------------------------------------------------------

/// Self-validating text input type usable directly in `#[derive(DialogForm)]` fields
/// and `dialog!` prompts without repeating `parse = ...`.
pub trait DialogInput: Sized + Serialize + DeserializeOwned + Send + Sync + 'static {
    /// Parse and validate raw user text into `Self`.
    fn parse_dialog_input(raw: &str) -> Option<Self>;
}

/// Validated non-empty trimmed text input.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NonEmptyText(pub String);

impl NonEmptyText {
    /// Borrow the underlying non-empty string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume into the owned inner `String`.
    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for NonEmptyText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl DialogInput for NonEmptyText {
    fn parse_dialog_input(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        (!trimmed.is_empty()).then(|| Self(trimmed.to_owned()))
    }
}

/// Validated phone number input backed by [`relega_core::wait::parse_phone`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PhoneInput(pub String);

impl PhoneInput {
    /// Borrow the normalized phone string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume into the owned inner `String`.
    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for PhoneInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl DialogInput for PhoneInput {
    fn parse_dialog_input(raw: &str) -> Option<Self> {
        parse_phone(raw).map(Self)
    }
}

/// Validated email address input backed by [`relega_core::wait::is_valid_email`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EmailInput(pub String);

impl EmailInput {
    /// Borrow the validated email string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consume into the owned inner `String`.
    #[must_use]
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for EmailInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl DialogInput for EmailInput {
    fn parse_dialog_input(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        is_valid_email(trimmed).then(|| Self(trimmed.to_owned()))
    }
}

impl DialogInput for CalendarDate {
    fn parse_dialog_input(raw: &str) -> Option<Self> {
        Self::parse_iso(raw.trim())
    }
}

macro_rules! impl_int_dialog_input {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl DialogInput for $ty {
                fn parse_dialog_input(raw: &str) -> Option<Self> {
                    raw.trim().parse::<Self>().ok()
                }
            }
        )+
    };
}

impl_int_dialog_input!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

/// State field slot accepting a value `T` directly (implemented for both `T` and `Option<T>`).
///
/// Used by `bind: state.<field>` in `dialog!` prompts and selection widgets.
pub trait FieldSlot<T> {
    /// Write `value` into this field slot.
    fn set_slot(&mut self, value: T);
}

impl<T> FieldSlot<T> for T {
    fn set_slot(&mut self, value: T) {
        *self = value;
    }
}

impl<T> FieldSlot<T> for Option<T> {
    fn set_slot(&mut self, value: T) {
        *self = Some(value);
    }
}

/// Helper linking `DialogInput` directly to a `FieldSlot` when `prompt` omits `parse:`.
pub trait InputFieldSlot {
    /// Concrete parsed [`DialogInput`] type stored by this slot.
    type Value: DialogInput;

    /// Parse `raw` using [`DialogInput::parse_dialog_input`] and store on success.
    fn parse_and_set(&mut self, raw: &str) -> bool;
}

impl<T: DialogInput> InputFieldSlot for T {
    type Value = T;

    fn parse_and_set(&mut self, raw: &str) -> bool {
        if let Some(val) = T::parse_dialog_input(raw) {
            *self = val;
            true
        } else {
            false
        }
    }
}

impl<T: DialogInput> InputFieldSlot for Option<T> {
    type Value = T;

    fn parse_and_set(&mut self, raw: &str) -> bool {
        if let Some(val) = T::parse_dialog_input(raw) {
            *self = Some(val);
            true
        } else {
            false
        }
    }
}

/// Integer state field bound directly to a `counter` widget (`bind = state.<field>`).
pub trait CounterField {
    /// Read the current integer value as `i64`.
    fn get_counter(&self) -> i64;

    /// Store an updated counter value, clamping cleanly to this integer type's bounds.
    fn set_counter(&mut self, value: i64);
}

macro_rules! impl_small_counter_field {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl CounterField for $ty {
                fn get_counter(&self) -> i64 {
                    i64::from(*self)
                }

                fn set_counter(&mut self, value: i64) {
                    let clamped = value.clamp(i64::from(<$ty>::MIN), i64::from(<$ty>::MAX));
                    *self = <$ty>::try_from(clamped).unwrap_or(0);
                }
            }
        )+
    };
}

impl_small_counter_field!(u8, u16, u32, i8, i16, i32);

impl CounterField for i64 {
    fn get_counter(&self) -> i64 {
        *self
    }

    fn set_counter(&mut self, value: i64) {
        *self = value;
    }
}

impl CounterField for u64 {
    fn get_counter(&self) -> i64 {
        i64::try_from(*self).unwrap_or(i64::MAX)
    }

    fn set_counter(&mut self, value: i64) {
        *self = u64::try_from(value.max(0)).unwrap_or(0);
    }
}

impl CounterField for usize {
    fn get_counter(&self) -> i64 {
        i64::try_from(*self).unwrap_or(i64::MAX)
    }

    fn set_counter(&mut self, value: i64) {
        *self = usize::try_from(value.max(0)).unwrap_or(0);
    }
}

impl CounterField for isize {
    fn get_counter(&self) -> i64 {
        i64::try_from(*self).unwrap_or(if *self < 0 { i64::MIN } else { i64::MAX })
    }

    fn set_counter(&mut self, value: i64) {
        *self = isize::try_from(value).unwrap_or(if value < 0 { isize::MIN } else { isize::MAX });
    }
}

/// Finite domain enum selectable by a `radio` widget (typically derived via `#[derive(RadioChoice)]`).
pub trait RadioChoice: Copy + Eq + Send + Sync + 'static {
    /// All variants in display order.
    const ALL_CHOICES: &'static [Self];

    /// Stable wire identifier carried in callback data.
    fn choice_id(self) -> &'static str;

    /// Translation key (or literal label) rendered on the button.
    fn choice_label_key(self) -> &'static str;

    /// Parse a wire identifier back into a typed variant.
    fn from_choice_id(id: &str) -> Option<Self>;

    /// Render localized [`SelectItem`] options for a `radio` widget.
    #[must_use]
    fn select_items<S>(wctx: &WidgetRenderCtx<'_, S>) -> Vec<SelectItem> {
        Self::ALL_CHOICES
            .iter()
            .map(|&choice| SelectItem::new(choice.choice_id(), wctx.t(choice.choice_label_key())))
            .collect()
    }
}

/// State field bound directly to a `radio` widget (`bind = state.<field>`).
///
/// Implemented for `String`, `Option<String>`, and every `#[derive(RadioChoice)]` enum.
pub trait RadioField {
    /// Currently selected wire identifier, if any.
    fn get_radio_id(&self) -> Option<String>;

    /// Apply a picked wire identifier (ignoring unknown/forged values).
    fn set_radio_id(&mut self, picked: &str);
}

impl RadioField for String {
    fn get_radio_id(&self) -> Option<String> {
        (!self.is_empty()).then(|| self.clone())
    }

    fn set_radio_id(&mut self, picked: &str) {
        picked.clone_into(self);
    }
}

impl RadioField for Option<String> {
    fn get_radio_id(&self) -> Option<String> {
        self.clone()
    }

    fn set_radio_id(&mut self, picked: &str) {
        *self = Some(picked.to_owned());
    }
}

/// State field bound directly to a `multiselect` widget (`bind = state.<field>`).
pub trait MultiSelectField {
    /// Borrow currently selected item IDs.
    fn selected_ids(&self) -> &[String];

    /// Replace currently selected item IDs.
    fn set_selected_ids(&mut self, values: Vec<String>);
}

impl MultiSelectField for Vec<String> {
    fn selected_ids(&self) -> &[String] {
        self.as_slice()
    }

    fn set_selected_ids(&mut self, values: Vec<String>) {
        *self = values;
    }
}

/// Wrapper enabling uniform formatting of both `T: Display` and `Option<T: Display>`
/// inside declarative `args(...)` templates via method resolution.
#[doc(hidden)]
pub struct DisplayArgWrap<'a, T>(pub &'a T);

/// Trait formatting a template interpolation argument (`T: Display` or `Option<T: Display>`).
#[doc(hidden)]
pub trait FormatDisplayArg {
    /// Format this field value as a template substitution string.
    fn format_template_arg(&self) -> String;
}

impl<T: fmt::Display> FormatDisplayArg for &DisplayArgWrap<'_, T> {
    fn format_template_arg(&self) -> String {
        self.0.to_string()
    }
}

impl<T: fmt::Display> FormatDisplayArg for DisplayArgWrap<'_, Option<T>> {
    fn format_template_arg(&self) -> String {
        self.0
            .as_ref()
            .map_or_else(String::new, ToString::to_string)
    }
}

// ---------------------------------------------------------------------------
// 4. Scoped navigation (`Nav<Step, Sub>`) and typed window UI (`WindowUi`)
// ---------------------------------------------------------------------------

/// Attached subdialog selector enum generated by `dialog!` (or [`Infallible`] when none exist).
pub trait SubDialogKey: Copy + Eq + Send + Sync + 'static {
    /// Wire identifier of the attached subdialog.
    fn sub_id(self) -> &'static str;
}

impl SubDialogKey for Infallible {
    fn sub_id(self) -> &'static str {
        match self {}
    }
}

/// Scoped navigation decision returned by typed `dialog!` handlers.
///
/// Handlers mutate `&mut State` in place and return `Nav<Step, Sub>` so:
/// - `Nav::goto(step)` only accepts THIS dialog's `Step` enum;
/// - `Nav::start_sub(sub)` only accepts subdialogs actually attached to THIS dialog
///   (un-callable when `Sub = Infallible`);
/// - state is never threaded manually through every return branch.
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use]
pub enum Nav<Step, Sub = Infallible> {
    /// Re-render the current window in place without growing history.
    Stay,
    /// Re-render the current window with a persisted localized validation error banner.
    Reject(String),
    /// Push the current window onto history and navigate to `Step`.
    Goto(Step),
    /// Return one step in history.
    Back,
    /// Complete the current dialog or subdialog.
    Done,
    /// Launch an attached child subdialog.
    StartSub {
        /// Attached subdialog variant.
        sub: Sub,
        /// Optional string arguments handed to the subdialog initializer.
        args: BTreeMap<String, String>,
    },
    /// Override [`ShowMode`] for this single transition.
    Shown {
        /// One-off display mode.
        mode: ShowMode,
        /// Wrapped navigation decision.
        nav: Box<Self>,
    },
}

impl<Step, Sub> Nav<Step, Sub> {
    /// Stay on the current window and re-render.
    pub const fn stay() -> Self {
        Self::Stay
    }

    /// Stay on the current window and display localized error `error_key`.
    pub fn reject(error_key: impl Into<String>) -> Self {
        Self::Reject(error_key.into())
    }

    /// Navigate to a window of THIS dialog.
    pub const fn goto(step: Step) -> Self {
        Self::Goto(step)
    }

    /// Return one step in history.
    pub const fn back() -> Self {
        Self::Back
    }

    /// Finish the current dialog or subdialog.
    pub const fn done() -> Self {
        Self::Done
    }

    /// Launch an attached child subdialog without extra arguments.
    pub const fn start_sub(sub: Sub) -> Self {
        Self::StartSub {
            sub,
            args: BTreeMap::new(),
        }
    }

    /// Launch an attached child subdialog with explicit `args`.
    pub const fn start_sub_with(sub: Sub, args: BTreeMap<String, String>) -> Self {
        Self::StartSub { sub, args }
    }

    /// Apply a one-off [`ShowMode`] override to this navigation decision.
    pub fn shown(mode: ShowMode, nav: Self) -> Self {
        Self::Shown {
            mode,
            nav: Box::new(nav),
        }
    }

    /// Convert this scoped navigation decision into the engine's [`DialogAction<State>`].
    pub fn into_action<State>(self, state: State) -> DialogAction<State>
    where
        Step: FlowStep,
        Sub: SubDialogKey,
    {
        match self {
            Self::Stay => DialogAction::Stay(state),
            Self::Reject(error) => DialogAction::Reject { state, error },
            Self::Goto(step) => DialogAction::goto(step, state),
            Self::Back => DialogAction::Back(state),
            Self::Done => DialogAction::Done(state),
            Self::StartSub { sub, args } => DialogAction::start_sub(sub.sub_id(), args, state),
            Self::Shown { mode, nav } => DialogAction::shown(mode, nav.into_action(state)),
        }
    }
}

/// Custom button action enum scoped to a single window (or [`Infallible`] when a window
/// declares no `on <action>` handlers).
pub trait WindowAction {
    /// Encode into `(wire_action_id, optional_wire_arg)`.
    fn into_wire_action(self) -> (&'static str, Option<String>);
}

impl WindowAction for Infallible {
    fn into_wire_action(self) -> (&'static str, Option<String>) {
        match self {}
    }
}

/// Typed argument carried on a window action button (`on act(arg: T)`).
pub trait ActionArg: Sized + Send + Sync + 'static {
    /// Encode `self` into the callback payload argument.
    fn encode_action_arg(&self) -> String;

    /// Decode a callback payload argument back into `Self` (`None` ignores malformed/forged payloads).
    fn decode_action_arg(raw: &str) -> Option<Self>;
}

impl ActionArg for String {
    fn encode_action_arg(&self) -> String {
        self.clone()
    }

    fn decode_action_arg(raw: &str) -> Option<Self> {
        Some(raw.to_owned())
    }
}

macro_rules! impl_parse_action_arg {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl ActionArg for $ty {
                fn encode_action_arg(&self) -> String {
                    self.to_string()
                }

                fn decode_action_arg(raw: &str) -> Option<Self> {
                    raw.parse::<Self>().ok()
                }
            }
        )+
    };
}

impl_parse_action_arg!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize, bool);

/// Scoped inline button whose actions, `goto` targets, and subdialog launches are verified at
/// compile time against `(Step, Act, Sub)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedButton<Step, Act = Infallible, Sub = Infallible> {
    raw: DialogButton,
    marker: PhantomData<fn(Step, Act, Sub)>,
}

impl<Step, Act, Sub> TypedButton<Step, Act, Sub> {
    const fn wrap(raw: DialogButton) -> Self {
        Self {
            raw,
            marker: PhantomData,
        }
    }

    /// Typed custom action button handled by an `on <action>` clause on THIS window.
    #[must_use]
    pub fn action(label: impl Into<String>, act: Act) -> Self
    where
        Act: WindowAction,
    {
        let (action_id, arg) = act.into_wire_action();
        let raw = match arg {
            Some(a) => DialogButton::action_arg(label, action_id, a),
            None => DialogButton::action(label, action_id),
        };
        Self::wrap(raw)
    }

    /// Typed `Goto` navigation button targeting a window of THIS dialog.
    #[must_use]
    pub fn goto(label: impl Into<String>, target: Step) -> Self
    where
        Step: FlowStep,
    {
        Self::wrap(DialogButton::goto(label, target))
    }

    /// Typed `Goto` navigation button with an explicit snapshot/graph label.
    #[must_use]
    pub fn goto_as(label: impl Into<String>, graph_label: impl Into<String>, target: Step) -> Self
    where
        Step: FlowStep,
    {
        Self::wrap(DialogButton::goto_as(label, graph_label, target))
    }

    /// Typed `StartSub` navigation button launching an attached subdialog of THIS dialog.
    #[must_use]
    pub fn sub(label: impl Into<String>, sub: Sub) -> Self
    where
        Sub: SubDialogKey,
    {
        Self::wrap(DialogButton::start_sub(label, sub.sub_id()))
    }

    /// Typed `StartSub` navigation button with an explicit snapshot/graph label.
    #[must_use]
    pub fn sub_as(label: impl Into<String>, graph_label: impl Into<String>, sub: Sub) -> Self
    where
        Sub: SubDialogKey,
    {
        Self::wrap(DialogButton::start_sub_as(label, graph_label, sub.sub_id()))
    }

    /// Built-in `Back` button.
    #[must_use]
    pub fn back(label: impl Into<String>) -> Self {
        Self::wrap(DialogButton::back(label))
    }

    /// Built-in `Done` button.
    #[must_use]
    pub fn done(label: impl Into<String>) -> Self {
        Self::wrap(DialogButton::done(label))
    }

    /// Built-in `Done` button with an explicit snapshot/graph label.
    #[must_use]
    pub fn done_as(label: impl Into<String>, graph_label: impl Into<String>) -> Self {
        Self::wrap(DialogButton::done_as(label, graph_label))
    }

    /// Inert display-only button.
    #[must_use]
    pub fn noop(label: impl Into<String>) -> Self {
        Self::wrap(DialogButton::noop(label))
    }

    /// External URL button.
    #[must_use]
    pub fn url(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self::wrap(DialogButton::url(label, url))
    }

    /// Telegram `WebApp` launch button.
    #[must_use]
    pub fn web_app(label: impl Into<String>, url: impl Into<String>) -> Self {
        Self::wrap(DialogButton::web_app(label, url))
    }

    /// Unwrap into the engine's [`DialogButton`].
    #[must_use]
    pub fn into_raw(self) -> DialogButton {
        self.raw
    }
}

/// Strictly typed pure UI builder passed to `dialog!` window `view` renderers.
///
/// Scopes every button to `(Step, Act, Sub)`:
/// - `btn_action` only accepts `Act` (un-callable when `Act = Infallible`);
/// - `btn_goto` only accepts `Step`;
/// - `btn_sub` only accepts `Sub` (un-callable when `Sub = Infallible`).
pub struct WindowUi<'a, Step, Act = Infallible, Sub = Infallible> {
    rctx: &'a RenderCtx<'a>,
    back_key: &'static str,
    text: StyledText,
    rows: Vec<Vec<DialogButton>>,
    media: Option<DialogMedia>,
    marker: PhantomData<fn(Step, Act, Sub)>,
}

impl<'a, Step, Act, Sub> WindowUi<'a, Step, Act, Sub> {
    /// Construct a scoped window UI builder backed by `rctx` and default `back_key`.
    #[must_use]
    pub fn new(rctx: &'a RenderCtx<'a>, back_key: &'static str) -> Self {
        Self {
            rctx,
            back_key,
            text: StyledText::new(),
            rows: Vec::new(),
            media: None,
            marker: PhantomData,
        }
    }

    /// Borrow the underlying [`RenderCtx`].
    #[must_use]
    pub const fn rctx(&self) -> &'a RenderCtx<'a> {
        self.rctx
    }

    /// Active locale string resolved for this render.
    #[must_use]
    pub const fn locale(&self) -> &'a str {
        self.rctx.locale()
    }

    /// Localized engine & widget labels.
    #[must_use]
    pub const fn labels(&self) -> &'a Labels {
        self.rctx.labels()
    }

    /// Translate `key` using the dialog's translator.
    #[must_use]
    pub fn t(&self, key: &str) -> String {
        self.rctx.t(key)
    }

    /// Translate `key` interpolating `{placeholder}` values from `args`.
    #[must_use]
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.rctx.t_args(key, args)
    }

    /// Pluralizing translation for `count`.
    #[must_use]
    pub fn tn(&self, key: &str, count: i64) -> String {
        self.rctx.tn(key, count)
    }

    /// Pluralizing translation for `count` with interpolation `args`.
    #[must_use]
    pub fn tn_args(&self, key: &str, count: i64, args: &[(&str, &str)]) -> String {
        self.rctx.tn_args(key, count, args)
    }

    /// Active persisted validation error text, if any.
    #[must_use]
    pub fn validation_error_text(&self) -> Option<String> {
        self.rctx.validation_error_text()
    }

    /// Set plain message text (converting `&str` / `String` into [`StyledText::plain`]).
    pub fn text(&mut self, text: impl Into<String>) {
        self.text = StyledText::plain(text);
    }

    /// Set formatted [`StyledText`] message content.
    pub fn styled_text(&mut self, text: StyledText) {
        self.text = text;
    }

    /// Alias for [`Self::styled_text`] setting formatted [`StyledText`] message content.
    pub fn rich_text(&mut self, text: StyledText) {
        self.text = text;
    }

    /// Attach a [`DialogMedia`] payload (making the text its caption).
    pub fn media(&mut self, media: DialogMedia) {
        self.media = Some(media);
    }

    /// Append a multi-button row of [`TypedButton`]s.
    pub fn row(&mut self, buttons: impl IntoIterator<Item = TypedButton<Step, Act, Sub>>) {
        let row: Vec<DialogButton> = buttons.into_iter().map(TypedButton::into_raw).collect();
        if !row.is_empty() {
            self.rows.push(row);
        }
    }

    /// Append a single typed custom action button row.
    pub fn btn_action(&mut self, label: impl Into<String>, act: Act)
    where
        Act: WindowAction,
    {
        self.rows.push(vec![
            TypedButton::<Step, Act, Sub>::action(label, act).into_raw(),
        ]);
    }

    /// Append a single typed `Goto` navigation button row targeting a step of THIS dialog.
    pub fn btn_goto(&mut self, label: impl Into<String>, target: Step)
    where
        Step: FlowStep,
    {
        self.rows.push(vec![
            TypedButton::<Step, Act, Sub>::goto(label, target).into_raw(),
        ]);
    }

    /// Append a single typed `Goto` button row with an explicit snapshot/graph label.
    pub fn btn_goto_as(
        &mut self,
        label: impl Into<String>,
        graph_label: impl Into<String>,
        target: Step,
    ) where
        Step: FlowStep,
    {
        self.rows.push(vec![
            TypedButton::<Step, Act, Sub>::goto_as(label, graph_label, target).into_raw(),
        ]);
    }

    /// Append a single typed `StartSub` button row launching an attached subdialog.
    pub fn btn_sub(&mut self, label: impl Into<String>, sub: Sub)
    where
        Sub: SubDialogKey,
    {
        self.rows.push(vec![
            TypedButton::<Step, Act, Sub>::sub(label, sub).into_raw(),
        ]);
    }

    /// Append a single typed `StartSub` button row with an explicit snapshot/graph label.
    pub fn btn_sub_as(&mut self, label: impl Into<String>, graph_label: impl Into<String>, sub: Sub)
    where
        Sub: SubDialogKey,
    {
        self.rows.push(vec![
            TypedButton::<Step, Act, Sub>::sub_as(label, graph_label, sub).into_raw(),
        ]);
    }

    /// Append the built-in `Back` button row using the dialog's default back translation key.
    pub fn btn_back(&mut self) {
        let label = self.rctx.t(self.back_key);
        self.rows.push(vec![DialogButton::back(label)]);
    }

    /// Append the built-in `Back` button row localized via a specific translation `key`.
    pub fn btn_back_key(&mut self, key: &str) {
        let label = self.rctx.t(key);
        self.rows.push(vec![DialogButton::back(label)]);
    }

    /// Append a built-in `Done` button row.
    pub fn btn_done(&mut self, label: impl Into<String>) {
        self.rows.push(vec![DialogButton::done(label)]);
    }

    /// Append a built-in `Done` button row with an explicit snapshot/graph label.
    pub fn btn_done_as(&mut self, label: impl Into<String>, graph_label: impl Into<String>) {
        self.rows
            .push(vec![DialogButton::done_as(label, graph_label)]);
    }

    /// Append an inert display-only button row.
    pub fn btn_noop(&mut self, label: impl Into<String>) {
        self.rows.push(vec![DialogButton::noop(label)]);
    }

    /// Append an external URL button row.
    pub fn btn_url(&mut self, label: impl Into<String>, url: impl Into<String>) {
        self.rows.push(vec![DialogButton::url(label, url)]);
    }

    /// Append a Telegram `WebApp` launch button row.
    pub fn btn_web_app(&mut self, label: impl Into<String>, url: impl Into<String>) {
        self.rows.push(vec![DialogButton::web_app(label, url)]);
    }

    /// Finalize into a pure [`RenderedWindow`].
    #[must_use]
    pub fn finish(self) -> RenderedWindow {
        let mut frame = RenderedWindow::new(self.text, self.rows);
        if let Some(media) = self.media {
            frame = frame.with_media(media);
        }
        frame
    }
}

// ---------------------------------------------------------------------------
// 5. Typed widget binding helpers (used by `dialog!` `bind = state.<field>`)
// ---------------------------------------------------------------------------

/// Build a `counter` widget bound to any [`CounterField`] on `State`.
#[doc(hidden)]
pub fn counter_bound<State, A, D, E, F, Get, GetMut>(
    id: impl Into<String>,
    min: i64,
    max: i64,
    step: i64,
    get: Get,
    get_mut: GetMut,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    F: CounterField + 'static,
    Get: Fn(&State) -> &F + Send + Sync + 'static,
    GetMut: Fn(&mut State) -> &mut F + Send + Sync + 'static,
{
    counter_for(
        id,
        min,
        max,
        step,
        move |st: &State| get(st).get_counter(),
        move |st: &mut State, v: i64| get_mut(st).set_counter(v),
    )
}

/// Build a `radio` widget bound to any [`RadioField`] on `State` with an explicit `items` builder.
#[doc(hidden)]
pub fn radio_bound<State, A, D, E, F, ItemsFn, Get, GetMut>(
    id: impl Into<String>,
    items: ItemsFn,
    get: Get,
    get_mut: GetMut,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    F: RadioField + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    Get: Fn(&State) -> &F + Send + Sync + 'static,
    GetMut: Fn(&mut State) -> &mut F + Send + Sync + 'static,
{
    radio_for(
        id,
        items,
        move |st: &State| get(st).get_radio_id(),
        move |st: &mut State, picked: &str| get_mut(st).set_radio_id(picked),
    )
}

/// Build a `radio` widget bound to a [`RadioChoice`] + [`RadioField`] enum on `State`,
/// automatically rendering all variants localized via [`RadioChoice::select_items`].
#[doc(hidden)]
pub fn radio_choice_bound<State, A, D, E, F, Get, GetMut>(
    id: impl Into<String>,
    get: Get,
    get_mut: GetMut,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    F: RadioChoice + RadioField,
    Get: Fn(&State) -> &F + Send + Sync + 'static,
    GetMut: Fn(&mut State) -> &mut F + Send + Sync + 'static,
{
    radio_for(
        id,
        |wctx: &WidgetRenderCtx<'_, State>| F::select_items(wctx),
        move |st: &State| get(st).get_radio_id(),
        move |st: &mut State, picked: &str| get_mut(st).set_radio_id(picked),
    )
}

/// Build a `multiselect` widget bound to any [`MultiSelectField`] on `State` with a typed `Step` target.
#[doc(hidden)]
pub fn multiselect_bound<State, A, D, E, Step, F, ItemsFn, Get, GetMut>(
    id: impl Into<String>,
    items: ItemsFn,
    min: usize,
    max: usize,
    done_step: Step,
    get: Get,
    get_mut: GetMut,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Step: FlowStep,
    F: MultiSelectField + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    Get: Fn(&State) -> &F + Send + Sync + 'static,
    GetMut: Fn(&mut State) -> &mut F + Send + Sync + 'static,
{
    multiselect_for(
        id,
        items,
        min,
        max,
        done_step,
        move |st: &State| get(st).selected_ids(),
        move |st: &mut State, values: Vec<String>| get_mut(st).set_selected_ids(values),
    )
}

/// Build a `paged_select` widget that writes the picked item ID into a [`FieldSlot<String>`]
/// and jumps to a typed `Step`.
#[doc(hidden)]
pub fn paged_select_bound<State, A, D, E, Step, F, ItemsFn, GetMut>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    next_step: Step,
    get_mut: GetMut,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Step: FlowStep,
    F: FieldSlot<String> + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    GetMut: Fn(&mut State) -> &mut F + Send + Sync + 'static,
{
    paged_select_sync(
        id,
        items,
        page_size,
        columns,
        move |mut st: State, picked| {
            get_mut(&mut st).set_slot(picked);
            DialogAction::goto(next_step, st)
        },
    )
}

/// Build a `paged_select` widget with a scoped `(&mut State, String) -> Nav<Step, Sub>` handler.
#[doc(hidden)]
pub fn paged_select_nav<State, A, D, E, Step, Sub, ItemsFn, OnPick>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    on_pick: OnPick,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Step: FlowStep,
    Sub: SubDialogKey,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    OnPick: Fn(&mut State, String) -> Nav<Step, Sub> + Send + Sync + 'static,
{
    paged_select_sync(
        id,
        items,
        page_size,
        columns,
        move |mut st: State, picked| {
            let nav = on_pick(&mut st, picked);
            nav.into_action(st)
        },
    )
}

/// Build a context-aware `paged_select` widget reading live `DialogCtx` deps and writing into
/// a [`FieldSlot<String>`] before navigating to a typed `Step`.
#[doc(hidden)]
pub fn paged_select_ctx_bound<State, A, D, E, Step, F, ItemsFn, GetMut>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    next_step: Step,
    get_mut: GetMut,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Step: FlowStep,
    F: FieldSlot<String> + 'static,
    ItemsFn: Fn(&State, &DialogCtx<A, D>, &WidgetRenderCtx<'_, State>) -> Vec<SelectItem>
        + Send
        + Sync
        + 'static,
    GetMut: Fn(&mut State) -> &mut F + Send + Sync + 'static,
{
    paged_select_ctx(
        id,
        items,
        page_size,
        columns,
        move |mut st: State, picked| {
            get_mut(&mut st).set_slot(picked);
            DialogAction::goto(next_step, st)
        },
    )
}

/// Build a context-aware `paged_select` widget reading live `DialogCtx` deps with a scoped
/// `(&mut State, String) -> Nav<Step, Sub>` handler.
#[doc(hidden)]
pub fn paged_select_ctx_nav<State, A, D, E, Step, Sub, ItemsFn, OnPick>(
    id: impl Into<String>,
    items: ItemsFn,
    page_size: usize,
    columns: usize,
    on_pick: OnPick,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Step: FlowStep,
    Sub: SubDialogKey,
    ItemsFn: Fn(&State, &DialogCtx<A, D>, &WidgetRenderCtx<'_, State>) -> Vec<SelectItem>
        + Send
        + Sync
        + 'static,
    OnPick: Fn(&mut State, String) -> Nav<Step, Sub> + Send + Sync + 'static,
{
    paged_select_ctx(
        id,
        items,
        page_size,
        columns,
        move |mut st: State, picked| {
            let nav = on_pick(&mut st, picked);
            nav.into_action(st)
        },
    )
}

/// Build a `select` widget writing the picked item ID into a [`FieldSlot<String>`] and jumping to `Step`.
#[doc(hidden)]
pub fn select_bound<State, A, D, E, Step, F, ItemsFn, GetMut>(
    id: impl Into<String>,
    items: ItemsFn,
    columns: usize,
    next_step: Step,
    get_mut: GetMut,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Step: FlowStep,
    F: FieldSlot<String> + 'static,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    GetMut: Fn(&mut State) -> &mut F + Send + Sync + 'static,
{
    select_sync(id, items, columns, move |mut st: State, picked| {
        get_mut(&mut st).set_slot(picked);
        DialogAction::goto(next_step, st)
    })
}

/// Build a `select` widget with a scoped `(&mut State, String) -> Nav<Step, Sub>` handler.
#[doc(hidden)]
pub fn select_nav<State, A, D, E, Step, Sub, ItemsFn, OnPick>(
    id: impl Into<String>,
    items: ItemsFn,
    columns: usize,
    on_pick: OnPick,
) -> KeyboardWidget<State, A, D, E>
where
    State: Send + Sync + 'static,
    A: Send + Sync + 'static,
    D: Send + Sync + 'static,
    E: Send + 'static,
    Step: FlowStep,
    Sub: SubDialogKey,
    ItemsFn: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
    OnPick: Fn(&mut State, String) -> Nav<Step, Sub> + Send + Sync + 'static,
{
    select_sync(id, items, columns, move |mut st: State, picked| {
        let nav = on_pick(&mut st, picked);
        nav.into_action(st)
    })
}

/// Validate and wrap a synchronous `Fn(&str) -> Option<T>` parser into a [`FieldSlot<T>`].
#[doc(hidden)]
pub fn apply_parsed_slot<State, T, F>(
    st: &mut State,
    raw: &str,
    parse: impl Fn(&str) -> Option<T>,
    slot: impl Fn(&mut State) -> &mut F,
) -> bool
where
    F: FieldSlot<T>,
{
    if let Some(val) = parse(raw) {
        slot(st).set_slot(val);
        true
    } else {
        false
    }
}

/// Wrap an async `Fn(&mut State, DialogCtx<A, D>)` click handler's result (used for type inference).
#[doc(hidden)]
pub fn nav_into_action<State, Step: FlowStep, Sub: SubDialogKey>(
    nav: Nav<Step, Sub>,
    state: State,
) -> DialogAction<State> {
    nav.into_action(state)
}

/// Wrap a pure `(&State, &RenderCtx) -> R` into `RenderedWindow` with `StyledText`.
#[doc(hidden)]
pub fn render_into_rich_text(value: impl Into<StyledText>) -> StyledText {
    value.into()
}

/// Helper to create a shared `Arc` around a handler cleanly inside macro expansions.
#[doc(hidden)]
pub fn share<T>(value: T) -> Arc<T> {
    Arc::new(value)
}

/// Pin closure parameter types for `dialog!` state initializers (`|ctx| ...`).
#[doc(hidden)]
pub fn coerce_init<State, A, D, F>(f: F) -> F
where
    F: Fn(&DialogCtx<A, D>) -> State + Send + Sync + 'static,
{
    f
}

/// Invoke a `dialog!` `view` closure without loader, pinning all parameter types.
#[doc(hidden)]
pub fn invoke_view<State, Step, Act, Sub, F>(
    st: &State,
    ui: &mut WindowUi<'_, Step, Act, Sub>,
    f: F,
) where
    F: FnOnce(&State, &mut WindowUi<'_, Step, Act, Sub>),
{
    f(st, ui);
}

/// Invoke a `dialog!` `view` closure with loader data, pinning `&State`, `&Data`, and `&mut WindowUi`.
#[doc(hidden)]
pub fn invoke_view_data<State, Data, Step, Act, Sub, F>(
    st: &State,
    data: &Data,
    ui: &mut WindowUi<'_, Step, Act, Sub>,
    f: F,
) where
    F: FnOnce(&State, &Data, &mut WindowUi<'_, Step, Act, Sub>),
{
    f(st, data, ui);
}

/// Invoke a `dialog!` `text_fn` closure without loader, pinning `&State` and `&RenderCtx`.
#[doc(hidden)]
pub fn invoke_text_fn<State, R, F>(st: &State, rctx: &RenderCtx<'_>, f: F) -> StyledText
where
    R: Into<StyledText>,
    F: FnOnce(&State, &RenderCtx<'_>) -> R,
{
    f(st, rctx).into()
}

/// Invoke a `dialog!` `text_fn` closure with loader data, pinning `&State`, `&Data`, and `&RenderCtx`.
#[doc(hidden)]
pub fn invoke_text_fn_data<State, Data, R, F>(
    st: &State,
    data: &Data,
    rctx: &RenderCtx<'_>,
    f: F,
) -> StyledText
where
    R: Into<StyledText>,
    F: FnOnce(&State, &Data, &RenderCtx<'_>) -> R,
{
    f(st, data, rctx).into()
}

/// Pin closure parameter types for `dialog!` sync action handler without arg.
#[doc(hidden)]
pub fn coerce_sync_act<State, Step, Sub, F>(f: F) -> F
where
    F: Fn(&mut State) -> Nav<Step, Sub> + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` sync action handler with typed arg.
#[doc(hidden)]
pub fn coerce_sync_act_arg<State, Arg, Step, Sub, F>(f: F) -> F
where
    F: Fn(&mut State, Arg) -> Nav<Step, Sub> + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` sync subdialog result handler.
#[doc(hidden)]
pub fn coerce_sync_sub<State, Out, Step, Sub, F>(f: F) -> F
where
    F: Fn(&mut State, Out) -> Nav<Step, Sub> + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` sync text handler.
#[doc(hidden)]
pub fn coerce_sync_text<State, Step, Sub, F>(f: F) -> F
where
    F: Fn(&mut State, String) -> Nav<Step, Sub> + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` widget `items` closure.
#[doc(hidden)]
pub fn coerce_items<State, F>(f: F) -> F
where
    F: Fn(&WidgetRenderCtx<'_, State>) -> Vec<SelectItem> + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` widget `items_ctx` closure.
#[doc(hidden)]
pub fn coerce_items_ctx<State, A, D, F>(f: F) -> F
where
    F: Fn(&State, &DialogCtx<A, D>, &WidgetRenderCtx<'_, State>) -> Vec<SelectItem>
        + Send
        + Sync
        + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` `parse` function.
#[doc(hidden)]
pub fn coerce_parse<T, F>(f: F) -> F
where
    F: Fn(&str) -> Option<T> + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` `apply` closure.
#[doc(hidden)]
pub fn coerce_apply<State, T, F>(f: F) -> F
where
    F: Fn(&mut State, T) + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` `ask_with` closure.
#[doc(hidden)]
pub fn coerce_ask_with<State, F>(f: F) -> F
where
    F: Fn(&State, &RenderCtx<'_>) -> String + Send + Sync + 'static,
{
    f
}

/// Pin closure parameter types for `dialog!` `media_fn` closure.
#[doc(hidden)]
pub fn coerce_media_fn<State, F>(f: F) -> F
where
    F: Fn(&State) -> DialogMedia + Send + Sync + 'static,
{
    f
}

// ---------------------------------------------------------------------------
// 6. Compile-time `const` validators (IDs, uniqueness, 64-byte callback budgets)
// ---------------------------------------------------------------------------

/// Compile-time `const` assertion helpers invoked inside `const _: () = { ... };` blocks
/// emitted by `#[derive(DialogForm)]` and `dialog!`.
pub mod checks {
    use super::{
        DIALOG_CALLBACK_SCHEME, DialogSpec, REVISION_HEADROOM_TOKEN,
        TELEGRAM_MAX_CALLBACK_DATA_BYTES,
    };

    /// Fixed callback framing overhead: `"dlg:"` + `":"` + `"@zzz"` + `":"` = 10 bytes.
    pub const CALLBACK_FRAMING_BYTES: usize =
        DIALOG_CALLBACK_SCHEME.len() + 1 + REVISION_HEADROOM_TOKEN.len() + 1;

    /// Byte length of `"n:back"` / `"n:done"` built-in nav actions.
    pub const NAV_BASE_ACTION_BYTES: usize = 6;

    /// Return `true` when two `&str` slices have identical UTF-8 bytes.
    #[must_use]
    pub const fn str_eq(a: &str, b: &str) -> bool {
        let ab = a.as_bytes();
        let bb = b.as_bytes();
        if ab.len() != bb.len() {
            return false;
        }
        let mut i = 0;
        while i < ab.len() {
            if ab[i] != bb[i] {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Return the larger of two `usize` values at compile time.
    #[must_use]
    pub const fn max_usize(a: usize, b: usize) -> usize {
        if a > b { a } else { b }
    }

    /// Assert that `id` is a valid strict dialog/window/subdialog identifier
    /// (non-empty and containing no `:`, `.`, `@`, or NUL).
    pub const fn assert_valid_strict_id(id: &str) {
        let bytes = id.as_bytes();
        assert!(
            !bytes.is_empty(),
            "dialog/window/subdialog id must not be empty"
        );
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            assert!(
                b != b':' && b != b'.' && b != b'@' && b != 0,
                "dialog/window/subdialog id must not contain reserved characters (`:`, `.`, `@`, NUL)"
            );
            i += 1;
        }
    }

    /// Assert that `id` is a valid widget identifier (non-empty, no `:`, `@`, or NUL).
    pub const fn assert_valid_widget_id(id: &str) {
        let bytes = id.as_bytes();
        assert!(!bytes.is_empty(), "widget id must not be empty");
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            assert!(
                b != b':' && b != b'@' && b != 0,
                "widget id must not contain reserved characters (`:`, `@`, NUL)"
            );
            i += 1;
        }
    }

    /// Assert that `id` is a valid window action identifier (non-empty, not reserved `"w"`/`"n"`,
    /// and containing no `:`, `@`, or NUL).
    pub const fn assert_valid_action_id(id: &str) {
        let bytes = id.as_bytes();
        assert!(!bytes.is_empty(), "window action id must not be empty");
        assert!(
            !str_eq(id, "w") && !str_eq(id, "n"),
            "window action id must not collide with reserved prefixes `w` or `n`"
        );
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];
            assert!(
                b != b':' && b != b'@' && b != 0,
                "window action id must not contain reserved characters (`:`, `@`, NUL)"
            );
            i += 1;
        }
    }

    /// Assert that every entry in `items` is distinct.
    pub const fn assert_unique_str_slice(items: &[&str]) {
        let mut i = 0;
        while i < items.len() {
            let mut j = i + 1;
            while j < items.len() {
                assert!(
                    !str_eq(items[i], items[j]),
                    "duplicate dialog/window/widget/subdialog id"
                );
                j += 1;
            }
            i += 1;
        }
    }

    /// Assert that `dlg:<dialog_id>:<window_id>@zzz:<action_id>` fits within Telegram's
    /// 64-byte `callback_data` budget.
    pub const fn assert_callback_budget(dialog_id: &str, window_id: &str, action_id: &str) {
        let total = CALLBACK_FRAMING_BYTES + dialog_id.len() + window_id.len() + action_id.len();
        assert!(
            total <= TELEGRAM_MAX_CALLBACK_DATA_BYTES,
            "static dialog callback_data exceeds Telegram's 64-byte limit (including @zzz revision headroom)"
        );
    }

    /// Assert that a callback with `action_len` bytes on `(dialog_id, window_id)` fits within 64 bytes.
    pub const fn assert_callback_budget_len(dialog_id: &str, window_id: &str, action_len: usize) {
        let total = CALLBACK_FRAMING_BYTES + dialog_id.len() + window_id.len() + action_len;
        assert!(
            total <= TELEGRAM_MAX_CALLBACK_DATA_BYTES,
            "static dialog callback_data exceeds Telegram's 64-byte limit (including @zzz revision headroom)"
        );
    }

    /// Assert that attaching `Sub` inside `parent_id` fits within Telegram's 64-byte
    /// `callback_data` budget across all windows, widgets, and nested subdialogs of `Sub`.
    pub const fn assert_sub_fits<Sub: DialogSpec>(parent_id: &str) {
        assert_valid_strict_id(parent_id);
        assert_valid_strict_id(Sub::ID);
        let total = CALLBACK_FRAMING_BYTES
            + parent_id.len()
            + Sub::ID.len()
            + 1
            + Sub::MAX_WINDOW_ACTION_BYTES;
        assert!(
            total <= TELEGRAM_MAX_CALLBACK_DATA_BYTES,
            "nested subdialog callback_data exceeds Telegram's 64-byte limit (including @zzz revision headroom)"
        );
    }

    /// Fold an attached `Sub`'s namespaced worst-case suffix length into a parent's
    /// `MAX_WINDOW_ACTION_BYTES` accumulator.
    #[must_use]
    pub const fn max_suffix_with_sub<Sub: DialogSpec>(current_max: usize) -> usize {
        max_usize(
            current_max,
            Sub::ID.len() + 1 + Sub::MAX_WINDOW_ACTION_BYTES,
        )
    }

    /// Static worst-case action byte length for a `counter` widget (`w:<id>:dec` / `w:<id>:inc`).
    #[must_use]
    pub const fn counter_action_len(widget_id: &str) -> usize {
        // "w:" (2) + widget_id + ":inc" (4)
        2 + widget_id.len() + 4
    }

    /// Static worst-case action byte length for a `radio` or `select` widget (`w:<id>:pick:x`).
    #[must_use]
    pub const fn pick_widget_action_len(widget_id: &str) -> usize {
        // "w:" (2) + widget_id + ":pick:x" (7)
        2 + widget_id.len() + 7
    }

    /// Static worst-case action byte length for a `multiselect` widget (`w:<id>:tgl:x`, `w:<id>:done`).
    #[must_use]
    pub const fn multiselect_action_len(widget_id: &str) -> usize {
        // max(":tgl:x" = 6, ":done" = 5) = 6
        2 + widget_id.len() + 6
    }

    /// Static worst-case action byte length for a `paged_select` widget (`w:<id>:pick:x`, `w:<id>:prev`, `w:<id>:next`).
    #[must_use]
    pub const fn paged_select_action_len(widget_id: &str) -> usize {
        // max(":pick:x" = 7, ":prev" = 5, ":next" = 5) = 7
        2 + widget_id.len() + 7
    }
}
