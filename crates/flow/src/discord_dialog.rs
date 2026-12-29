//! Persistent live-message Discord dialogs built on Components V2 and Modals V2,
//! sharing Relega's unified 9-widget engine ([`crate::widgets`]), nested subdialog stack,
//! and typed [`DiscordDialogForm`] parity.
//!
//! Provides:
//! - Revision-fenced [`DiscordDialogSession`] (`@<rev>` stale-button protection) with
//!   persisted [`PortableWidgetStore`] and nested [`DiscordSubdialogFrame`] stack
//! - [`DiscordDialogScreen`] rendering directly into Components V2 (`IS_COMPONENTS_V2`)
//!   with `Container` / `Section` / `ActionRow` / `StringSelect` and `ephemeral` / `public` flags
//! - [`render_widgets_to_discord_v2`] projecting all 9 portable widgets (`counter`, `radio`,
//!   `multiselect`, `select`, `paged_select`, `pager`, `list_group`, `calendar`, `custom`)
//!   into Discord Components V2 trees obeying Discord's 5-buttons-per-row and 40-component caps
//! - [`DiscordDialogForm`] rendering typed forms to Discord Modals V2 (`Label` + `TextInput` /
//!   `StringSelect`) and validating submitted modal payloads
//! - Persistent checkpointing to any `relega-storage::KeyValueStore`

use std::collections::BTreeMap;

use relega_discord_types::components::{
    ActionRowChild, ContainerChild, MessageComponent, ModalComponent, ModalLabelChild, action_row,
    button, container, modal, modal_label, modal_text_input, text_display, validate_v2_tree,
};
use relega_discord_types::models::{
    ButtonStyleTypes, MessageComponentTypes, ModalInteractionCallbackRequest,
    StringSelectComponentForMessageRequest, StringSelectComponentForModalRequest,
    StringSelectOptionForRequest, TextInputStyleTypes,
};
use relega_discord_types::{MessageFlags, MessageId};
use relega_storage::{KeyValueStore, StorageError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::widgets::{
    PortableButtonStyle, PortableSelectItem, PortableWidgetButton, PortableWidgetLabels,
    PortableWidgetSet, PortableWidgetStore,
};

/// Saved caller frame pushed when entering a nested subdialog on Discord.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordSubdialogFrame {
    /// Parent dialog identifier.
    pub dialog_id: String,
    /// Parent step serialized as JSON.
    pub step_json: Value,
    /// Parent state serialized as JSON.
    pub state_json: Value,
    /// Parent widget store snapshot restored on subdialog completion.
    #[serde(default)]
    pub widgets: PortableWidgetStore,
}

/// Serialized live-message Discord dialog session stored in a [`KeyValueStore`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordDialogSession<Step, State> {
    /// Dialog identifier prefix (matches `discord_dialog!` `id`).
    pub dialog_id: String,
    /// Current active step.
    pub step: Step,
    /// User-defined serializable dialog state.
    pub state: State,
    /// Monotonic revision number embedded as `@<rev>` in every rendered button `custom_id`.
    pub rev: u64,
    /// Whether messages for this session are ephemeral (`MessageFlags::EPHEMERAL`).
    pub ephemeral: bool,
    /// Active live message ID being edited in place (once sent).
    pub message_id: Option<MessageId>,
    /// Persisted state for all 9 managed widgets inside this dialog.
    #[serde(default)]
    pub widgets: PortableWidgetStore,
    /// Stack of suspended caller dialog frames for nested subdialogs.
    #[serde(default)]
    pub subdialogs: Vec<DiscordSubdialogFrame>,
}

impl<Step, State> DiscordDialogSession<Step, State> {
    /// Start a new revision-1 dialog session.
    #[must_use]
    pub fn start(
        dialog_id: impl Into<String>,
        initial_step: Step,
        initial_state: State,
        ephemeral: bool,
    ) -> Self {
        Self {
            dialog_id: dialog_id.into(),
            step: initial_step,
            state: initial_state,
            rev: 1,
            ephemeral,
            message_id: None,
            widgets: PortableWidgetStore::new(),
            subdialogs: Vec::new(),
        }
    }

    /// Verify that an incoming button revision matches the current live screen.
    #[must_use]
    pub const fn check_revision(&self, incoming_rev: u64) -> bool {
        incoming_rev == self.rev
    }

