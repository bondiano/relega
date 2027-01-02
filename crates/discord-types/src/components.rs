//! Discord API v10 component limits, typed Components V2 / Modals V2 aliases,
//! ergonomic builders, and compile-time/runtime validation helpers.
//!
//! Used by both `relega-macros` (`const` assertions in `SlashCommands`, `CustomId`,
//! `DiscordModal`, `ui!`, `embed!`, `discord_dialog!`) and runtime validators.
//!
//! Invalid component nesting (such as placing a `Container` inside another `Container`)
//! is unrepresentable in the type system: [`ContainerChild`] only accepts valid child
//! components, while top-level [`MessageComponent`] accepts `Container` via [`container`].

use alloc::string::String;
use alloc::vec::Vec;

use crate::models::{
    ActionRowComponentForMessageRequest, ActionRowComponentForMessageRequestComponentsItemUnion,
    BaseCreateMessageCreateRequestComponentsItemUnion, ButtonComponentForMessageRequest,
    ButtonStyleTypes, ContainerComponentForMessageRequest,
    ContainerComponentForMessageRequestComponentsItemUnion, InteractionCallbackTypes,
    LabelComponentForModalRequest, LabelComponentForModalRequestComponentUnion,
    MessageComponentSeparatorSpacingSize, MessageComponentTypes, ModalInteractionCallbackRequest,
    ModalInteractionCallbackRequestData, ModalInteractionCallbackRequestDataComponentsItemUnion,
    SectionComponentForMessageRequest, SectionComponentForMessageRequestAccessoryUnion,
    SeparatorComponentForMessageRequest, TextDisplayComponentForMessageRequest,
    TextInputComponentForModalRequest, TextInputStyleTypes,
};

/// Top-level message component (supports Components V2 `Container`, `Section`, `TextDisplay`, etc.).
pub type MessageComponent = BaseCreateMessageCreateRequestComponentsItemUnion;
/// Child allowed inside a Components V2 `Container` (forbids nested `Container`).
pub type ContainerChild = ContainerComponentForMessageRequestComponentsItemUnion;
/// Child allowed inside an `ActionRow` (buttons and select menus).
pub type ActionRowChild = ActionRowComponentForMessageRequestComponentsItemUnion;
/// Accessory attached to the right side of a Components V2 `Section` (`Button` or `Thumbnail`).
pub type SectionAccessory = SectionComponentForMessageRequestAccessoryUnion;
/// Top-level component inside a Discord Modal (V2 `Label`, `TextDisplay`, or V1 `ActionRow`).
pub type ModalComponent = ModalInteractionCallbackRequestDataComponentsItemUnion;
/// Interactive control nested inside a Modals V2 `Label`.
pub type ModalLabelChild = LabelComponentForModalRequestComponentUnion;

/// Maximum UTF-8 character length of a component or modal `custom_id`.
pub const MAX_CUSTOM_ID_LEN: usize = 100;
/// Maximum total number of components in a Components V2 message tree.
pub const MAX_V2_COMPONENTS: usize = 40;
/// Maximum top-level `ActionRow`s in a legacy Components V1 message.
pub const MAX_V1_ACTION_ROWS: usize = 5;
/// Maximum buttons inside one `ActionRow`.
pub const MAX_ACTION_ROW_BUTTONS: usize = 5;
/// Maximum options inside one `StringSelect` menu.
pub const MAX_SELECT_OPTIONS: usize = 25;
/// Maximum title length of a Discord modal.
pub const MAX_MODAL_TITLE_LEN: usize = 45;
/// Maximum label length on a modal `Label` / `TextInput`.
pub const MAX_MODAL_LABEL_LEN: usize = 45;
/// Maximum description length on a modal `Label`.
pub const MAX_MODAL_DESCRIPTION_LEN: usize = 100;
/// Maximum top-level components in a V1 modal (`ActionRow`s).
pub const MAX_V1_MODAL_ROWS: usize = 5;
/// Maximum plain message `content` length for bots.
pub const MAX_MESSAGE_CONTENT_LEN: usize = 2_000;
/// Maximum combined `TextDisplay` character length across a Components V2 message.
pub const MAX_V2_TEXT_DISPLAY_LEN: usize = 4_000;
/// Maximum number of embeds in one message.
pub const MAX_EMBEDS_PER_MESSAGE: usize = 10;
/// Maximum combined characters across all embeds in one message.
pub const MAX_EMBED_TOTAL_LEN: usize = 6_000;
/// Maximum embed title length.
pub const MAX_EMBED_TITLE_LEN: usize = 256;
/// Maximum embed description length.
pub const MAX_EMBED_DESCRIPTION_LEN: usize = 4_096;
/// Maximum fields in one embed.
pub const MAX_EMBED_FIELDS: usize = 25;
/// Maximum length of an application command name.
pub const MAX_COMMAND_NAME_LEN: usize = 32;
/// Maximum length of an application command or option description.
pub const MAX_COMMAND_DESCRIPTION_LEN: usize = 100;
/// Maximum options on a slash command or subcommand.
pub const MAX_COMMAND_OPTIONS: usize = 25;
/// Maximum static choices on a slash command option.
pub const MAX_COMMAND_CHOICES: usize = 25;
/// Hard Discord deadline (in milliseconds) to acknowledge an interaction.
pub const INTERACTION_ACK_DEADLINE_MS: u64 = 3_000;
/// Lifetime (in seconds) of a Discord interaction follow-up token (15 minutes).
pub const INTERACTION_TOKEN_TTL_SECS: u64 = 900;

