//! Typed portable forms (`OmniFormSpec`, `#[derive(OmniForm)]`) and automatic step-by-step
//! linear form execution for Telegram.

use std::collections::BTreeMap;
use std::ptr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::runtime::OmniCtx;
use crate::ui::{
    OmniButton, OmniButtonStyle, OmniForm, OmniFormFieldKind, OmniRichText, OmniScreen,
};

/// Wire prefix reserved for internal Telegram linear-form inline buttons.
pub const FORM_ACTION_PREFIX: &str = "__of:";

/// Wire action ID for cancelling an active Telegram linear form.
pub const FORM_CANCEL_ACTION: &str = "__of:cancel";

/// Validation failure returned by [`OmniFormSpec::from_values`].
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FormValidationError {
    /// One form field failed parsing or validation.
    #[error("{message}")]
    InvalidField {
        /// Machine field identifier.
        field_id: &'static str,
        /// Localized human-readable validation message.
        message: String,
    },
}

/// Typed multi-channel form trait implemented by `#[derive(OmniForm)]`.
///
/// Compiles one Rust struct into:
/// - **Discord**: native Modals V2 (`TextInput` + `StringSelect`)
/// - **Web**: structured JSON form schema (`<input>`, `<textarea>`, `<select>`)
/// - **Telegram**: automatic step-by-step prompt flow with inline buttons (`Select`, `Skip`, `Cancel`)
pub trait OmniFormSpec: Sized {
    /// Stable form identifier echoed on submission.
    const FORM_ID: &'static str;

    /// Build a localized [`OmniForm`] descriptor for the current turn context.
    fn build_form(ctx: &OmniCtx) -> OmniForm;

    /// Validate a single field during Telegram step-by-step entry.
    fn validate_field(field_id: &str, raw: Option<&str>, ctx: &OmniCtx) -> Result<(), String>;

    /// Parse and validate all submitted values into `Self`.
    fn from_values(
        values: &BTreeMap<String, String>,
        ctx: &OmniCtx,
    ) -> Result<Self, FormValidationError>;
}

/// Where an active linear form was launched from, so completion routes back cleanly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FormOrigin {
    /// Opened by a top-level command or bot handler.
    Bot,
    /// Opened from inside an active [`crate::dialog::OmniDialog`].
    Dialog {
        /// Originating dialog ID.
        dialog_id: String,
    },
}

/// Parsed Telegram linear-form button callback action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingFormAction {
    /// Cancel the form.
    Cancel,
    /// Skip an optional field at `field_index`.
    Skip(usize),
    /// Select option `option_index` for field `field_index`.
    Select {
        /// Field step index.
        field_index: usize,
        /// Selected option index.
        option_index: usize,
    },
}

/// Encode a Telegram `Select` option button action ID.
#[must_use]
pub fn encode_select_action(field_index: usize, option_index: usize) -> String {
    format!("{FORM_ACTION_PREFIX}s:{field_index}:{option_index}")
}

/// Encode a Telegram `Skip` button action ID.
#[must_use]
pub fn encode_skip_action(field_index: usize) -> String {
    format!("{FORM_ACTION_PREFIX}k:{field_index}")
}

/// Parse an internal Telegram linear-form callback action ID, if it belongs to the form runner.
#[must_use]
pub fn parse_form_action(action_id: &str) -> Option<PendingFormAction> {
    if action_id == FORM_CANCEL_ACTION {
        return Some(PendingFormAction::Cancel);
    }
    let rest = action_id.strip_prefix(FORM_ACTION_PREFIX)?;
    if let Some(idx_str) = rest.strip_prefix("k:") {
        let idx = idx_str.parse::<usize>().ok()?;
        return Some(PendingFormAction::Skip(idx));
    }
    if let Some(sel) = rest.strip_prefix("s:") {
        let (f_str, o_str) = sel.split_once(':')?;
        let field_index = f_str.parse::<usize>().ok()?;
        let option_index = o_str.parse::<usize>().ok()?;
        return Some(PendingFormAction::Select {
            field_index,
            option_index,
        });
    }
    None
}

/// Persisted state of an in-progress Telegram linear form step sequence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingFormState {
    /// Portable form schema being collected.
    pub form: OmniForm,
    /// Zero-based index of the field currently being prompted.
    pub field_index: usize,
    /// Field values collected so far.
    pub values: BTreeMap<String, String>,
    /// Where the form was opened from.
    pub origin: FormOrigin,
    /// Validation error from the previous attempt on the current field, if any.
    #[serde(default)]
    pub step_error: Option<String>,
}

impl PendingFormState {
    /// Start collecting `form` from field `0`.
    #[must_use]
    pub fn start(form: OmniForm, origin: FormOrigin) -> Self {
        Self {
            form,
            field_index: 0,
            values: BTreeMap::new(),
            origin,
            step_error: None,
        }
    }

    /// Render the current field step as a portable [`OmniScreen`] for Telegram inline delivery.
    #[must_use]
    pub fn render_step_screen(&self, ctx: &OmniCtx) -> Option<OmniScreen> {
        let field = self.form.fields.get(self.field_index)?;
        let title = format!(
            "{} ({}/{})",
            self.form.title,
            self.field_index + 1,
            self.form.fields.len()
        );
        let mut body = OmniRichText::new();
        if let Some(err) = &self.step_error {
            body = body.push_bold(err).push_newline().push_newline();
        }
        let prompt_key = match &field.kind {
            OmniFormFieldKind::Select { .. } => "omni.form.choose_prompt",
            OmniFormFieldKind::ShortText | OmniFormFieldKind::MultilineText => {
                "omni.form.step_prompt"
            }
        };
        body = body.push_plain(ctx.t_args(prompt_key, &[("label", &field.label)]));
        if let Some(ph) = &field.placeholder {
            body = body.push_newline().push_italic(ph);
        }
        if !field.required {
            body = body
                .push_newline()
                .push_italic(ctx.t("omni.form.optional_hint"));
        }

        let mut screen = OmniScreen::new(title, body);
        if let OmniFormFieldKind::Select { options } = &field.kind {
            for chunk in options.chunks(3) {
                let row: Vec<OmniButton> = chunk
                    .iter()
                    .enumerate()
                    .map(|(offset, opt)| {
                        let opt_idx = options
                            .iter()
                            .position(|o| ptr::eq(o, opt))
                            .unwrap_or(offset);
                        OmniButton::primary(
                            encode_select_action(self.field_index, opt_idx),
                            opt.label.clone(),
                        )
                    })
                    .collect();
                screen = screen.row(row);
            }
        }

        let mut controls = Vec::new();
        if !field.required {
            controls.push(OmniButton::styled(
                OmniButtonStyle::Secondary,
                encode_skip_action(self.field_index),
                ctx.t("omni.form.skip"),
            ));
        }
        controls.push(OmniButton::styled(
            OmniButtonStyle::Danger,
            FORM_CANCEL_ACTION,
            ctx.t("omni.form.cancel"),
        ));
        screen = screen.row(controls);
        Some(screen)
    }
}