    /// Advance the session to `next_step`, bumping `@<rev>` so previous buttons become stale.
    pub fn transition_to(&mut self, next_step: Step) {
        self.step = next_step;
        self.rev = self.rev.saturating_add(1);
    }

    /// Bump `@<rev>` in place without switching steps (for example after a widget mutation).
    pub fn bump_revision(&mut self) {
        self.rev = self.rev.saturating_add(1);
    }

    /// Compute the [`MessageFlags`] for this session (`IS_COMPONENTS_V2` plus optional `EPHEMERAL`).
    #[must_use]
    pub const fn message_flags(&self) -> MessageFlags {
        if self.ephemeral {
            MessageFlags::IS_COMPONENTS_V2.union(MessageFlags::EPHEMERAL)
        } else {
            MessageFlags::IS_COMPONENTS_V2
        }
    }

    /// Push the current dialog snapshot onto the nested subdialog stack and transition to a
    /// child dialog `(child_dialog_id, child_step, child_state)`.
    pub fn push_subdialog(
        &mut self,
        child_dialog_id: impl Into<String>,
        child_step: Step,
        child_state: State,
    ) -> Result<(), DiscordDialogError>
    where
        Step: Serialize,
        State: Serialize,
    {
        let frame = DiscordSubdialogFrame {
            dialog_id: self.dialog_id.clone(),
            step_json: serde_json::to_value(&self.step)?,
            state_json: serde_json::to_value(&self.state)?,
            widgets: self.widgets.clone(),
        };
        self.subdialogs.push(frame);
        self.dialog_id = child_dialog_id.into();
        self.step = child_step;
        self.state = child_state;
        self.widgets = PortableWidgetStore::new();
        self.rev = self.rev.saturating_add(1);
        Ok(())
    }

    /// Pop the most recent parent frame from the nested subdialog stack, restoring its
    /// `dialog_id`, `step`, `state`, and `widgets` while advancing `@<rev>`.
    pub fn pop_subdialog(&mut self) -> Result<bool, DiscordDialogError>
    where
        Step: DeserializeOwned,
        State: DeserializeOwned,
    {
        let Some(frame) = self.subdialogs.pop() else {
            return Ok(false);
        };
        self.dialog_id = frame.dialog_id;
        self.step = serde_json::from_value(frame.step_json)?;
        self.state = serde_json::from_value(frame.state_json)?;
        self.widgets = frame.widgets;
        self.rev = self.rev.saturating_add(1);
        Ok(true)
    }

    /// Current nested subdialog depth (`0` at root dialog).
    #[must_use]
    pub const fn subdialog_depth(&self) -> usize {
        self.subdialogs.len()
    }
}

/// Options controlling how [`render_widgets_to_discord_v2`] maps widgets into Components V2.
#[derive(Clone, Debug)]
pub struct DiscordWidgetRenderOptions {
    /// Prefer native Discord `StringSelect` menus for `Radio` and `MultiSelect` widgets
    /// (default: `true`; dramatically reduces component count inside the 40-component V2 cap).
    pub prefer_string_select: bool,
    /// Optional Discord Components V2 container accent color (`0xRRGGBB`).
    pub accent_color: Option<u32>,
}

impl Default for DiscordWidgetRenderOptions {
    fn default() -> Self {
        Self {
            prefer_string_select: true,
            accent_color: None,
        }
    }
}

