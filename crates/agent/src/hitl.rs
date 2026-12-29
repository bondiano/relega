//! Human-in-the-Loop (HITL) Tool Approval: [`ApprovalTarget`], `@rev`-fenced interactive
//! `[Approve / Edit Args / Reject]` `OmniScreen`, native `OmniForm` / Modals V2 argument editing
//! with JSON-schema revalidation + audit diff, durable timeout, and `!Sync Grant<ToolApproved>`.

use std::collections::BTreeMap;

use relega_core::router::Grant;
use relega_omni::{
    ChannelOptions, ChannelPeer, OmniButton, OmniButtonStyle, OmniForm, OmniRichText, OmniScreen,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Who is authorized to approve, edit, or reject a HITL-gated tool call.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target_kind", rename_all = "snake_case")]
pub enum ApprovalTarget {
    /// The same user who initiated the agent run (default).
    #[default]
    SelfUser,
    /// One specific cross-channel peer (e.g. an admin Telegram DM or Discord ops channel).
    ChannelPeer(ChannelPeer),
    /// Any linked channel belonging to a unified `LinkedAccount` (`acc_...`).
    LinkedAccount(String),
    /// Any member holding `role_id` (verified against `allowed_users` or caller-supplied roles).
    RoleGroup {
        /// Logical role name (e.g. `"finance-approver"`, `"ops-admin"`).
        role_id: String,
        /// Optional explicit allowlist of canonical user IDs (`tg:1`, `dc:2`, `web:alice`).
        #[serde(default)]
        allowed_users: Vec<String>,
    },
}

/// Approval policy declared on an [`crate::AgentTool`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "policy", rename_all = "snake_case")]
pub enum ToolApprovalPolicy {
    /// Execute immediately without pausing for human approval.
    #[default]
    AutoApprove,
    /// Pause the durable agent run, release the worker, dispatch an `@rev`-fenced card to
    /// `target`, and require explicit approval before minting `!Sync Grant<ToolApproved>`.
    RequireApproval {
        /// Who may decide on this tool invocation.
        #[serde(default)]
        target: ApprovalTarget,
        /// Durable timeout in seconds before auto-rejecting and updating the approval card
        /// (default: `300` seconds = 5 minutes).
        #[serde(default = "default_hitl_timeout_secs")]
        timeout_secs: u64,
        /// Allow the approver to edit tool JSON arguments via native form/modal before executing.
        #[serde(default = "default_allow_arg_edit")]
        allow_arg_edit: bool,
    },
}

const fn default_hitl_timeout_secs() -> u64 {
    300
}

const fn default_allow_arg_edit() -> bool {
    true
}

impl ToolApprovalPolicy {
    /// Convenience one-liner requiring approval from `SelfUser` with a 5-minute timeout.
    #[must_use]
    pub const fn require_self() -> Self {
        Self::RequireApproval {
            target: ApprovalTarget::SelfUser,
            timeout_secs: 300,
            allow_arg_edit: true,
        }
    }

    /// Convenience one-liner requiring approval from an explicit `target` with custom `timeout_secs`.
    #[must_use]
    pub const fn require(target: ApprovalTarget, timeout_secs: u64) -> Self {
        Self::RequireApproval {
            target,
            timeout_secs,
            allow_arg_edit: true,
        }
    }
}

/// Lifecycle state of a persisted [`PendingApproval`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// Waiting on human click or timeout.
    Pending,
    /// Approved (optionally with edited arguments).
    Approved,
    /// Explicitly rejected by an authorized approver.
    Rejected,
    /// Automatically rejected after the durable `ScheduleOp` timeout expired.
    TimedOut,
}

/// Serializable audit record produced when a human approves a tool call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalAudit {
    /// Unique approval identifier.
    pub approval_id: String,
    /// Tool name that was approved.
    pub tool_name: String,
    /// Canonical identity of the approver (`tg:...`, `dc:...`, `web:...`, or `observer-tui`).
    pub approved_by: String,
    /// Structured JSON diff when arguments were modified before approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_args_diff: Option<Value>,
}

/// Unforgeable authorization proof minted ONLY by `relega-agent` when a HITL approval
/// completes successfully. Wrapped in turn-scoped `!Sync Grant<ToolApproved>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolApproved {
    audit: ApprovalAudit,
}