/// Validate a Discord slash command or option name (`1..=32` chars, lowercase ASCII/Unicode
/// letters, digits, `-`, and `_`, no whitespace or uppercase ASCII).
#[must_use]
pub const fn is_valid_command_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_COMMAND_NAME_LEN {
        return false;
    }
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii() {
            let ok = b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_';
            if !ok {
                return false;
            }
        }
        i += 1;
    }
    true
}

/// Validate a Discord component/modal `custom_id` (`1..=100` chars).
#[must_use]
pub const fn is_valid_custom_id(id: &str) -> bool {
    let len = id.len();
    len >= 1 && len <= MAX_CUSTOM_ID_LEN
}

/// Build a Components V2 `TextDisplay` component.
#[must_use]
pub fn text_display(content: impl Into<String>) -> TextDisplayComponentForMessageRequest {
    TextDisplayComponentForMessageRequest {
        content: content.into(),
        id: None,
        r#type: MessageComponentTypes::TextDisplay,
    }
}

/// Build a Components V2 `Separator` component.
#[must_use]
pub const fn separator(
    divider: bool,
    spacing: MessageComponentSeparatorSpacingSize,
) -> SeparatorComponentForMessageRequest {
    SeparatorComponentForMessageRequest {
        divider: Some(divider),
        id: None,
        spacing: Some(spacing),
        r#type: MessageComponentTypes::Separator,
    }
}

/// Build an interactive button carrying a `custom_id`.
#[must_use]
pub fn button(
    style: ButtonStyleTypes,
    custom_id: impl Into<String>,
    label: impl Into<String>,
) -> ButtonComponentForMessageRequest {
    ButtonComponentForMessageRequest {
        custom_id: Some(custom_id.into()),
        disabled: None,
        emoji: None,
        id: None,
        label: Some(label.into()),
        sku_id: None,
        style,
        r#type: MessageComponentTypes::Button,
        url: None,
    }
}

/// Build a link button pointing at `url`.
#[must_use]
pub fn link_button(
    url: impl Into<String>,
    label: impl Into<String>,
) -> ButtonComponentForMessageRequest {
    ButtonComponentForMessageRequest {
        custom_id: None,
        disabled: None,
        emoji: None,
        id: None,
        label: Some(label.into()),
        sku_id: None,
        style: ButtonStyleTypes::Link,
        r#type: MessageComponentTypes::Button,
        url: Some(url.into()),
    }
}

/// Build an `ActionRow` containing interactive controls.
#[must_use]
pub const fn action_row(components: Vec<ActionRowChild>) -> ActionRowComponentForMessageRequest {
    ActionRowComponentForMessageRequest {
        components,
        id: None,
        r#type: MessageComponentTypes::ActionRow,
    }
}

/// Build a Components V2 `Section` pairing text blocks with an accessory.
#[must_use]
pub const fn section(
    components: Vec<TextDisplayComponentForMessageRequest>,
    accessory: SectionAccessory,
) -> SectionComponentForMessageRequest {
    SectionComponentForMessageRequest {
        accessory,
        components,
        id: None,
        r#type: MessageComponentTypes::Section,
    }
}