/// Render a [`PortableWidgetSet`] into Discord Components V2 [`ContainerChild`] rows
/// (`ActionRow` with buttons chunked to Discord's 5-per-row cap and native `StringSelect` menus).
#[must_use]
pub fn render_widgets_to_discord_children(
    dialog_id: &str,
    rev: u64,
    widgets: &PortableWidgetSet,
    store: &PortableWidgetStore,
    labels: &PortableWidgetLabels,
    options: &DiscordWidgetRenderOptions,
) -> Vec<ContainerChild> {
    let mut children = Vec::new();
    let mut noop_counter = 0_u32;

    for widget in widgets.widgets() {
        let view = widget.render(dialog_id, rev, store, labels);
        if options.prefer_string_select && !view.select_menus.is_empty() {
            for menu in view.select_menus {
                let select_opts: Vec<StringSelectOptionForRequest> = menu
                    .options
                    .into_iter()
                    .take(25)
                    .map(|(value, label, is_default)| StringSelectOptionForRequest {
                        default: is_default.then_some(true),
                        description: None,
                        emoji: None,
                        label,
                        value,
                    })
                    .collect();
                let select_comp = StringSelectComponentForMessageRequest {
                    custom_id: menu.custom_id,
                    disabled: None,
                    id: None,
                    max_values: Some(i64::from(menu.max_values)),
                    min_values: Some(i64::from(menu.min_values)),
                    options: select_opts,
                    placeholder: Some(menu.placeholder),
                    required: None,
                    r#type: MessageComponentTypes::StringSelect,
                };
                children.push(ContainerChild::ActionRow(action_row(vec![
                    ActionRowChild::StringSelect(select_comp),
                ])));
            }
            continue;
        }

        for row in view.rows {
            // Discord caps each ActionRow at 5 buttons; wrap wider rows (such as 7-column calendars)
            // into compact sub-rows while preserving every active button.
            for chunk in row.chunks(5) {
                let mut btns = Vec::with_capacity(chunk.len());
                for b in chunk {
                    match b {
                        PortableWidgetButton::Action {
                            action_id,
                            label,
                            style,
                        } => {
                            let dc_style = match style {
                                PortableButtonStyle::Primary => ButtonStyleTypes::Primary,
                                PortableButtonStyle::Secondary => ButtonStyleTypes::Secondary,
                                PortableButtonStyle::Success => ButtonStyleTypes::Success,
                            };
                            btns.push(ActionRowChild::Button(button(
                                dc_style,
                                action_id.clone(),
                                label.clone(),
                            )));
                        }
                        PortableWidgetButton::Noop { label } => {
                            noop_counter = noop_counter.saturating_add(1);
                            let mut disabled = button(
                                ButtonStyleTypes::Secondary,
                                format!("{dialog_id}:__noop:{noop_counter}@{rev}"),
                                if label.trim().is_empty() {
                                    String::from("·")
                                } else {
                                    label.clone()
                                },
                            );
                            disabled.disabled = Some(true);
                            btns.push(ActionRowChild::Button(disabled));
                        }
                    }
                }
                if !btns.is_empty() {
                    children.push(ContainerChild::ActionRow(action_row(btns)));
                }
            }
        }
    }
    children
}

/// Render a headline markdown body + [`PortableWidgetSet`] into a validated Discord Components V2
/// [`DiscordDialogScreen`] wrapped in a `Container`.
pub fn render_widgets_to_discord_v2<Step, State>(
    session: &DiscordDialogSession<Step, State>,
    markdown_body: impl Into<String>,
    widgets: &PortableWidgetSet,
    labels: &PortableWidgetLabels,
    options: &DiscordWidgetRenderOptions,
) -> Result<DiscordDialogScreen, DiscordDialogError> {
    let mut children = vec![ContainerChild::TextDisplay(text_display(markdown_body))];
    children.extend(render_widgets_to_discord_children(
        &session.dialog_id,
        session.rev,
        widgets,
        &session.widgets,
        labels,
        options,
    ));
    DiscordDialogScreen::new(
        session,
        vec![MessageComponent::Container(container(
            children,
            options.accent_color.map(i64::from),
        ))],
    )
}

/// Field kind supported by [`DiscordDialogForm`] (Modals V2 `Label` children).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiscordFormFieldKind {
    /// Single-line text input.
    ShortText,
    /// Multi-line paragraph text input.
    Paragraph,
    /// Native Modals V2 `StringSelect` inside a `Label` (1..=25 options).
    Select {
        /// Selectable choices.
        options: Vec<PortableSelectItem>,
    },
}

/// One typed field inside [`DiscordDialogForm`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordFormField {
    /// Field custom ID inside the modal submission payload.
    pub id: String,
    /// Visible Modals V2 label (`<= 45` chars).
    pub label: String,
    /// Optional helper placeholder.
    pub placeholder: Option<String>,
    /// Whether non-empty input is required.
    pub required: bool,
    /// Input control type.
    pub kind: DiscordFormFieldKind,
}

/// Typed Discord Modals V2 form parity (`DialogForm` equivalent for `discord_dialog!`).
///
/// Builds a Discord Modals V2 (`Label` + `TextInput` / `StringSelect`) request and parses +
/// validates submitted `ModalSubmit` component trees back into field maps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscordDialogForm {
    /// Modal `custom_id` (typically `<dialog_id>:form:<form_id>@<rev>`).
    pub custom_id: String,
    /// Modal title (`<= 45` chars).
    pub title: String,
    /// Up to 5 fields (Discord modal limit).
    pub fields: Vec<DiscordFormField>,
}