impl ToolApproved {
    pub(crate) const fn mint(audit: ApprovalAudit) -> Grant<Self> {
        Grant::from_proof(Self { audit })
    }

    /// Borrow the verified [`ApprovalAudit`] metadata carried by this proof.
    #[must_use]
    pub const fn audit(&self) -> &ApprovalAudit {
        &self.audit
    }
}

/// Durable HITL approval ticket stored inside an agent run while suspended on an `Awakeable`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingApproval {
    /// Stable approval identifier (`hitl:<run_id>:<step_id>`).
    pub approval_id: String,
    /// Owning durable agent run ID.
    pub run_id: String,
    /// Deterministic tool step ID inside `StepJournal`.
    pub step_id: String,
    /// Durable `AwakeableId` resolved when the human decides or timeout fires.
    pub awakeable_id: String,
    /// Tool being invoked.
    pub tool_name: String,
    /// Tool description shown on the approval card.
    pub tool_description: String,
    /// JSON schema for revalidating edited arguments.
    pub parameters_schema: Value,
    /// Original arguments proposed by the LLM.
    pub original_args: Value,
    /// Effective arguments (equals `original_args` unless edited by an approver).
    pub effective_args: Value,
    /// Canonical user ID of the run requester (used for `ApprovalTarget::SelfUser`).
    pub requester_user: String,
    /// Who is authorized to click Approve / Edit Args / Reject.
    pub target: ApprovalTarget,
    /// Whether `[Edit Args]` is offered on the card.
    pub allow_arg_edit: bool,
    /// Monotonic `@rev` protecting the approval card against stale/double clicks.
    pub revision: u64,
    /// Creation timestamp (epoch ms).
    pub created_at_ms: u64,
    /// Durable timeout deadline (epoch ms).
    pub expires_at_ms: u64,
    /// Current approval lifecycle status.
    pub status: ApprovalStatus,
    /// Canonical identity that resolved this ticket, if resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_by: Option<String>,
    /// Optional rejection reason or timeout note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_note: Option<String>,
    /// Structured JSON diff between `original_args` and `effective_args`, if edited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_diff: Option<Value>,
}

/// Decoded HITL approval card button click (`hitl:<approval_id>:<verb>@<rev>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HitlCardAction {
    /// Approve with current arguments.
    Approve {
        /// Approval ID.
        approval_id: String,
        /// Button revision fence.
        rev: u64,
    },
    /// Open native `OmniForm` / Modals V2 to edit arguments before approving.
    EditArgs {
        /// Approval ID.
        approval_id: String,
        /// Button revision fence.
        rev: u64,
    },
    /// Reject the tool invocation.
    Reject {
        /// Approval ID.
        approval_id: String,
        /// Button revision fence.
        rev: u64,
    },
}

impl PendingApproval {
    /// Verify at click-time whether `(actor_peer, linked_account, user_roles)` is authorized
    /// by `self.target` to decide on this approval ticket.
    #[must_use]
    pub fn is_authorized(
        &self,
        actor_peer: &ChannelPeer,
        linked_account: Option<&str>,
        user_roles: &[String],
    ) -> bool {
        let canonical_user = actor_peer.user.canonical_id();
        match &self.target {
            ApprovalTarget::SelfUser => canonical_user == self.requester_user,
            ApprovalTarget::ChannelPeer(expected) => {
                expected.user == actor_peer.user
                    && expected.conversation_id == actor_peer.conversation_id
            }
            ApprovalTarget::LinkedAccount(expected_acc) => {
                linked_account == Some(expected_acc.as_str())
            }
            ApprovalTarget::RoleGroup {
                role_id,
                allowed_users,
            } => {
                user_roles.iter().any(|r| r == role_id)
                    || allowed_users.iter().any(|u| u == &canonical_user)
            }
        }
    }

    /// Parse a fenced HITL card button action (`hitl:<approval_id>:<approve|edit|reject>@<rev>`).
    #[must_use]
    pub fn parse_card_action(raw: &str) -> Option<HitlCardAction> {
        let (head, rev_str) = raw.rsplit_once('@')?;
        let rev = rev_str.parse::<u64>().ok()?;
        let rest = head.strip_prefix("hitl:")?;
        let (approval_id, verb) = rest.rsplit_once(':')?;
        if approval_id.is_empty() {
            return None;
        }
        match verb {
            "approve" => Some(HitlCardAction::Approve {
                approval_id: approval_id.to_owned(),
                rev,
            }),
            "edit" => Some(HitlCardAction::EditArgs {
                approval_id: approval_id.to_owned(),
                rev,
            }),
            "reject" => Some(HitlCardAction::Reject {
                approval_id: approval_id.to_owned(),
                rev,
            }),
            _ => None,
        }
    }