/// Build a Components V2 `Container` with optional accent RGB color.
#[must_use]
pub const fn container(
    components: Vec<ContainerChild>,
    accent_color: Option<i64>,
) -> ContainerComponentForMessageRequest {
    ContainerComponentForMessageRequest {
        accent_color,
        components,
        id: None,
        spoiler: None,
        r#type: MessageComponentTypes::Container,
    }
}

/// Build a Modals V2 `TextInput` component.
#[must_use]
pub fn modal_text_input(
    custom_id: impl Into<String>,
    style: TextInputStyleTypes,
    required: bool,
) -> TextInputComponentForModalRequest {
    TextInputComponentForModalRequest {
        custom_id: custom_id.into(),
        id: None,
        label: None,
        max_length: None,
        min_length: None,
        placeholder: None,
        required: Some(required),
        style,
        r#type: MessageComponentTypes::TextInput,
        value: None,
    }
}

/// Build a Modals V2 `Label` wrapping an interactive modal widget (`TextInput`, selects,
/// `FileUpload`, `RadioGroup`, `CheckboxGroup`, `Checkbox`, `ColorPicker`).
#[must_use]
pub fn modal_label(
    label: impl Into<String>,
    description: Option<String>,
    component: ModalLabelChild,
) -> LabelComponentForModalRequest {
    LabelComponentForModalRequest {
        component,
        description,
        id: None,
        label: label.into(),
        r#type: MessageComponentTypes::Label,
    }
}

/// Build a complete `ModalInteractionCallbackRequest` ready for `CreateInteractionResponse`.
#[must_use]
pub fn modal(
    custom_id: impl Into<String>,
    title: impl Into<String>,
    components: Vec<ModalComponent>,
) -> ModalInteractionCallbackRequest {
    ModalInteractionCallbackRequest {
        data: ModalInteractionCallbackRequestData {
            components,
            custom_id: custom_id.into(),
            title: title.into(),
        },
        r#type: InteractionCallbackTypes::Modal,
    }
}

/// Validation failure returned by [`validate_v2_tree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentTreeError {
    /// Tree exceeds [`MAX_V2_COMPONENTS`] (`40`).
    TooManyComponents(usize),
    /// Combined `TextDisplay` character length exceeds [`MAX_V2_TEXT_DISPLAY_LEN`] (`4000`).
    TextDisplayTooLong(usize),
    /// An `ActionRow` holds more than [`MAX_ACTION_ROW_BUTTONS`] (`5`) buttons.
    ActionRowOverflow(usize),
    /// A component `custom_id` is empty or exceeds [`MAX_CUSTOM_ID_LEN`] (`100`).
    InvalidCustomIdLen(usize),
    /// A modal `title` is empty or exceeds [`MAX_MODAL_TITLE_LEN`] (`45`).
    InvalidModalTitleLen(usize),
}

/// Validate a [`ModalInteractionCallbackRequest`] before sending it over HTTP.
///
/// Rejects empty or `> 100`-byte modal/component `custom_id` values and invalid modal titles
/// before any network request leaves the process.
pub fn validate_modal(modal: &ModalInteractionCallbackRequest) -> Result<(), ComponentTreeError> {
    if !is_valid_custom_id(&modal.data.custom_id) {
        return Err(ComponentTreeError::InvalidCustomIdLen(
            modal.data.custom_id.len(),
        ));
    }
    let title_len = modal.data.title.chars().count();
    if title_len == 0 || title_len > MAX_MODAL_TITLE_LEN {
        return Err(ComponentTreeError::InvalidModalTitleLen(title_len));
    }
    for comp in &modal.data.components {
        validate_modal_component(comp)?;
    }
    Ok(())
}