impl DiscordDialogForm {
    /// Start building a Discord Modals V2 form.
    #[must_use]
    pub fn new(custom_id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            custom_id: custom_id.into(),
            title: title.into(),
            fields: Vec::new(),
        }
    }

    /// Append a short or multiline text field.
    #[must_use]
    pub fn text_field(
        mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        required: bool,
        paragraph: bool,
    ) -> Self {
        self.fields.push(DiscordFormField {
            id: id.into(),
            label: label.into(),
            placeholder: None,
            required,
            kind: if paragraph {
                DiscordFormFieldKind::Paragraph
            } else {
                DiscordFormFieldKind::ShortText
            },
        });
        self
    }

    /// Append a Modals V2 `StringSelect` field.
    #[must_use]
    pub fn select_field(
        mut self,
        id: impl Into<String>,
        label: impl Into<String>,
        required: bool,
        options: Vec<PortableSelectItem>,
    ) -> Self {
        self.fields.push(DiscordFormField {
            id: id.into(),
            label: label.into(),
            placeholder: None,
            required,
            kind: DiscordFormFieldKind::Select { options },
        });
        self
    }

    /// Render this form into a Discord Modals V2 [`ModalInteractionCallbackRequest`].
    #[must_use]
    pub fn to_modal_request(&self) -> ModalInteractionCallbackRequest {
        let components: Vec<ModalComponent> = self
            .fields
            .iter()
            .take(5)
            .map(|f| {
                let child = match &f.kind {
                    DiscordFormFieldKind::ShortText => {
                        let mut input =
                            modal_text_input(f.id.clone(), TextInputStyleTypes::Short, f.required);
                        input.placeholder.clone_from(&f.placeholder);
                        ModalLabelChild::TextInput(input)
                    }
                    DiscordFormFieldKind::Paragraph => {
                        let mut input = modal_text_input(
                            f.id.clone(),
                            TextInputStyleTypes::Paragraph,
                            f.required,
                        );
                        input.placeholder.clone_from(&f.placeholder);
                        ModalLabelChild::TextInput(input)
                    }
                    DiscordFormFieldKind::Select { options } => {
                        let select_opts: Vec<StringSelectOptionForRequest> = options
                            .iter()
                            .take(25)
                            .map(|opt| StringSelectOptionForRequest {
                                default: None,
                                description: None,
                                emoji: None,
                                label: opt.label.clone(),
                                value: opt.id.clone(),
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
                };
                ModalComponent::Label(modal_label(f.label.clone(), None, child))
            })
            .collect();
        modal(self.custom_id.clone(), self.title.clone(), components)
    }

    /// Extract and validate field values from a Discord `ModalSubmit` `data.components` slice
    /// (supports both Modals V2 `Label` (`type: 18`) and legacy `ActionRow` (`type: 1`) payloads).
    pub fn parse_submission(
        &self,
        modal_components: &[Value],
    ) -> Result<BTreeMap<String, String>, DiscordDialogError> {
        let mut raw_values = BTreeMap::new();
        for comp in modal_components {
            // Modals V2 Label (`type: 18`) wraps a single `component`.
            if let Some(inner) = comp.get("component") {
                extract_modal_control(inner, &mut raw_values);
            }
            // Legacy ActionRow (`type: 1`) wraps `components: [...]`.
            if let Some(arr) = comp.get("components").and_then(Value::as_array) {
                for inner in arr {
                    extract_modal_control(inner, &mut raw_values);
                }
            }
        }

        let mut validated = BTreeMap::new();
        for f in &self.fields {
            let val = raw_values
                .get(&f.id)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            match val {
                None if f.required => {
                    return Err(DiscordDialogError::FormValidation {
                        field: f.id.clone(),
                        reason: String::from("required field is missing"),
                    });
                }
                None => {}
                Some(v) => {
                    if let DiscordFormFieldKind::Select { options } = &f.kind
                        && !options.iter().any(|o| o.id == v)
                    {
                        return Err(DiscordDialogError::FormValidation {
                            field: f.id.clone(),
                            reason: format!("invalid select value `{v}`"),
                        });
                    }
                    let _ = validated.insert(f.id.clone(), v);
                }
            }
        }
        Ok(validated)
    }
}

fn extract_modal_control(ctrl: &Value, out: &mut BTreeMap<String, String>) {
    let Some(cid) = ctrl.get("custom_id").and_then(Value::as_str) else {
        return;
    };
    if let Some(val) = ctrl.get("value").and_then(Value::as_str) {
        let _ = out.insert(cid.to_owned(), val.to_owned());
    } else if let Some(first) = ctrl
        .get("values")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
    {
        let _ = out.insert(cid.to_owned(), first.to_owned());
    }
}

/// Rendered Discord Components V2 screen produced by a dialog step.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscordDialogScreen {
    /// Components V2 layout tree (`Container` / `Section` / `ActionRow` / `TextDisplay`).
    pub components: Vec<MessageComponent>,
    /// Message flags (`IS_COMPONENTS_V2` and optionally `EPHEMERAL`).
    pub flags: MessageFlags,
}

impl DiscordDialogScreen {
    /// Build a validated Components V2 screen for `session`.
    pub fn new<Step, State>(
        session: &DiscordDialogSession<Step, State>,
        components: Vec<MessageComponent>,
    ) -> Result<Self, DiscordDialogError> {
        let _ =
            validate_v2_tree(&components).map_err(|_| DiscordDialogError::InvalidComponentTree)?;
        Ok(Self {
            components,
            flags: session.message_flags(),
        })
    }
}

/// Outcome of stepping a live-message Discord dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum DiscordDialogTransition<Output> {
    /// Update the live message in place with a freshly rendered Components V2 screen.
    Render(DiscordDialogScreen),
    /// Open a native Discord Modals V2 form (`modal_step`) without abandoning the live message.
    ShowModal(ModalInteractionCallbackRequest),
    /// Reject a stale button click (`incoming_rev != session.rev`) and re-render current screen.
    StaleRevision {
        /// Expected live revision.
        expected: u64,
        /// Stale revision carried by the clicked component.
        got: u64,
    },
    /// Finish the dialog and emit final screen + typed output.
    Complete {
        /// Final Components V2 summary screen.
        screen: DiscordDialogScreen,
        /// Completed typed dialog output.
        output: Output,
    },
}