    /// Render this approval ticket into a portable `@rev`-fenced [`OmniScreen`]
    /// (Telegram `InlineKeyboard`, Discord Components V2 Container, Web JSON).
    #[must_use]
    pub fn render_omni_screen(&self) -> OmniScreen {
        let pretty_args = serde_json::to_string_pretty(&self.effective_args)
            .unwrap_or_else(|_| self.effective_args.to_string());
        let status_label = match self.status {
            ApprovalStatus::Pending => "Awaiting approval",
            ApprovalStatus::Approved => "Approved",
            ApprovalStatus::Rejected => "Rejected",
            ApprovalStatus::TimedOut => "Timed out (auto-rejected)",
        };
        let accent = match self.status {
            ApprovalStatus::Pending => 0xFE_E75C,
            ApprovalStatus::Approved => 0x57_F287,
            ApprovalStatus::Rejected | ApprovalStatus::TimedOut => 0xED_4245,
        };

        let mut body = OmniRichText::new()
            .push_bold("Tool: ")
            .push_code(&self.tool_name)
            .push_newline()
            .push_bold("Status: ")
            .push_plain(status_label)
            .push_newline()
            .push_bold("Arguments:")
            .push_newline()
            .push_code(pretty_args);

        if let Some(who) = &self.decided_by {
            body = body.push_newline().push_bold("Decided by: ").push_code(who);
        }
        if let Some(note) = &self.decision_note {
            body = body.push_newline().push_italic(note);
        }

        let mut screen = OmniScreen::new(format!("Tool Approval · {}", self.tool_name), body)
            .with_options(ChannelOptions::new().with_discord(|d| {
                d.accent_color = Some(accent);
            }));

        if self.status == ApprovalStatus::Pending {
            let mut row = vec![OmniButton::styled(
                OmniButtonStyle::Success,
                format!("hitl:{}:approve@{}", self.approval_id, self.revision),
                "Approve",
            )];
            if self.allow_arg_edit {
                row.push(OmniButton::styled(
                    OmniButtonStyle::Primary,
                    format!("hitl:{}:edit@{}", self.approval_id, self.revision),
                    "Edit Args",
                ));
            }
            row.push(OmniButton::styled(
                OmniButtonStyle::Danger,
                format!("hitl:{}:reject@{}", self.approval_id, self.revision),
                "Reject",
            ));
            screen = screen.row(row);
        }
        screen
    }