fn validate_modal_component(comp: &ModalComponent) -> Result<(), ComponentTreeError> {
    match comp {
        ModalComponent::Label(label) => validate_modal_label_child(&label.component),
        ModalComponent::ActionRow(row) => {
            for child in &row.components {
                if !is_valid_custom_id(&child.custom_id) {
                    return Err(ComponentTreeError::InvalidCustomIdLen(
                        child.custom_id.len(),
                    ));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn validate_modal_label_child(child: &ModalLabelChild) -> Result<(), ComponentTreeError> {
    let cid = match child {
        ModalLabelChild::TextInput(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::Checkbox(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::ColorPicker(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::StringSelect(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::UserSelect(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::RoleSelect(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::MentionableSelect(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::ChannelSelect(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::FileUpload(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::RadioGroup(c) => Some(c.custom_id.as_str()),
        ModalLabelChild::CheckboxGroup(c) => Some(c.custom_id.as_str()),
        _ => None,
    };
    if let Some(id) = cid
        && !is_valid_custom_id(id)
    {
        return Err(ComponentTreeError::InvalidCustomIdLen(id.len()));
    }
    Ok(())
}

/// Validate a Components V2 message component tree against Discord API v10 limits.
pub fn validate_v2_tree(components: &[MessageComponent]) -> Result<usize, ComponentTreeError> {
    let mut total_components = 0_usize;
    let mut total_text_chars = 0_usize;
    for item in components {
        count_message_component(item, &mut total_components, &mut total_text_chars)?;
    }
    if total_components > MAX_V2_COMPONENTS {
        return Err(ComponentTreeError::TooManyComponents(total_components));
    }
    if total_text_chars > MAX_V2_TEXT_DISPLAY_LEN {
        return Err(ComponentTreeError::TextDisplayTooLong(total_text_chars));
    }
    Ok(total_components)
}

fn check_button(btn: &ButtonComponentForMessageRequest) -> Result<(), ComponentTreeError> {
    if let Some(cid) = &btn.custom_id
        && !is_valid_custom_id(cid)
    {
        return Err(ComponentTreeError::InvalidCustomIdLen(cid.len()));
    }
    Ok(())
}

fn count_action_row(
    row: &ActionRowComponentForMessageRequest,
    total_components: &mut usize,
) -> Result<(), ComponentTreeError> {
    *total_components = total_components.saturating_add(1);
    if row.components.len() > MAX_ACTION_ROW_BUTTONS {
        return Err(ComponentTreeError::ActionRowOverflow(row.components.len()));
    }
    for child in &row.components {
        *total_components = total_components.saturating_add(1);
        if let ActionRowChild::Button(btn) = child {
            check_button(btn)?;
        }
    }
    Ok(())
}

fn count_section(
    sec: &SectionComponentForMessageRequest,
    total_components: &mut usize,
    total_text_chars: &mut usize,
) -> Result<(), ComponentTreeError> {
    *total_components = total_components.saturating_add(1);
    for td in &sec.components {
        *total_components = total_components.saturating_add(1);
        *total_text_chars = total_text_chars.saturating_add(td.content.chars().count());
    }
    *total_components = total_components.saturating_add(1);
    if let SectionAccessory::Button(btn) = &sec.accessory {
        check_button(btn)?;
    }
    Ok(())
}

fn count_container_child(
    child: &ContainerChild,
    total_components: &mut usize,
    total_text_chars: &mut usize,
) -> Result<(), ComponentTreeError> {
    match child {
        ContainerChild::ActionRow(row) => count_action_row(row, total_components),
        ContainerChild::Section(sec) => count_section(sec, total_components, total_text_chars),
        ContainerChild::TextDisplay(td) => {
            *total_components = total_components.saturating_add(1);
            *total_text_chars = total_text_chars.saturating_add(td.content.chars().count());
            Ok(())
        }
        ContainerChild::MediaGallery(mg) => {
            *total_components = total_components
                .saturating_add(1)
                .saturating_add(mg.items.len());
            Ok(())
        }
        _ => {
            *total_components = total_components.saturating_add(1);
            Ok(())
        }
    }
}

fn count_message_component(
    item: &MessageComponent,
    total_components: &mut usize,
    total_text_chars: &mut usize,
) -> Result<(), ComponentTreeError> {
    match item {
        MessageComponent::ActionRow(row) => count_action_row(row, total_components),
        MessageComponent::Section(sec) => count_section(sec, total_components, total_text_chars),
        MessageComponent::TextDisplay(td) => {
            *total_components = total_components.saturating_add(1);
            *total_text_chars = total_text_chars.saturating_add(td.content.chars().count());
            Ok(())
        }
        MessageComponent::MediaGallery(mg) => {
            *total_components = total_components
                .saturating_add(1)
                .saturating_add(mg.items.len());
            Ok(())
        }
        MessageComponent::Container(c) => {
            *total_components = total_components.saturating_add(1);
            for child in &c.components {
                count_container_child(child, total_components, total_text_chars)?;
            }
            Ok(())
        }
        _ => {
            *total_components = total_components.saturating_add(1);
            Ok(())
        }
    }
}