/// Errors returned by [`DiscordDialogStore`], form validation, or screen validation.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DiscordDialogError {
    /// Components V2 tree violated Discord limits (>40 components, >4000 chars, etc.).
    #[error("Discord dialog screen violated Components V2 limits")]
    InvalidComponentTree,
    /// Submitted Modals V2 form failed field validation.
    #[error("Discord dialog form field `{field}` invalid: {reason}")]
    FormValidation {
        /// Field identifier.
        field: String,
        /// Failure detail.
        reason: String,
    },
    /// Underlying key-value persistence error.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// Session JSON encoding/decoding failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Persistent session store for live Discord dialogs over any [`KeyValueStore`].
#[derive(Clone, Debug)]
pub struct DiscordDialogStore<S> {
    store: S,
    prefix: String,
}

impl<S: KeyValueStore> DiscordDialogStore<S> {
    /// Wrap a [`KeyValueStore`] under a namespace prefix (e.g. `"discord:dialog"`).
    #[must_use]
    pub fn new(store: S, prefix: impl Into<String>) -> Self {
        Self {
            store,
            prefix: prefix.into(),
        }
    }

    fn key(&self, session_key: &str) -> String {
        format!("{}:{session_key}", self.prefix)
    }

    /// Save a [`DiscordDialogSession`] checkpoint.
    pub async fn save<Step: Serialize, State: Serialize>(
        &self,
        session_key: &str,
        session: &DiscordDialogSession<Step, State>,
    ) -> Result<(), DiscordDialogError> {
        let bytes = serde_json::to_vec(session)?;
        let _ = self.store.set(&self.key(session_key), &bytes, None).await?;
        Ok(())
    }