    /// Build a portable [`struct@OmniForm`] (Discord Modals V2 / Telegram step-form / Web modal)
    /// allowing an approver to edit this tool's JSON arguments before approving.
    #[must_use]
    pub fn render_edit_args_form(&self) -> OmniForm {
        let mut form = OmniForm::new(
            format!("hitl_edit:{}@{}", self.approval_id, self.revision),
            format!("Edit {}", self.tool_name),
        );
        // If schema declares up to 5 top-level properties, expose each property as an individual
        // ergonomic field; otherwise expose a single multiline `args_json` editor.
        if let Some(props) = self
            .parameters_schema
            .get("properties")
            .and_then(Value::as_object)
            && !props.is_empty()
            && props.len() <= 5
        {
            let required_list: Vec<&str> = self
                .parameters_schema
                .get("required")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            for (name, schema) in props {
                let req = required_list.contains(&name.as_str());
                let label = schema
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|d| !d.is_empty() && d.len() <= 40)
                    .unwrap_or(name.as_str());
                let multiline = schema.get("type").and_then(Value::as_str) == Some("object")
                    || schema.get("type").and_then(Value::as_str) == Some("array");
                form = form.field(name.clone(), label, req, multiline);
            }
            return form;
        }
        form.field("args_json", "JSON Arguments", true, true)
    }

    /// Decode submitted [`struct@OmniForm`] values into a JSON `Value` using `parameters_schema` types.
    pub fn decode_edited_form_values(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<Value, String> {
        if let Some(raw_json) = values.get("args_json") {
            return serde_json::from_str::<Value>(raw_json)
                .map_err(|err| format!("invalid JSON arguments: {err}"));
        }
        let mut obj = self.effective_args.as_object().cloned().unwrap_or_default();
        let props = self
            .parameters_schema
            .get("properties")
            .and_then(Value::as_object);
        for (field, raw) in values {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let expected_ty = props
                .and_then(|p| p.get(field))
                .and_then(|s| s.get("type"))
                .and_then(Value::as_str);
            let parsed = match expected_ty {
                Some("integer") => {
                    let n = trimmed
                        .parse::<i64>()
                        .map_err(|_| format!("field `{field}` must be an integer"))?;
                    Value::from(n)
                }
                Some("number") => {
                    let n = trimmed
                        .parse::<f64>()
                        .map_err(|_| format!("field `{field}` must be a number"))?;
                    Value::from(n)
                }
                Some("boolean") => {
                    let b = trimmed
                        .parse::<bool>()
                        .map_err(|_| format!("field `{field}` must be `true` or `false`"))?;
                    Value::from(b)
                }
                Some("object" | "array") => serde_json::from_str::<Value>(trimmed)
                    .map_err(|err| format!("field `{field}` must be valid JSON: {err}"))?,
                _ => Value::String(trimmed.to_owned()),
            };
            let _ = obj.insert(field.clone(), parsed);
        }
        Ok(Value::Object(obj))
    }
}

/// Validate `args` against a JSON Schema subset (`type`, `required`, `properties.*.type`, `enum`).
pub fn validate_json_schema(schema: &Value, args: &Value) -> Result<(), String> {
    if schema.is_null() || schema.as_object().is_some_and(Map::is_empty) {
        return Ok(());
    }
    if let Some(expected_type) = schema.get("type").and_then(Value::as_str)
        && !value_matches_json_type(args, expected_type)
    {
        return Err(format!("expected JSON type `{expected_type}`"));
    }
    if let Some(obj) = args.as_object() {
        if let Some(req_arr) = schema.get("required").and_then(Value::as_array) {
            for req in req_arr.iter().filter_map(Value::as_str) {
                if !obj.contains_key(req) || obj.get(req).is_some_and(Value::is_null) {
                    return Err(format!("missing required argument `{req}`"));
                }
            }
        }
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for (k, v) in obj {
                if let Some(prop_schema) = props.get(k) {
                    if let Some(ty) = prop_schema.get("type").and_then(Value::as_str)
                        && !value_matches_json_type(v, ty)
                    {
                        return Err(format!("argument `{k}` must have JSON type `{ty}`"));
                    }
                    if let Some(enum_vals) = prop_schema.get("enum").and_then(Value::as_array)
                        && !enum_vals.contains(v)
                    {
                        return Err(format!("argument `{k}` must be one of allowed enum values"));
                    }
                }
            }
        }
    }
    Ok(())
}

fn value_matches_json_type(val: &Value, expected: &str) -> bool {
    match expected {
        "object" => val.is_object(),
        "array" => val.is_array(),
        "string" => val.is_string(),
        "integer" => val.is_i64() || val.is_u64(),
        "number" => val.is_number(),
        "boolean" => val.is_boolean(),
        "null" => val.is_null(),
        _ => true,
    }
}

/// Compute a structured JSON diff `{ field: { before, after } }` between original and edited args.
#[must_use]
pub fn compute_args_diff(original: &Value, edited: &Value) -> Option<Value> {
    if original == edited {
        return None;
    }
    if let (Some(a), Some(b)) = (original.as_object(), edited.as_object()) {
        let mut diff = Map::new();
        for (k, old_v) in a {
            let new_v = b.get(k).unwrap_or(&Value::Null);
            if old_v != new_v {
                let _ = diff.insert(k.clone(), json!({ "before": old_v, "after": new_v }));
            }
        }
        for (k, new_v) in b {
            if !a.contains_key(k) {
                let _ = diff.insert(k.clone(), json!({ "before": Value::Null, "after": new_v }));
            }
        }
        return (!diff.is_empty()).then_some(Value::Object(diff));
    }
    Some(json!({ "before": original, "after": edited }))
}