    /// Load a previously saved [`DiscordDialogSession`].
    pub async fn load<Step: DeserializeOwned, State: DeserializeOwned>(
        &self,
        session_key: &str,
    ) -> Result<Option<DiscordDialogSession<Step, State>>, DiscordDialogError> {
        let Some(bytes) = self.store.get(&self.key(session_key)).await? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    /// Delete a completed or cancelled dialog session.
    pub async fn delete(&self, session_key: &str) -> Result<bool, DiscordDialogError> {
        Ok(self.store.delete(&self.key(session_key)).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::PortableWidget;
    use pretty_assertions::assert_eq;
    use relega_storage::MemoryStore;
    use serde_json::json;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    enum Step {
        Choose,
        Promo,
        Confirm,
    }

    #[tokio::test]
    async fn session_fences_revisions_subdialogs_widgets_and_forms_across_reloads() {
        let store = DiscordDialogStore::new(MemoryStore::default(), "test:dd");
        let mut sess =
            DiscordDialogSession::start("order", Step::Choose, String::from("latte"), true);
        assert!(sess.check_revision(1));
        assert!(!sess.check_revision(2));
        assert!(
            sess.message_flags()
                .contains(MessageFlags::IS_COMPONENTS_V2)
        );
        assert!(sess.message_flags().contains(MessageFlags::EPHEMERAL));

        // 1. Unified widgets render cleanly to Discord Components V2 (Container + ActionRow + StringSelect)
        let widgets = PortableWidgetSet::new()
            .push(PortableWidget::Counter {
                id: String::from("qty"),
                min: 1,
                max: 9,
                step: 1,
                initial: 1,
            })
            .push(PortableWidget::Radio {
                id: String::from("size"),
                items: vec![
                    PortableSelectItem::new("m", "Medium"),
                    PortableSelectItem::new("l", "Large"),
                ],
                default: Some(String::from("m")),
                placeholder: Some(String::from("Cup size")),
            })
            .push(PortableWidget::MultiSelect {
                id: String::from("extras"),
                items: vec![
                    PortableSelectItem::new("oat", "Oat milk"),
                    PortableSelectItem::new("shot", "Extra shot"),
                ],
                min_selected: 0,
                max_selected: Some(2),
                placeholder: Some(String::from("Extras")),
            });
        let labels = PortableWidgetLabels::default();
        let screen = render_widgets_to_discord_v2(
            &sess,
            "Configure your **latte**",
            &widgets,
            &labels,
            &DiscordWidgetRenderOptions {
                prefer_string_select: true,
                accent_color: Some(0x58_65F2),
            },
        )
        .expect("valid v2 widget screen");
        assert_eq!(screen.components.len(), 1);

        // Apply widget click & menu select
        let _ = widgets.handle_action("order", 1, "order:w:qty:inc@1", &[], &mut sess.widgets);
        let _ = widgets.handle_action(
            "order",
            1,
            "order:w:size:menu@1",
            &[String::from("l")],
            &mut sess.widgets,
        );
        assert_eq!(sess.widgets.counter("qty", 1), 2);
        assert_eq!(sess.widgets.radio("size"), Some("l"));

        // 2. Nested subdialog push & pop preserves parent state + widget store
        sess.push_subdialog("promo", Step::Promo, String::from("VIP10"))
            .expect("push subdialog");
        assert_eq!(sess.subdialog_depth(), 1);
        assert_eq!(sess.dialog_id, "promo");
        assert_eq!(sess.rev, 2);
        assert!(sess.pop_subdialog().expect("pop subdialog"));
        assert_eq!(sess.dialog_id, "order");
        assert_eq!(sess.step, Step::Choose);
        assert_eq!(sess.widgets.counter("qty", 1), 2);
        assert_eq!(sess.rev, 3);

        // 3. DiscordDialogForm Modals V2 request & submission validation
        let form = DiscordDialogForm::new("order:form:note@3", "Order Note")
            .text_field("note", "Delivery Note", true, true)
            .select_field(
                "speed",
                "Speed",
                true,
                vec![
                    PortableSelectItem::new("std", "Standard"),
                    PortableSelectItem::new("exp", "Express"),
                ],
            );
        let req = form.to_modal_request();
        assert_eq!(req.data.custom_id, "order:form:note@3");
        let parsed = form
            .parse_submission(&[
                json!({ "type": 18, "component": { "type": 4, "custom_id": "note", "value": "Ring bell" } }),
                json!({ "type": 18, "component": { "type": 3, "custom_id": "speed", "values": ["exp"] } }),
            ])
            .expect("valid form");
        assert_eq!(parsed.get("note").map(String::as_str), Some("Ring bell"));
        assert_eq!(parsed.get("speed").map(String::as_str), Some("exp"));

        // 4. Persistence across reload
        sess.transition_to(Step::Confirm);
        store.save("guild:1:user:2", &sess).await.expect("save");
        let loaded: DiscordDialogSession<Step, String> = store
            .load("guild:1:user:2")
            .await
            .expect("load")
            .expect("present");
        assert_eq!(loaded, sess);
    }
}
