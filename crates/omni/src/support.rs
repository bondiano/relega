//! Durable multi-channel support conversation aggregate (`SupportCase`), atomic
//! outbox commit host (`SupportCaseHost`), and separated delivery/reconciliation worker
//! (`SupportDeliveryWorker`) covering `M04`, `M05`, and `M06`.
//!
//! # Guarantees
//! - **RBAC & audience isolation (`M04`)**: concurrent `Assign` commits at most one owner;
//!   unauthorized roles, revoked participants, closed cases, and cross-organization commands
//!   are rejected before mutating state; internal staff notes never generate delivery jobs
//!   for external client bindings.
//! - **Atomic history + outbox commit (`M05`)**: each accepted command persists updated case
//!   history, monotonic version, domain fact, and all authorized recipient delivery jobs in
//!   one [`DurableHost::complete_turn`](relega_storage::DurableHost::complete_turn) transaction,
//!   strictly separated from network delivery; duplicate inputs emit zero extra jobs; direct
//!   triggers and queue workers share durable effect claims and never double-send.
//! - **Origin/copy/reply & echo ledger (`M06`)**: tracks `(integration_id, channel,
//!   conversation_id, remote_message_id)` independently per integration, resolves cross-channel
//!   replies to the target platform's remote message ID, suppresses echoes and post-restart
//!   event replays, and surfaces crash-between-send-and-ID-write as `Unknown` requiring
//!   reconciliation rather than blind resend.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use relega_core::domain::Aggregate;
use relega_core::messaging::{AckStatus, DeliveryPolicy, Operation};
use relega_storage::{
    AdmitOutcome, AdmitRequest, DurableEffectId, DurableError, DurableHost as _, DynDurableHost,
    EffectStatus, FactSpec, OutboxRecord, OutboxSpec, ReconcileAction, TurnCommit, TurnCommitKind,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;

use crate::adapter::{
    AttachmentPolicy, AttachmentValidation, ChannelMutationSupport, UnsupportedOpBehavior,
};

use crate::channel::{
    BindingVisibility, CaseParticipant, ChannelId, ChannelPeer, ChannelUserId, ChatBinding,
    CopySyncStatus, IntegrationId, MessageCopy, OmniKey, OrganizationId, ParticipantAccess,
    ParticipantRole,
};
use crate::runtime::{OmniPushSink, OmniReply, PushDeliveryStatus};
use crate::sync::KeyMutex;
use crate::ui::{ChannelOptionExt, ChannelOptions, OmniRichText};

const SUPPORT_CMD_CODEC: &str = "relega.support.cmd.v1";
const SUPPORT_SCHEMA_VERSION: u32 = 1;
const SUPPORT_INBOX_CAPACITY: usize = 128;

/// Authoritative platform message reference scoped by integration, channel, and chat.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RemoteMessageRef {
    /// Owning platform integration ID (keeps IDs independent across bots/workspaces).
    pub integration_id: IntegrationId,
    /// Originating or destination channel (`telegram`, `slack`, `discord`, `web`, ...).
    pub channel: ChannelId,
    /// Platform chat / channel / room ID.
    pub conversation_id: String,
    /// Optional thread / forum topic / `thread_ts` ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Platform-native message identifier.
    pub remote_message_id: String,
}

/// Lookup key indexing remote message IDs independently per integration and conversation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RemoteLookupKey {
    /// Owning platform integration ID.
    pub integration_id: IntegrationId,
    /// Platform channel ID.
    pub channel: ChannelId,
    /// Platform conversation / chat ID.
    pub conversation_id: String,
    /// Platform-native message ID.
    pub remote_message_id: String,
}

impl RemoteLookupKey {
    /// Build a lookup key from a [`RemoteMessageRef`].
    #[must_use]
    pub fn from_ref(remote: &RemoteMessageRef) -> Self {
        Self {
            integration_id: remote.integration_id.clone(),
            channel: remote.channel.clone(),
            conversation_id: remote.conversation_id.clone(),
            remote_message_id: remote.remote_message_id.clone(),
        }
    }
}

/// Mapping from a remote platform message back to its canonical case message and binding.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCopyLink {
    /// Canonical case message ID.
    pub message_id: String,
    /// Case [`ChatBinding::binding_id`] owning this copy or origin.
    pub binding_id: String,
    /// Message version recorded for this remote ID.
    pub version: u64,
    /// True when this remote message was created by our own outbound delivery worker.
    pub is_outbound_copy: bool,
}

/// Lifecycle status of a [`SupportCase`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseStatus {
    /// Case accepts commands and replies from authorized active participants.
    #[default]
    Open,
    /// Case is closed; new replies and internal notes are rejected.
    Closed,
}

/// Metadata for an attachment associated with a [`CaseMessage`] (`M15`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseAttachmentRef {
    /// Stable attachment identifier unique within the message.
    pub attachment_id: String,
    /// Human-readable file name (e.g. `"invoice.pdf"`).
    pub filename: String,
    /// MIME type string (e.g. `"application/pdf"`, `"image/png"`).
    pub mime_type: String,
    /// Attachment payload size in bytes.
    pub size_bytes: u64,
    /// Timestamp in epoch milliseconds when the attachment link/token was created.
    pub created_at_ms: u64,
    /// Logical file key or URL stored in `FileIdCache` / object store.
    pub source_ref: String,
}

/// Outbound operation kind for a persisted [`DeliveryJob`] (`M14`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryJobKind {
    /// Deliver a newly posted message.
    #[default]
    Create,
    /// Propagate a monotonic versioned message edit.
    Edit,
    /// Propagate a message deletion.
    Delete,
}

/// Outcome recorded for one attachment evaluated during delivery (`M15`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentDeliveryReport {
    /// Canonical message ID owning the attachment.
    pub message_id: String,
    /// Destination binding ID.
    pub binding_id: String,
    /// Destination channel.
    pub channel: ChannelId,
    /// Attachment identifier.
    pub attachment_id: String,
    /// Validation outcome (`Allowed`, `RejectedSizeLimit`, `RejectedMimeType`, `Expired`, `AccessRevoked`).
    pub validation: AttachmentValidation,
    /// True when accompanying message text was still delivered despite attachment rejection.
    pub text_delivered: bool,
}

/// Canonical committed message entry inside a [`SupportCase`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseMessage {
    /// Canonical message identifier unique within the case.
    pub message_id: String,
    /// Monotonic message content version (`1` on creation).
    pub version: u64,
    /// Case version at which this message was created (used for revocation visibility bounds).
    pub created_at_case_version: u64,
    /// Authoring participant account ID.
    pub author_account_id: String,
    /// Audience visibility (`ExternalClient` = public; `InternalStaff` = internal note).
    pub visibility: BindingVisibility,
    /// Message body text.
    pub text: String,
    /// Optional canonical `message_id` inside this case being replied to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    /// Optional originating binding ID (excluded from outbound fan-out to avoid self-echo).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_binding_id: Option<String>,
    /// Optional authoritative remote message coordinates where this message originated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_remote: Option<RemoteMessageRef>,
    /// Soft-delete flag enforcing non-resurrection on late edits (`M14`).
    #[serde(default)]
    pub deleted: bool,
    /// Optional attachments linked to this message (`M15`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<CaseAttachmentRef>,
}

/// Pure, serializable support conversation aggregate implementing [`Aggregate`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportCase {
    /// Owning organization boundary (`None` until `OpenCase` commits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org_id: Option<OrganizationId>,
    /// Case identifier unique within `org_id`.
    #[serde(default)]
    pub case_id: String,
    /// Client account ID that opened this case.
    #[serde(default)]
    pub client_account_id: String,
    /// Short subject line of the case.
    #[serde(default)]
    pub subject: String,
    /// Current lifecycle status (`Open` or `Closed`).
    #[serde(default)]
    pub status: CaseStatus,
    /// Monotonic case version incremented on every committed event.
    #[serde(default)]
    pub version: u64,
    /// Currently assigned operator account ID, if claimed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_account_id: Option<String>,
    /// Case participants keyed by `account_id`.
    #[serde(default)]
    pub participants: BTreeMap<String, CaseParticipant>,
    /// Case version at which a revoked participant lost access (limits visible history).
    #[serde(default)]
    pub revoked_at_version: BTreeMap<String, u64>,
    /// Bound destination chats/threads keyed by `binding_id`.
    #[serde(default)]
    pub bindings: BTreeMap<String, ChatBinding>,
    /// Ordered canonical message history.
    #[serde(default)]
    pub messages: Vec<CaseMessage>,
    /// Per-binding copies keyed by `(message_id, binding_id)`.
    #[serde(default, with = "btreemap_entries")]
    pub copies: BTreeMap<(String, String), MessageCopy>,
    /// Remote ID index scoped by `(integration_id, channel, conversation_id, remote_message_id)`.
    #[serde(default, with = "btreemap_entries")]
    pub remote_index: BTreeMap<RemoteLookupKey, RemoteCopyLink>,
    /// Inbound remote event IDs already applied, persisted for post-restart replay detection.
    #[serde(default)]
    pub seen_remote_events: BTreeSet<(IntegrationId, String)>,
    /// Active emoji reactions keyed by `(message_id, emoji)` -> set of reacting account IDs (`M16`).
    #[serde(default, with = "btreemap_entries")]
    pub reactions: BTreeMap<(String, String), BTreeSet<String>>,
}

impl SupportCase {
    /// True once `OpenCase` has initialized this aggregate.
    #[must_use]
    pub const fn is_initialized(&self) -> bool {
        self.org_id.is_some()
    }

    /// Canonical [`OmniKey::SharedCase`] for this initialized case.
    #[must_use]
    pub fn omni_key(&self) -> Option<OmniKey> {
        self.org_id
            .as_ref()
            .map(|org| OmniKey::shared_case(org.as_str(), self.case_id.clone()))
    }

    /// Return all messages visible to `account_id` honoring role visibility and revocation cutoff.
    #[must_use]
    pub fn visible_messages_for(&self, account_id: &str) -> Vec<&CaseMessage> {
        let Some(part) = self.participants.get(account_id) else {
            return Vec::new();
        };
        let revoked_cutoff = self.revoked_at_version.get(account_id).copied();
        self.messages
            .iter()
            .filter(|msg| {
                if let Some(cutoff) = revoked_cutoff
                    && msg.created_at_case_version >= cutoff
                {
                    return false;
                }
                if msg.visibility == BindingVisibility::InternalStaff {
                    part.role.can_view_internal_notes()
                } else {
                    true
                }
            })
            .collect()
    }

    /// Resolve a remote platform message reference to its canonical case `message_id`.
    #[must_use]
    pub fn resolve_canonical_message_id(&self, remote: &RemoteMessageRef) -> Option<&str> {
        self.remote_index
            .get(&RemoteLookupKey::from_ref(remote))
            .map(|link| link.message_id.as_str())
    }

    /// Resolve the authoritative remote message ID of `message_id` on `binding_id` (checking
    /// both the message's origin binding and any recorded delivered copy).
    #[must_use]
    pub fn remote_id_for_binding(&self, message_id: &str, binding_id: &str) -> Option<&str> {
        if let Some(msg) = self.messages.iter().find(|m| m.message_id == message_id)
            && msg.origin_binding_id.as_deref() == Some(binding_id)
            && let Some(origin) = &msg.origin_remote
        {
            return Some(origin.remote_message_id.as_str());
        }
        self.copies
            .get(&(message_id.to_owned(), binding_id.to_owned()))
            .and_then(|copy| copy.remote_message_id.as_deref())
    }

    /// True if `remote` matches an already recorded message origin or outbound copy on the same
    /// integration and conversation (echo or duplicate remote message).
    #[must_use]
    pub fn is_echo(&self, remote: &RemoteMessageRef) -> bool {
        self.remote_index
            .contains_key(&RemoteLookupKey::from_ref(remote))
    }

    /// True if `(integration_id, remote_event_id)` was already committed to this case.
    #[must_use]
    pub fn has_seen_remote_event(
        &self,
        integration_id: &IntegrationId,
        remote_event_id: &str,
    ) -> bool {
        self.seen_remote_events
            .contains(&(integration_id.clone(), remote_event_id.to_owned()))
    }

    /// Check whether `binding_id` is currently authorized to receive a message with `visibility`.
    #[must_use]
    pub fn check_binding_delivery_allowed(
        &self,
        binding_id: &str,
        visibility: BindingVisibility,
    ) -> bool {
        let Some(binding) = self.bindings.get(binding_id) else {
            return false;
        };
        if !binding.active {
            return false;
        }
        if visibility == BindingVisibility::InternalStaff
            && binding.visibility != BindingVisibility::InternalStaff
        {
            return false;
        }
        if let Some(owner) = &binding.owner_account_id
            && let Some(part) = self.participants.get(owner)
        {
            if part.access != ParticipantAccess::Active {
                return false;
            }
            if visibility == BindingVisibility::InternalStaff
                && !part.role.can_view_internal_notes()
            {
                return false;
            }
        }
        true
    }

    /// Return all active, authorized bindings eligible for outbound fan-out of a message with
    /// `visibility`, excluding `origin_binding_id` to prevent self-echo.
    #[must_use]
    pub fn eligible_bindings_for(
        &self,
        visibility: BindingVisibility,
        origin_binding_id: Option<&str>,
    ) -> Vec<&ChatBinding> {
        self.bindings
            .values()
            .filter(|binding| {
                if origin_binding_id == Some(binding.binding_id.as_str()) {
                    return false;
                }
                self.check_binding_delivery_allowed(&binding.binding_id, visibility)
            })
            .collect()
    }

    /// Build deterministic outbound [`DeliveryJob`]s for `message` against this post-event state.
    #[must_use]
    pub fn build_delivery_jobs_for(&self, message: &CaseMessage) -> Vec<DeliveryJob> {
        self.build_delivery_jobs_with_kind(message, DeliveryJobKind::Create)
    }

    /// Build deterministic outbound [`DeliveryJob`]s of `kind` (`Create`, `Edit`, `Delete`)
    /// for `message` against this post-event state.
    #[must_use]
    pub fn build_delivery_jobs_with_kind(
        &self,
        message: &CaseMessage,
        kind: DeliveryJobKind,
    ) -> Vec<DeliveryJob> {
        let Some(org_id) = &self.org_id else {
            return Vec::new();
        };
        let origin_filter = if kind == DeliveryJobKind::Create {
            message.origin_binding_id.as_deref()
        } else {
            None
        };
        self.eligible_bindings_for(message.visibility, origin_filter)
            .into_iter()
            .map(|binding| {
                let reply_to_remote = message
                    .in_reply_to
                    .as_deref()
                    .and_then(|parent_id| {
                        self.remote_id_for_binding(parent_id, &binding.binding_id)
                    })
                    .map(str::to_owned);
                DeliveryJob {
                    org_id: org_id.clone(),
                    case_id: self.case_id.clone(),
                    case_version: self.version,
                    message_id: message.message_id.clone(),
                    message_version: message.version,
                    visibility: message.visibility,
                    author_account_id: message.author_account_id.clone(),
                    text: message.text.clone(),
                    in_reply_to_message_id: message.in_reply_to.clone(),
                    reply_to_remote_message_id: reply_to_remote,
                    binding_id: binding.binding_id.clone(),
                    integration_id: binding.integration_id.clone(),
                    channel: binding.channel.clone(),
                    conversation_id: binding.thread.conversation_id.clone(),
                    thread_id: binding.thread.thread_id.clone(),
                    owner_account_id: binding.owner_account_id.clone(),
                    kind,
                    attachments: if kind == DeliveryJobKind::Create {
                        message.attachments.clone()
                    } else {
                        Vec::new()
                    },
                }
            })
            .collect()
    }

    fn require_org(&self, org_id: &OrganizationId) -> Result<(), SupportRejection> {
        let Some(expected) = &self.org_id else {
            return Err(SupportRejection::NotInitialized);
        };
        if expected != org_id {
            return Err(SupportRejection::OrganizationMismatch {
                expected: expected.to_string(),
                got: org_id.to_string(),
            });
        }
        Ok(())
    }

    fn require_active_participant(
        &self,
        account_id: &str,
    ) -> Result<&CaseParticipant, SupportRejection> {
        let Some(part) = self.participants.get(account_id) else {
            return Err(SupportRejection::UnknownParticipant {
                account_id: account_id.to_owned(),
            });
        };
        if part.access != ParticipantAccess::Active {
            return Err(SupportRejection::ParticipantRevoked {
                account_id: account_id.to_owned(),
            });
        }
        Ok(part)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "shared validation helper for public reply and internal note commands"
    )]
    fn decide_message(
        &self,
        org_id: &OrganizationId,
        actor_account_id: &str,
        message_id: &str,
        text: &str,
        visibility: BindingVisibility,
        in_reply_to: Option<&str>,
        reply_to_remote: Option<&RemoteMessageRef>,
        origin_binding_id: Option<&str>,
        origin_remote: Option<&RemoteMessageRef>,
        remote_event_id: Option<&str>,
    ) -> Result<SupportEvent, SupportRejection> {
        self.require_org(org_id)?;
        let actor = self.require_active_participant(actor_account_id)?;
        if self.status == CaseStatus::Closed {
            return Err(SupportRejection::CaseClosed);
        }
        match visibility {
            BindingVisibility::ExternalClient => {
                // Clients, operators, engineers (when active), and system may post public replies;
                // internal-note restrictions are enforced below.
            }
            BindingVisibility::InternalStaff => {
                if !actor.role.can_view_internal_notes() {
                    return Err(SupportRejection::ForbiddenRole {
                        account_id: actor_account_id.to_owned(),
                        role: actor.role,
                        action: String::from("post_internal_note"),
                    });
                }
            }
        }
        if text.trim().is_empty() {
            return Err(SupportRejection::EmptyMessage);
        }
        if let Some(origin) = origin_remote {
            if self.is_echo(origin) {
                return Err(SupportRejection::EchoIgnored {
                    remote_message_id: origin.remote_message_id.clone(),
                });
            }
            if let Some(ev_id) = remote_event_id
                && self.has_seen_remote_event(&origin.integration_id, ev_id)
            {
                return Err(SupportRejection::DuplicateRemoteEvent {
                    integration_id: origin.integration_id.to_string(),
                    remote_event_id: ev_id.to_owned(),
                });
            }
        }
        if self.messages.iter().any(|m| m.message_id == message_id) {
            return Err(SupportRejection::DuplicateMessageId {
                message_id: message_id.to_owned(),
            });
        }
        if let Some(binding_id) = origin_binding_id
            && !self.bindings.contains_key(binding_id)
        {
            return Err(SupportRejection::UnknownBinding {
                binding_id: binding_id.to_owned(),
            });
        }

        let resolved_reply_to = in_reply_to.map(str::to_owned).or_else(|| {
            reply_to_remote
                .and_then(|r| self.resolve_canonical_message_id(r))
                .map(str::to_owned)
        });
        let next_version = self.version.saturating_add(1);
        let remote_event_key = origin_remote
            .zip(remote_event_id)
            .map(|(origin, ev_id)| (origin.integration_id.clone(), ev_id.to_owned()));

        Ok(SupportEvent::MessageRecorded {
            message: CaseMessage {
                message_id: message_id.to_owned(),
                version: 1,
                created_at_case_version: next_version,
                author_account_id: actor_account_id.to_owned(),
                visibility,
                text: text.to_owned(),
                in_reply_to: resolved_reply_to,
                origin_binding_id: origin_binding_id.map(str::to_owned),
                origin_remote: origin_remote.cloned(),
                deleted: false,
                attachments: Vec::new(),
            },
            case_version: next_version,
            remote_event_key,
        })
    }
}

/// Typed command submitted to a [`SupportCase`] aggregate (`M04`–`M06`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum SupportCommand {
    /// Initialize a new organization-scoped support case with its opening customer participant.
    OpenCase {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Case identifier unique within `org_id`.
        case_id: String,
        /// Opening client account ID.
        client_account_id: String,
        /// Case subject line.
        subject: String,
    },
    /// Register or update a participant on this case.
    UpsertParticipant {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Participant record.
        participant: CaseParticipant,
    },
    /// Attach a channel chat/thread binding to this case.
    AttachBinding {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Binding descriptor.
        binding: ChatBinding,
    },
    /// Claim or assign the case to an active operator (single winner under concurrency).
    Assign {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Operator or system account performing the assignment.
        actor_account_id: String,
        /// Target operator account ID being assigned.
        assignee_account_id: String,
        /// Optional optimistic case version check.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_version: Option<u64>,
    },
    /// Record a public message visible to customer and staff bindings.
    PostPublicReply {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Author account ID.
        actor_account_id: String,
        /// Canonical message ID unique within the case.
        message_id: String,
        /// Message body text.
        text: String,
        /// Optional canonical parent `message_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<String>,
        /// Optional platform-native reply target resolved via `remote_index`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_remote: Option<RemoteMessageRef>,
        /// Optional originating binding ID (excluded from fan-out).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_binding_id: Option<String>,
        /// Optional authoritative remote message reference for origin indexing & echo checks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_remote: Option<RemoteMessageRef>,
        /// Optional platform webhook/update event ID for restart-safe replay detection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_event_id: Option<String>,
    },
    /// Record an internal staff note strictly hidden from external client bindings.
    PostInternalNote {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Author account ID (must be active `Operator`, `Engineer`, or `System`).
        actor_account_id: String,
        /// Canonical message ID unique within the case.
        message_id: String,
        /// Internal note body text.
        text: String,
        /// Optional canonical parent `message_id`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<String>,
        /// Optional platform-native reply target resolved via `remote_index`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to_remote: Option<RemoteMessageRef>,
        /// Optional originating binding ID (excluded from fan-out).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_binding_id: Option<String>,
        /// Optional authoritative remote message reference for origin indexing & echo checks.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_remote: Option<RemoteMessageRef>,
        /// Optional platform webhook/update event ID for restart-safe replay detection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_event_id: Option<String>,
    },
    /// Revoke a participant's active access without deleting historical messages.
    RevokeParticipant {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Operator or system account performing the revocation.
        actor_account_id: String,
        /// Account ID whose access is being revoked.
        target_account_id: String,
    },
    /// Close the case so subsequent replies/notes are rejected.
    CloseCase {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Operator or system account closing the case.
        actor_account_id: String,
    },
    /// Persist the outcome and authoritative remote ID of one outbound message copy.
    RecordCopyOutcome {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Canonical message ID.
        message_id: String,
        /// Destination binding ID.
        binding_id: String,
        /// Message version delivered.
        version: u64,
        /// Destination integration ID.
        integration_id: IntegrationId,
        /// Observed copy synchronization status.
        status: CopySyncStatus,
        /// Authoritative remote platform message ID (`None` for `Unknown` or legacy adapters).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_message_id: Option<String>,
        /// Authoritative remote thread/topic ID, if applicable.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_thread_id: Option<String>,
    },
    /// Edit a message monotonically (`M14`): rejects stale versions, deleted messages, and
    /// any attempt to widen `InternalStaff` visibility to `ExternalClient`.
    EditMessage {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Acting participant account ID (must be message author or active Operator/System).
        actor_account_id: String,
        /// Canonical message ID being edited.
        message_id: String,
        /// Expected current `CaseMessage::version` (prevents stale text resurrection).
        expected_version: u64,
        /// Replacement text body (non-empty).
        new_text: String,
        /// Optional requested visibility (widening `InternalStaff` -> `ExternalClient` is forbidden).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        requested_visibility: Option<BindingVisibility>,
    },
    /// Soft-delete a message monotonically (`M14`): late edits cannot resurrect deleted messages.
    DeleteMessage {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Acting participant account ID (must be message author or active Operator/System).
        actor_account_id: String,
        /// Canonical message ID being deleted.
        message_id: String,
        /// Expected current `CaseMessage::version`.
        expected_version: u64,
    },
    /// Post a message together with explicit [`CaseAttachmentRef`] metadata (`M15`).
    PostMessageWithAttachments {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Author account ID.
        actor_account_id: String,
        /// Canonical message ID unique within the case.
        message_id: String,
        /// Message body text (delivered independently even if attachments fail policy checks).
        text: String,
        /// Audience visibility (`ExternalClient` or `InternalStaff`).
        visibility: BindingVisibility,
        /// Attached file references evaluated per destination channel policy.
        attachments: Vec<CaseAttachmentRef>,
        /// Optional originating binding ID (excluded from fan-out).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin_binding_id: Option<String>,
    },
    /// Add or remove an emoji reaction on a case message with echo/replay suppression (`M16`).
    ToggleReaction {
        /// Owning organization boundary.
        org_id: OrganizationId,
        /// Reacting participant account ID.
        actor_account_id: String,
        /// Target canonical message ID.
        message_id: String,
        /// Emoji token (e.g. `"👍"`, `"eyes"`).
        emoji: String,
        /// `true` to add reaction, `false` to remove it.
        added: bool,
        /// Optional integration ID + remote event ID for echo/replay suppression.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        integration_id: Option<IntegrationId>,
        /// Optional platform event ID preventing reaction echo loops.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_event_id: Option<String>,
    },
}

/// Immutable fact emitted by [`SupportCase::decide`] and replayed by [`SupportCase::evolve`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SupportEvent {
    /// Case opened.
    CaseOpened {
        /// Owning organization ID.
        org_id: OrganizationId,
        /// Case ID.
        case_id: String,
        /// Client account ID.
        client_account_id: String,
        /// Subject line.
        subject: String,
    },
    /// Participant added or updated.
    ParticipantUpserted {
        /// Upserted participant record.
        participant: CaseParticipant,
    },
    /// Chat/thread binding attached.
    BindingAttached {
        /// Attached binding record.
        binding: ChatBinding,
    },
    /// Operator assigned to the case.
    OperatorAssigned {
        /// Actor who performed the assignment.
        actor_account_id: String,
        /// Assigned operator account ID.
        assignee_account_id: String,
        /// Resulting case version.
        case_version: u64,
    },
    /// Public reply or internal note committed to case history.
    MessageRecorded {
        /// Committed message entry.
        message: CaseMessage,
        /// Resulting case version.
        case_version: u64,
        /// Optional `(integration_id, remote_event_id)` recorded for replay detection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_event_key: Option<(IntegrationId, String)>,
    },
    /// Participant access revoked.
    ParticipantRevoked {
        /// Actor performing revocation.
        actor_account_id: String,
        /// Revoked account ID.
        target_account_id: String,
        /// Resulting case version.
        case_version: u64,
    },
    /// Case closed.
    CaseClosed {
        /// Actor closing the case.
        actor_account_id: String,
        /// Resulting case version.
        case_version: u64,
    },
    /// Per-binding copy outcome and optional authoritative remote message ID recorded.
    CopyOutcomeRecorded {
        /// Recorded copy entry.
        copy: MessageCopy,
        /// Destination channel.
        channel: ChannelId,
        /// Destination conversation ID.
        conversation_id: String,
    },
    /// Message text edited monotonically (`M14`).
    MessageEdited {
        /// Canonical message ID.
        message_id: String,
        /// Resulting strictly incremented message version.
        new_version: u64,
        /// Updated message text.
        new_text: String,
        /// Resulting case version.
        case_version: u64,
    },
    /// Message deleted monotonically (`M14`).
    MessageDeleted {
        /// Canonical message ID.
        message_id: String,
        /// Resulting strictly incremented message version.
        new_version: u64,
        /// Resulting case version.
        case_version: u64,
    },
    /// Emoji reaction added or removed (`M16`).
    ReactionToggled {
        /// Target canonical message ID.
        message_id: String,
        /// Reacting participant account ID.
        actor_account_id: String,
        /// Emoji token.
        emoji: String,
        /// `true` when added, `false` when removed.
        added: bool,
        /// Resulting case version.
        case_version: u64,
        /// Optional `(integration_id, remote_event_id)` persisted for echo suppression.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_event_key: Option<(IntegrationId, String)>,
    },
}

/// Typed domain refusal returned by [`SupportCase::decide`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Error)]
#[non_exhaustive]
pub enum SupportRejection {
    /// Command organization did not match the case's organization boundary.
    #[error("cross-organization access denied: expected `{expected}`, got `{got}`")]
    OrganizationMismatch {
        /// Case organization ID.
        expected: String,
        /// Conflicting command organization ID.
        got: String,
    },
    /// Command targeted a case before `OpenCase`.
    #[error("support case is not initialized")]
    NotInitialized,
    /// `OpenCase` was submitted for an already-initialized case.
    #[error("support case is already initialized")]
    AlreadyInitialized,
    /// Actor is not a participant on this case.
    #[error("unknown case participant `{account_id}`")]
    UnknownParticipant {
        /// Account ID.
        account_id: String,
    },
    /// Actor's access was previously revoked.
    #[error("participant `{account_id}` access has been revoked")]
    ParticipantRevoked {
        /// Account ID.
        account_id: String,
    },
    /// Case is closed and rejects new replies or notes.
    #[error("support case is closed")]
    CaseClosed,
    /// Participant's role is not allowed to perform `action`.
    #[error("participant `{account_id}` with role `{role:?}` is forbidden from `{action}`")]
    ForbiddenRole {
        /// Account ID.
        account_id: String,
        /// Participant role.
        role: ParticipantRole,
        /// Attempted action label.
        action: String,
    },
    /// Case is already assigned to `current_assignee`.
    #[error("support case is already assigned to `{current_assignee}`")]
    AlreadyAssigned {
        /// Existing operator assignee.
        current_assignee: String,
    },
    /// Optimistic version check failed.
    #[error("case version mismatch: expected {expected}, actual {actual}")]
    VersionMismatch {
        /// Expected version.
        expected: u64,
        /// Current case version.
        actual: u64,
    },
    /// Assignment target is not an active operator on the case.
    #[error("assignee `{account_id}` is not an active operator on this case")]
    InvalidAssignee {
        /// Invalid target account ID.
        account_id: String,
    },
    /// Message text was empty or whitespace-only.
    #[error("message text must not be empty")]
    EmptyMessage,
    /// Canonical message ID already exists in this case.
    #[error("duplicate message_id `{message_id}`")]
    DuplicateMessageId {
        /// Conflicting message ID.
        message_id: String,
    },
    /// Inbound remote message matches a previously recorded origin or outbound copy (echo).
    #[error("echo ignored for remote message `{remote_message_id}`")]
    EchoIgnored {
        /// Remote platform message ID.
        remote_message_id: String,
    },
    /// Inbound remote event ID was already applied (duplicate delivery or restart replay).
    #[error("duplicate remote event `{remote_event_id}` on integration `{integration_id}`")]
    DuplicateRemoteEvent {
        /// Integration ID.
        integration_id: String,
        /// Remote event ID.
        remote_event_id: String,
    },
    /// Referenced binding does not exist on this case.
    #[error("unknown chat binding `{binding_id}`")]
    UnknownBinding {
        /// Missing binding ID.
        binding_id: String,
    },
    /// Referenced message does not exist on this case.
    #[error("message `{message_id}` not found")]
    MessageNotFound {
        /// Missing message ID.
        message_id: String,
    },
    /// Message was already deleted and cannot be edited or resurrected (`M14`).
    #[error("message `{message_id}` has been deleted")]
    MessageDeleted {
        /// Deleted message ID.
        message_id: String,
    },
    /// Stale message version supplied for edit/delete (`M14`).
    #[error("stale message version for `{message_id}`: expected {expected}, current {current}")]
    StaleMessageVersion {
        /// Message ID.
        message_id: String,
        /// Version supplied by caller.
        expected: u64,
        /// Current committed message version.
        current: u64,
    },
    /// Attempted to widen message visibility from `InternalStaff` to `ExternalClient` (`M14`).
    #[error(
        "widening message `{message_id}` visibility from internal_staff to external_client is forbidden"
    )]
    AudienceWideningForbidden {
        /// Message ID.
        message_id: String,
    },
    /// Reaction toggle matches current state (echo or duplicate toggle, `M16`).
    #[error("reaction `{emoji}` on `{message_id}` is already in the requested state")]
    ReactionNoOp {
        /// Message ID.
        message_id: String,
        /// Emoji token.
        emoji: String,
    },
}

impl Aggregate for SupportCase {
    type Command = SupportCommand;
    type Event = SupportEvent;
    type Rejection = SupportRejection;

    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive single-dispatch decision table across SupportCommand variants"
    )]
    fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        match command {
            SupportCommand::OpenCase {
                org_id,
                case_id,
                client_account_id,
                subject,
            } => {
                if self.is_initialized() {
                    return Err(SupportRejection::AlreadyInitialized);
                }
                Ok(SupportEvent::CaseOpened {
                    org_id: org_id.clone(),
                    case_id: case_id.clone(),
                    client_account_id: client_account_id.clone(),
                    subject: subject.clone(),
                })
            }
            SupportCommand::UpsertParticipant {
                org_id,
                participant,
            } => {
                self.require_org(org_id)?;
                if &participant.org_id != org_id {
                    return Err(SupportRejection::OrganizationMismatch {
                        expected: org_id.to_string(),
                        got: participant.org_id.to_string(),
                    });
                }
                Ok(SupportEvent::ParticipantUpserted {
                    participant: participant.clone(),
                })
            }
            SupportCommand::AttachBinding { org_id, binding } => {
                self.require_org(org_id)?;
                if &binding.org_id != org_id {
                    return Err(SupportRejection::OrganizationMismatch {
                        expected: org_id.to_string(),
                        got: binding.org_id.to_string(),
                    });
                }
                Ok(SupportEvent::BindingAttached {
                    binding: binding.clone(),
                })
            }
            SupportCommand::Assign {
                org_id,
                actor_account_id,
                assignee_account_id,
                expected_version,
            } => {
                self.require_org(org_id)?;
                let actor = self.require_active_participant(actor_account_id)?;
                if !matches!(
                    actor.role,
                    ParticipantRole::Operator | ParticipantRole::System
                ) {
                    return Err(SupportRejection::ForbiddenRole {
                        account_id: actor_account_id.clone(),
                        role: actor.role,
                        action: String::from("assign"),
                    });
                }
                if self.status == CaseStatus::Closed {
                    return Err(SupportRejection::CaseClosed);
                }
                if let Some(expected) = expected_version
                    && *expected != self.version
                {
                    return Err(SupportRejection::VersionMismatch {
                        expected: *expected,
                        actual: self.version,
                    });
                }
                if let Some(current) = &self.assignee_account_id {
                    return Err(SupportRejection::AlreadyAssigned {
                        current_assignee: current.clone(),
                    });
                }
                let valid_assignee = self.participants.get(assignee_account_id).is_some_and(|p| {
                    p.access == ParticipantAccess::Active && p.role == ParticipantRole::Operator
                });
                if !valid_assignee {
                    return Err(SupportRejection::InvalidAssignee {
                        account_id: assignee_account_id.clone(),
                    });
                }
                Ok(SupportEvent::OperatorAssigned {
                    actor_account_id: actor_account_id.clone(),
                    assignee_account_id: assignee_account_id.clone(),
                    case_version: self.version.saturating_add(1),
                })
            }
            SupportCommand::PostPublicReply {
                org_id,
                actor_account_id,
                message_id,
                text,
                in_reply_to,
                reply_to_remote,
                origin_binding_id,
                origin_remote,
                remote_event_id,
            } => self.decide_message(
                org_id,
                actor_account_id,
                message_id,
                text,
                BindingVisibility::ExternalClient,
                in_reply_to.as_deref(),
                reply_to_remote.as_ref(),
                origin_binding_id.as_deref(),
                origin_remote.as_ref(),
                remote_event_id.as_deref(),
            ),
            SupportCommand::PostInternalNote {
                org_id,
                actor_account_id,
                message_id,
                text,
                in_reply_to,
                reply_to_remote,
                origin_binding_id,
                origin_remote,
                remote_event_id,
            } => self.decide_message(
                org_id,
                actor_account_id,
                message_id,
                text,
                BindingVisibility::InternalStaff,
                in_reply_to.as_deref(),
                reply_to_remote.as_ref(),
                origin_binding_id.as_deref(),
                origin_remote.as_ref(),
                remote_event_id.as_deref(),
            ),
            SupportCommand::RevokeParticipant {
                org_id,
                actor_account_id,
                target_account_id,
            } => {
                self.require_org(org_id)?;
                let actor = self.require_active_participant(actor_account_id)?;
                if !matches!(
                    actor.role,
                    ParticipantRole::Operator | ParticipantRole::System
                ) {
                    return Err(SupportRejection::ForbiddenRole {
                        account_id: actor_account_id.clone(),
                        role: actor.role,
                        action: String::from("revoke_participant"),
                    });
                }
                if !self.participants.contains_key(target_account_id) {
                    return Err(SupportRejection::UnknownParticipant {
                        account_id: target_account_id.clone(),
                    });
                }
                Ok(SupportEvent::ParticipantRevoked {
                    actor_account_id: actor_account_id.clone(),
                    target_account_id: target_account_id.clone(),
                    case_version: self.version.saturating_add(1),
                })
            }
            SupportCommand::CloseCase {
                org_id,
                actor_account_id,
            } => {
                self.require_org(org_id)?;
                let actor = self.require_active_participant(actor_account_id)?;
                if !matches!(
                    actor.role,
                    ParticipantRole::Operator | ParticipantRole::System
                ) {
                    return Err(SupportRejection::ForbiddenRole {
                        account_id: actor_account_id.clone(),
                        role: actor.role,
                        action: String::from("close_case"),
                    });
                }
                if self.status == CaseStatus::Closed {
                    return Err(SupportRejection::CaseClosed);
                }
                Ok(SupportEvent::CaseClosed {
                    actor_account_id: actor_account_id.clone(),
                    case_version: self.version.saturating_add(1),
                })
            }
            SupportCommand::RecordCopyOutcome {
                org_id,
                message_id,
                binding_id,
                version,
                integration_id,
                status,
                remote_message_id,
                remote_thread_id,
            } => {
                self.require_org(org_id)?;
                let Some(binding) = self.bindings.get(binding_id) else {
                    return Err(SupportRejection::UnknownBinding {
                        binding_id: binding_id.clone(),
                    });
                };
                Ok(SupportEvent::CopyOutcomeRecorded {
                    copy: MessageCopy {
                        message_id: message_id.clone(),
                        version: *version,
                        org_id: org_id.clone(),
                        case_id: self.case_id.clone(),
                        binding_id: binding_id.clone(),
                        integration_id: integration_id.clone(),
                        remote_message_id: remote_message_id.clone(),
                        remote_thread_id: remote_thread_id.clone(),
                        status: *status,
                    },
                    channel: binding.channel.clone(),
                    conversation_id: binding.thread.conversation_id.clone(),
                })
            }
            SupportCommand::EditMessage {
                org_id,
                actor_account_id,
                message_id,
                expected_version,
                new_text,
                requested_visibility,
            } => {
                self.require_org(org_id)?;
                let actor = self.require_active_participant(actor_account_id)?;
                if self.status == CaseStatus::Closed {
                    return Err(SupportRejection::CaseClosed);
                }
                if new_text.trim().is_empty() {
                    return Err(SupportRejection::EmptyMessage);
                }
                let Some(msg) = self.messages.iter().find(|m| m.message_id == *message_id) else {
                    return Err(SupportRejection::MessageNotFound {
                        message_id: message_id.clone(),
                    });
                };
                if msg.deleted {
                    return Err(SupportRejection::MessageDeleted {
                        message_id: message_id.clone(),
                    });
                }
                if *expected_version != msg.version {
                    return Err(SupportRejection::StaleMessageVersion {
                        message_id: message_id.clone(),
                        expected: *expected_version,
                        current: msg.version,
                    });
                }
                if *requested_visibility == Some(BindingVisibility::ExternalClient)
                    && msg.visibility == BindingVisibility::InternalStaff
                {
                    return Err(SupportRejection::AudienceWideningForbidden {
                        message_id: message_id.clone(),
                    });
                }
                let allowed = msg.author_account_id == *actor_account_id
                    || matches!(
                        actor.role,
                        ParticipantRole::Operator | ParticipantRole::System
                    );
                if !allowed {
                    return Err(SupportRejection::ForbiddenRole {
                        account_id: actor_account_id.clone(),
                        role: actor.role,
                        action: String::from("edit_message"),
                    });
                }
                Ok(SupportEvent::MessageEdited {
                    message_id: message_id.clone(),
                    new_version: msg.version.saturating_add(1),
                    new_text: new_text.clone(),
                    case_version: self.version.saturating_add(1),
                })
            }
            SupportCommand::DeleteMessage {
                org_id,
                actor_account_id,
                message_id,
                expected_version,
            } => {
                self.require_org(org_id)?;
                let actor = self.require_active_participant(actor_account_id)?;
                if self.status == CaseStatus::Closed {
                    return Err(SupportRejection::CaseClosed);
                }
                let Some(msg) = self.messages.iter().find(|m| m.message_id == *message_id) else {
                    return Err(SupportRejection::MessageNotFound {
                        message_id: message_id.clone(),
                    });
                };
                if msg.deleted {
                    return Err(SupportRejection::MessageDeleted {
                        message_id: message_id.clone(),
                    });
                }
                if *expected_version != msg.version {
                    return Err(SupportRejection::StaleMessageVersion {
                        message_id: message_id.clone(),
                        expected: *expected_version,
                        current: msg.version,
                    });
                }
                let allowed = msg.author_account_id == *actor_account_id
                    || matches!(
                        actor.role,
                        ParticipantRole::Operator | ParticipantRole::System
                    );
                if !allowed {
                    return Err(SupportRejection::ForbiddenRole {
                        account_id: actor_account_id.clone(),
                        role: actor.role,
                        action: String::from("delete_message"),
                    });
                }
                Ok(SupportEvent::MessageDeleted {
                    message_id: message_id.clone(),
                    new_version: msg.version.saturating_add(1),
                    case_version: self.version.saturating_add(1),
                })
            }
            SupportCommand::PostMessageWithAttachments {
                org_id,
                actor_account_id,
                message_id,
                text,
                visibility,
                attachments,
                origin_binding_id,
            } => {
                let mut ev = self.decide_message(
                    org_id,
                    actor_account_id,
                    message_id,
                    text,
                    *visibility,
                    None,
                    None,
                    origin_binding_id.as_deref(),
                    None,
                    None,
                )?;
                if let SupportEvent::MessageRecorded {
                    ref mut message, ..
                } = ev
                {
                    message.attachments.clone_from(attachments);
                }
                Ok(ev)
            }
            SupportCommand::ToggleReaction {
                org_id,
                actor_account_id,
                message_id,
                emoji,
                added,
                integration_id,
                remote_event_id,
            } => {
                self.require_org(org_id)?;
                let actor = self.require_active_participant(actor_account_id)?;
                if self.status == CaseStatus::Closed {
                    return Err(SupportRejection::CaseClosed);
                }
                if let (Some(int_id), Some(ev_id)) = (integration_id, remote_event_id)
                    && self.has_seen_remote_event(int_id, ev_id)
                {
                    return Err(SupportRejection::DuplicateRemoteEvent {
                        integration_id: int_id.to_string(),
                        remote_event_id: ev_id.clone(),
                    });
                }
                let Some(msg) = self.messages.iter().find(|m| m.message_id == *message_id) else {
                    return Err(SupportRejection::MessageNotFound {
                        message_id: message_id.clone(),
                    });
                };
                if msg.visibility == BindingVisibility::InternalStaff
                    && !actor.role.can_view_internal_notes()
                {
                    return Err(SupportRejection::ForbiddenRole {
                        account_id: actor_account_id.clone(),
                        role: actor.role,
                        action: String::from("toggle_reaction"),
                    });
                }
                let already_present = self
                    .reactions
                    .get(&(message_id.clone(), emoji.clone()))
                    .is_some_and(|set| set.contains(actor_account_id));
                if *added == already_present {
                    return Err(SupportRejection::ReactionNoOp {
                        message_id: message_id.clone(),
                        emoji: emoji.clone(),
                    });
                }
                let remote_event_key = integration_id.clone().zip(remote_event_id.clone());
                Ok(SupportEvent::ReactionToggled {
                    message_id: message_id.clone(),
                    actor_account_id: actor_account_id.clone(),
                    emoji: emoji.clone(),
                    added: *added,
                    case_version: self.version.saturating_add(1),
                    remote_event_key,
                })
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "exhaustive deterministic replay fold across SupportEvent variants"
    )]
    fn evolve(&self, event: &Self::Event) -> Self {
        let mut next = self.clone();
        match event {
            SupportEvent::CaseOpened {
                org_id,
                case_id,
                client_account_id,
                subject,
            } => {
                next.org_id = Some(org_id.clone());
                next.case_id.clone_from(case_id);
                next.client_account_id.clone_from(client_account_id);
                next.subject.clone_from(subject);
                next.status = CaseStatus::Open;
                next.version = 1;
                next.participants.insert(
                    client_account_id.clone(),
                    CaseParticipant {
                        org_id: org_id.clone(),
                        case_id: case_id.clone(),
                        account_id: client_account_id.clone(),
                        role: ParticipantRole::Client,
                        access: ParticipantAccess::Active,
                    },
                );
            }
            SupportEvent::ParticipantUpserted { participant } => {
                next.version = next.version.saturating_add(1);
                if participant.access == ParticipantAccess::Active {
                    next.revoked_at_version.remove(&participant.account_id);
                }
                next.participants
                    .insert(participant.account_id.clone(), participant.clone());
            }
            SupportEvent::BindingAttached { binding } => {
                next.version = next.version.saturating_add(1);
                next.bindings
                    .insert(binding.binding_id.clone(), binding.clone());
            }
            SupportEvent::OperatorAssigned {
                assignee_account_id,
                case_version,
                ..
            } => {
                next.assignee_account_id = Some(assignee_account_id.clone());
                next.version = *case_version;
            }
            SupportEvent::MessageRecorded {
                message,
                case_version,
                remote_event_key,
            } => {
                next.version = *case_version;
                if let Some(ev_key) = remote_event_key {
                    next.seen_remote_events.insert(ev_key.clone());
                }
                if let Some(origin) = &message.origin_remote {
                    let binding_id = message
                        .origin_binding_id
                        .clone()
                        .unwrap_or_else(|| format!("origin:{}", origin.conversation_id));
                    next.remote_index.insert(
                        RemoteLookupKey::from_ref(origin),
                        RemoteCopyLink {
                            message_id: message.message_id.clone(),
                            binding_id: binding_id.clone(),
                            version: message.version,
                            is_outbound_copy: false,
                        },
                    );
                    if let Some(org_id) = &next.org_id {
                        next.copies.insert(
                            (message.message_id.clone(), binding_id.clone()),
                            MessageCopy {
                                message_id: message.message_id.clone(),
                                version: message.version,
                                org_id: org_id.clone(),
                                case_id: next.case_id.clone(),
                                binding_id,
                                integration_id: origin.integration_id.clone(),
                                remote_message_id: Some(origin.remote_message_id.clone()),
                                remote_thread_id: origin.thread_id.clone(),
                                status: CopySyncStatus::Delivered,
                            },
                        );
                    }
                }
                for binding in next
                    .eligible_bindings_for(message.visibility, message.origin_binding_id.as_deref())
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>()
                {
                    if let Some(org_id) = &next.org_id {
                        next.copies.insert(
                            (message.message_id.clone(), binding.binding_id.clone()),
                            MessageCopy {
                                message_id: message.message_id.clone(),
                                version: message.version,
                                org_id: org_id.clone(),
                                case_id: next.case_id.clone(),
                                binding_id: binding.binding_id,
                                integration_id: binding.integration_id,
                                remote_message_id: None,
                                remote_thread_id: binding.thread.thread_id,
                                status: CopySyncStatus::Queued,
                            },
                        );
                    }
                }
                next.messages.push(message.clone());
            }
            SupportEvent::ParticipantRevoked {
                target_account_id,
                case_version,
                ..
            } => {
                next.version = *case_version;
                if let Some(part) = next.participants.get_mut(target_account_id) {
                    part.access = ParticipantAccess::Revoked;
                }
                next.revoked_at_version
                    .entry(target_account_id.clone())
                    .or_insert(*case_version);
            }
            SupportEvent::CaseClosed { case_version, .. } => {
                next.version = *case_version;
                next.status = CaseStatus::Closed;
            }
            SupportEvent::CopyOutcomeRecorded {
                copy,
                channel,
                conversation_id,
            } => {
                next.version = next.version.saturating_add(1);
                if let Some(remote_id) = &copy.remote_message_id {
                    next.remote_index.insert(
                        RemoteLookupKey {
                            integration_id: copy.integration_id.clone(),
                            channel: channel.clone(),
                            conversation_id: conversation_id.clone(),
                            remote_message_id: remote_id.clone(),
                        },
                        RemoteCopyLink {
                            message_id: copy.message_id.clone(),
                            binding_id: copy.binding_id.clone(),
                            version: copy.version,
                            is_outbound_copy: true,
                        },
                    );
                }
                next.copies.insert(
                    (copy.message_id.clone(), copy.binding_id.clone()),
                    copy.clone(),
                );
            }
            SupportEvent::MessageEdited {
                message_id,
                new_version,
                new_text,
                case_version,
            } => {
                next.version = *case_version;
                if let Some(msg) = next
                    .messages
                    .iter_mut()
                    .find(|m| m.message_id == *message_id)
                {
                    msg.version = *new_version;
                    msg.text.clone_from(new_text);
                }
            }
            SupportEvent::MessageDeleted {
                message_id,
                new_version,
                case_version,
            } => {
                next.version = *case_version;
                if let Some(msg) = next
                    .messages
                    .iter_mut()
                    .find(|m| m.message_id == *message_id)
                {
                    msg.version = *new_version;
                    msg.deleted = true;
                }
            }
            SupportEvent::ReactionToggled {
                message_id,
                actor_account_id,
                emoji,
                added,
                case_version,
                remote_event_key,
            } => {
                next.version = *case_version;
                if let Some(ev_key) = remote_event_key {
                    next.seen_remote_events.insert(ev_key.clone());
                }
                let entry = next
                    .reactions
                    .entry((message_id.clone(), emoji.clone()))
                    .or_default();
                if *added {
                    entry.insert(actor_account_id.clone());
                } else {
                    entry.remove(actor_account_id);
                }
            }
        }
        next
    }
}

/// Outbound delivery job persisted atomically in [`DurableHost`](relega_storage::DurableHost)
/// outbox alongside the committed [`SupportCase`] state and version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryJob {
    /// Owning organization boundary.
    pub org_id: OrganizationId,
    /// Owning case ID.
    pub case_id: String,
    /// Case version at which this job was emitted.
    pub case_version: u64,
    /// Canonical message ID.
    pub message_id: String,
    /// Message content version.
    pub message_version: u64,
    /// Audience visibility of the message.
    pub visibility: BindingVisibility,
    /// Authoring participant account ID.
    pub author_account_id: String,
    /// Message body text.
    pub text: String,
    /// Canonical parent message ID if this message is a reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_reply_to_message_id: Option<String>,
    /// Target platform's remote message ID to reply to, resolved from `remote_index`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_remote_message_id: Option<String>,
    /// Destination binding ID.
    pub binding_id: String,
    /// Destination integration ID.
    pub integration_id: IntegrationId,
    /// Destination platform channel.
    pub channel: ChannelId,
    /// Destination platform chat/channel ID.
    pub conversation_id: String,
    /// Optional destination thread/topic/`thread_ts` ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    /// Optional participant account owning this binding (re-checked before delivery/retry).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_account_id: Option<String>,
    /// Delivery operation kind (`Create`, `Edit`, `Delete`; defaults to `Create` for wire compat).
    #[serde(default)]
    pub kind: DeliveryJobKind,
    /// Optional attachments evaluated per-channel independently of text delivery (`M15`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<CaseAttachmentRef>,
}

/// Portable support-delivery metadata attached to [`ChannelOptions`] extensions so adapters
/// and mock sinks can inspect canonical case/message/reply coordinates.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportDeliveryMeta {
    /// Case identifier.
    pub case_id: String,
    /// Canonical message identifier.
    pub message_id: String,
    /// Destination binding identifier.
    pub binding_id: String,
    /// Author account identifier.
    pub author_account_id: String,
    /// Target platform remote message ID to reply to, if resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_remote_message_id: Option<String>,
    /// Destination thread ID, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
}

impl ChannelOptionExt for SupportDeliveryMeta {
    fn channel_id() -> ChannelId {
        ChannelId::from_static("support_meta")
    }
}

/// Outcome of submitting one [`SupportCommand`] to [`SupportCaseHost`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SupportSubmitOutcome {
    /// Command committed atomically together with `queued_jobs` outbox jobs (zero network I/O).
    Committed {
        /// Durable inbox sequence number.
        seq: u64,
        /// Resulting case version.
        case_version: u64,
        /// Committed domain fact.
        event: Box<SupportEvent>,
        /// Number of recipient delivery jobs committed in the same transaction.
        queued_jobs: usize,
        /// True when satisfied from an existing durable receipt without adding new jobs.
        duplicate: bool,
    },
    /// Domain aggregate refused the command; zero state changes and zero outbox jobs emitted.
    Rejected {
        /// Typed refusal.
        rejection: SupportRejection,
        /// True when satisfied from a cached durable refusal receipt.
        duplicate: bool,
    },
}

/// Errors returned by [`SupportCaseHost`] and [`SupportDeliveryWorker`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum SupportHostError {
    /// Underlying durable host error (conflict, stale owner, inbox full, storage I/O).
    #[error("support durable host error: {0}")]
    Durable(#[from] DurableError),
    /// Serialization or deserialization failure.
    #[error("support codec error: {0}")]
    Json(#[from] serde_json::Error),
    /// Simulated fault hook aborted before transaction commit (used for crash-atomicity tests).
    #[error("simulated crash before commit")]
    SimulatedCrashBeforeCommit,
    /// Persisted case snapshot uses a newer incompatible schema version (`M18`).
    #[error(
        "unsupported support case schema version {found} (max supported {max_supported}); upgrade runtime before mutating"
    )]
    UnsupportedSchemaVersion {
        /// Schema version stored in durable state.
        found: u32,
        /// Highest schema version supported by this build.
        max_supported: u32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedCommitReply {
    case_version: u64,
    event: SupportEvent,
    queued_jobs: usize,
}

/// Transactional host persisting [`SupportCase`] history, version, facts, and eligible
/// [`DeliveryJob`] outbox entries atomically in one [`DynDurableHost`] decision without
/// executing any network send.
#[derive(Clone)]
pub struct SupportCaseHost {
    host: DynDurableHost,
    owner_id: String,
    owner_epoch: u64,
    receipt_ttl: Option<Duration>,
    locks: Arc<KeyMutex>,
}

impl SupportCaseHost {
    /// Create a transactional support case host over `host` under fenced `(owner_id, owner_epoch)`.
    #[must_use]
    pub fn new(host: DynDurableHost, owner_id: impl Into<String>, owner_epoch: u64) -> Self {
        Self {
            host,
            owner_id: owner_id.into(),
            owner_epoch: owner_epoch.max(1),
            receipt_ttl: Some(Duration::from_hours(24)),
            locks: Arc::new(KeyMutex::new()),
        }
    }

    /// Borrow the underlying [`DynDurableHost`].
    #[must_use]
    pub const fn durable_host(&self) -> &DynDurableHost {
        &self.host
    }

    /// Active owner identifier used for fencing claims.
    #[must_use]
    pub fn owner_id(&self) -> &str {
        &self.owner_id
    }

    /// Active owner fencing epoch.
    #[must_use]
    pub const fn owner_epoch(&self) -> u64 {
        self.owner_epoch
    }

    /// Load the latest committed [`SupportCase`] state for `case_key`, or an uninitialized default.
    pub async fn load_case(&self, case_key: &OmniKey) -> Result<SupportCase, SupportHostError> {
        let addr = case_key.storage_key();
        let Some(actor) = self.host.actor(&addr).await? else {
            return Ok(SupportCase::default());
        };
        if actor.schema_version > SUPPORT_SCHEMA_VERSION {
            return Err(SupportHostError::UnsupportedSchemaVersion {
                found: actor.schema_version,
                max_supported: SUPPORT_SCHEMA_VERSION,
            });
        }
        if actor.snapshot.is_empty() {
            return Ok(SupportCase::default());
        }
        Ok(serde_json::from_slice(&actor.snapshot)?)
    }

    /// Inspect all persisted outbox records for `case_key` in permanent `(seq, index)` order.
    pub async fn outbox_records(
        &self,
        case_key: &OmniKey,
    ) -> Result<Vec<OutboxRecord>, SupportHostError> {
        Ok(self.host.outbox_for(&case_key.storage_key()).await?)
    }

    /// Decode all persisted [`DeliveryJob`]s currently in the outbox for `case_key`.
    pub async fn outbox_jobs(
        &self,
        case_key: &OmniKey,
    ) -> Result<Vec<(OutboxRecord, DeliveryJob)>, SupportHostError> {
        let records = self.outbox_records(case_key).await?;
        let mut out = Vec::with_capacity(records.len());
        for rec in records {
            let job: DeliveryJob = serde_json::from_slice(&rec.payload)?;
            out.push((rec, job));
        }
        Ok(out)
    }

    /// Submit one idempotent [`SupportCommand`] for `case_key`, committing state, version,
    /// facts, and all eligible recipient [`DeliveryJob`]s atomically with zero network sends.
    pub async fn submit(
        &self,
        case_key: &OmniKey,
        command_id: &str,
        command: SupportCommand,
    ) -> Result<SupportSubmitOutcome, SupportHostError> {
        self.submit_with_before_commit_hook(case_key, command_id, command, || true)
            .await
    }

    /// Same as [`Self::submit`], invoking `before_commit` right before `complete_turn`.
    /// Returning `false` aborts prior to commit to verify all-or-none crash atomicity.
    #[expect(
        clippy::too_many_lines,
        reason = "atomic Tx1 admission, FIFO inbox drain, and Tx2 commit loop"
    )]
    pub async fn submit_with_before_commit_hook<F>(
        &self,
        case_key: &OmniKey,
        command_id: &str,
        command: SupportCommand,
        before_commit: F,
    ) -> Result<SupportSubmitOutcome, SupportHostError>
    where
        F: FnOnce() -> bool + Send,
    {
        let addr = case_key.storage_key();
        if let Some(existing) = self.host.actor(&addr).await?
            && existing.schema_version > SUPPORT_SCHEMA_VERSION
        {
            return Err(SupportHostError::UnsupportedSchemaVersion {
                found: existing.schema_version,
                max_supported: SUPPORT_SCHEMA_VERSION,
            });
        }
        let receipt_key = format!("support:{addr}:{command_id}");
        let payload = serde_json::to_vec(&command)?;

        let my_seq = match self
            .host
            .admit(&AdmitRequest {
                address: addr.clone(),
                receipt_key: receipt_key.clone(),
                codec: String::from(SUPPORT_CMD_CODEC),
                payload,
                policy: DeliveryPolicy::AtLeastOnce,
                source_id: None,
                source_stream: None,
                inbox_capacity: SUPPORT_INBOX_CAPACITY,
            })
            .await?
        {
            AdmitOutcome::Accepted { seq, .. } => seq,
            AdmitOutcome::Duplicate {
                seq,
                status,
                cached_outcome,
            } => match status {
                AckStatus::Committed { .. } => {
                    let cached: CachedCommitReply =
                        serde_json::from_slice(cached_outcome.as_deref().unwrap_or_default())?;
                    return Ok(SupportSubmitOutcome::Committed {
                        seq,
                        case_version: cached.case_version,
                        event: Box::new(cached.event),
                        queued_jobs: cached.queued_jobs,
                        duplicate: true,
                    });
                }
                AckStatus::Rejected { .. } => {
                    let rejection: SupportRejection =
                        serde_json::from_slice(cached_outcome.as_deref().unwrap_or_default())?;
                    return Ok(SupportSubmitOutcome::Rejected {
                        rejection,
                        duplicate: true,
                    });
                }
                AckStatus::Accepted { .. } | AckStatus::Delivered | AckStatus::Unknown => seq,
            },
        };

        let _lane = self.locks.lock(addr.clone()).await;
        let mut hook = Some(before_commit);

        loop {
            if let Some(rec) = self.host.receipt(&receipt_key).await? {
                match rec.status {
                    AckStatus::Committed { .. } => {
                        let cached: CachedCommitReply = serde_json::from_slice(
                            rec.cached_outcome.as_deref().unwrap_or_default(),
                        )?;
                        return Ok(SupportSubmitOutcome::Committed {
                            seq: rec.seq,
                            case_version: cached.case_version,
                            event: Box::new(cached.event),
                            queued_jobs: cached.queued_jobs,
                            duplicate: rec.seq != my_seq,
                        });
                    }
                    AckStatus::Rejected { .. } => {
                        let rejection: SupportRejection = serde_json::from_slice(
                            rec.cached_outcome.as_deref().unwrap_or_default(),
                        )?;
                        return Ok(SupportSubmitOutcome::Rejected {
                            rejection,
                            duplicate: rec.seq != my_seq,
                        });
                    }
                    AckStatus::Accepted { .. } | AckStatus::Delivered | AckStatus::Unknown => {}
                }
            }

            let Some(head) = self.host.peek_head(&addr).await? else {
                return Err(DurableError::SequenceMismatch.into());
            };
            let actor = match self.host.actor(&addr).await? {
                Some(existing)
                    if existing.owner_id == self.owner_id
                        && existing.owner_epoch >= self.owner_epoch =>
                {
                    existing
                }
                Some(existing) => {
                    let next_epoch = existing.owner_epoch.max(self.owner_epoch).saturating_add(1);
                    self.host
                        .claim_owner(&addr, &self.owner_id, next_epoch)
                        .await?
                }
                None => {
                    self.host
                        .claim_owner(&addr, &self.owner_id, self.owner_epoch)
                        .await?
                }
            };
            if actor.schema_version > SUPPORT_SCHEMA_VERSION {
                return Err(SupportHostError::UnsupportedSchemaVersion {
                    found: actor.schema_version,
                    max_supported: SUPPORT_SCHEMA_VERSION,
                });
            }
            let state: SupportCase = if actor.snapshot.is_empty() {
                SupportCase::default()
            } else {
                serde_json::from_slice(&actor.snapshot)?
            };
            let head_cmd: SupportCommand = serde_json::from_slice(&head.payload)?;

            if head.seq == my_seq
                && let Some(check) = hook.take()
                && !check()
            {
                return Err(SupportHostError::SimulatedCrashBeforeCommit);
            }

            match state.decide(&head_cmd) {
                Ok(event) => {
                    let next_state = state.evolve(&event);
                    let jobs = match &event {
                        SupportEvent::MessageRecorded { message, .. } => next_state
                            .build_delivery_jobs_with_kind(message, DeliveryJobKind::Create),
                        SupportEvent::MessageEdited { message_id, .. } => next_state
                            .messages
                            .iter()
                            .find(|m| m.message_id == *message_id)
                            .map(|m| {
                                next_state.build_delivery_jobs_with_kind(m, DeliveryJobKind::Edit)
                            })
                            .unwrap_or_default(),
                        SupportEvent::MessageDeleted { message_id, .. } => next_state
                            .messages
                            .iter()
                            .find(|m| m.message_id == *message_id)
                            .map(|m| {
                                next_state.build_delivery_jobs_with_kind(m, DeliveryJobKind::Delete)
                            })
                            .unwrap_or_default(),
                        SupportEvent::CaseOpened { .. }
                        | SupportEvent::ParticipantUpserted { .. }
                        | SupportEvent::BindingAttached { .. }
                        | SupportEvent::OperatorAssigned { .. }
                        | SupportEvent::ParticipantRevoked { .. }
                        | SupportEvent::CaseClosed { .. }
                        | SupportEvent::CopyOutcomeRecorded { .. }
                        | SupportEvent::ReactionToggled { .. } => Vec::new(),
                    };
                    let mut effects = Vec::with_capacity(jobs.len());
                    for job in &jobs {
                        effects.push(OutboxSpec {
                            target: format!("binding:{}", job.binding_id),
                            payload: serde_json::to_vec(job)?,
                            idempotent: false,
                        });
                    }
                    let cached_reply = CachedCommitReply {
                        case_version: next_state.version,
                        event: event.clone(),
                        queued_jobs: effects.len(),
                    };
                    let fact = FactSpec {
                        stream_id: format!("support-stream:{addr}"),
                        schema_version: SUPPORT_SCHEMA_VERSION,
                        payload: serde_json::to_vec(&event)?,
                    };
                    let _ = self
                        .host
                        .complete_turn(TurnCommit {
                            address: addr.clone(),
                            expected_seq: head.seq,
                            expected_revision: actor.revision,
                            owner_id: actor.owner_id,
                            owner_epoch: actor.owner_epoch,
                            kind: TurnCommitKind::Commit {
                                schema_version: SUPPORT_SCHEMA_VERSION,
                                next_snapshot: serde_json::to_vec(&next_state)?,
                                cached_reply: Some(serde_json::to_vec(&cached_reply)?),
                                operation_key: None,
                                facts: vec![fact],
                                effects,
                            },
                            receipt_ttl: self.receipt_ttl,
                        })
                        .await?;
                    if head.seq == my_seq {
                        return Ok(SupportSubmitOutcome::Committed {
                            seq: head.seq,
                            case_version: next_state.version,
                            event: Box::new(event),
                            queued_jobs: cached_reply.queued_jobs,
                            duplicate: false,
                        });
                    }
                }
                Err(rejection) => {
                    let _ = self
                        .host
                        .complete_turn(TurnCommit {
                            address: addr.clone(),
                            expected_seq: head.seq,
                            expected_revision: actor.revision,
                            owner_id: actor.owner_id,
                            owner_epoch: actor.owner_epoch,
                            kind: TurnCommitKind::Reject {
                                cached_rejection: serde_json::to_vec(&rejection)?,
                            },
                            receipt_ttl: self.receipt_ttl,
                        })
                        .await?;
                    if head.seq == my_seq {
                        return Ok(SupportSubmitOutcome::Rejected {
                            rejection,
                            duplicate: false,
                        });
                    }
                }
            }
        }
    }
}

/// Outcome of one outbox delivery step in [`SupportDeliveryWorker`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeliveryStepOutcome {
    /// No pending delivery jobs remain for this case.
    Idle,
    /// Delivery succeeded and both the outbox record and `SupportCase` copy ledger were updated.
    Delivered {
        /// Permanent effect ID.
        effect_id: DurableEffectId,
        /// Executed job.
        job: DeliveryJob,
        /// Authoritative remote platform message ID, if reported by the sink.
        remote_message_id: Option<String>,
        /// Authoritative remote thread/topic ID, if reported by the sink.
        remote_thread_id: Option<String>,
    },
    /// Delivery was suppressed before send because binding or participant access was revoked.
    SuppressedAccessRevoked {
        /// Permanent effect ID.
        effect_id: DurableEffectId,
        /// Suppressed job.
        job: DeliveryJob,
    },
    /// No sink was registered for this binding/channel; never falsely marked delivered.
    NoSender {
        /// Permanent effect ID.
        effect_id: DurableEffectId,
        /// Unsent job.
        job: DeliveryJob,
    },
    /// Non-ambiguous delivery failure recorded as retryable or permanently failed.
    Failed {
        /// Permanent effect ID.
        effect_id: DurableEffectId,
        /// Failed job.
        job: DeliveryJob,
        /// Resulting outbox status (`Pending` with backoff or `Failed`).
        status: EffectStatus,
        /// Error detail.
        error: String,
    },
    /// Delivery outcome is `Unknown` (transport ambiguity or prior worker crash between send
    /// and remote-ID persistence); blocks dependent deliveries until reconciled.
    BlockedByUnknown {
        /// Blocking effect ID.
        effect_id: DurableEffectId,
        /// Blocked job, if decoded.
        job: Option<DeliveryJob>,
    },
    /// Simulated crash occurred after the external platform accepted the send and BEFORE
    /// recording the remote ID or acknowledging the outbox claim.
    SimulatedCrashAfterSend {
        /// Effect left in `Claimed` state on disk.
        effect_id: DurableEffectId,
        /// Delivered job whose remote ID was not yet persisted.
        job: DeliveryJob,
        /// Observed sink response before the simulated crash.
        unsaved_status: PushDeliveryStatus,
    },
    /// Destination channel does not natively support this mutation (`Edit` / `Delete`, `M14`).
    UnsupportedOperation {
        /// Permanent effect ID.
        effect_id: DurableEffectId,
        /// Skipped mutation job.
        job: DeliveryJob,
        /// Mutation kind that the platform does not support.
        operation: DeliveryJobKind,
        /// Declared fallback behavior from [`ChannelMutationSupport`].
        behavior: UnsupportedOpBehavior,
        /// Human-readable reason explaining the platform limitation.
        reason: String,
    },
}

/// Operator reconciliation decision for a blocked `Unknown` delivery effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconcileDeliveryAction {
    /// External receiver confirmed delivery with optional authoritative remote IDs.
    ConfirmDelivered {
        /// Confirmed remote platform message ID.
        remote_message_id: Option<String>,
        /// Confirmed remote thread/topic ID.
        remote_thread_id: Option<String>,
    },
    /// Receiver confirmed absence; reset effect back to `Pending` for resend.
    RequeuePending,
    /// Mark permanently failed without resending.
    MarkFailed,
}

type IntegrationSinkMap = Arc<RwLock<BTreeMap<(IntegrationId, ChannelId), Arc<dyn OmniPushSink>>>>;
type ChannelSinkMap = Arc<RwLock<BTreeMap<ChannelId, Arc<dyn OmniPushSink>>>>;

/// Outbox delivery worker decoupled from [`SupportCaseHost::submit`], executing durable
/// `claim_next_effect` claims so direct calls and background workers never double-send.
#[derive(Clone)]
pub struct SupportDeliveryWorker {
    case_host: SupportCaseHost,
    integration_sinks: IntegrationSinkMap,
    channel_sinks: ChannelSinkMap,
    attachment_policies: Arc<RwLock<BTreeMap<ChannelId, AttachmentPolicy>>>,
    attachment_reports: Arc<RwLock<Vec<AttachmentDeliveryReport>>>,
    attachment_clock_ms: Arc<RwLock<Option<u64>>>,
    retry_backoff: Duration,
    max_attempts: u32,
    claim_locks: Arc<KeyMutex>,
}

impl SupportDeliveryWorker {
    /// Create a delivery worker attached to `case_host`.
    #[must_use]
    pub fn new(case_host: SupportCaseHost) -> Self {
        Self {
            case_host,
            integration_sinks: Arc::new(RwLock::new(BTreeMap::new())),
            channel_sinks: Arc::new(RwLock::new(BTreeMap::new())),
            attachment_policies: Arc::new(RwLock::new(BTreeMap::new())),
            attachment_reports: Arc::new(RwLock::new(Vec::new())),
            attachment_clock_ms: Arc::new(RwLock::new(None)),
            retry_backoff: Duration::from_millis(50),
            max_attempts: 3,
            claim_locks: Arc::new(KeyMutex::new()),
        }
    }

    /// Override the per-channel [`AttachmentPolicy`] used during delivery and re-fetch (`M15`).
    pub fn set_attachment_policy(&self, channel: ChannelId, policy: AttachmentPolicy) {
        self.attachment_policies
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(channel, policy);
    }

    /// Set a deterministic clock override in milliseconds for attachment TTL validation (`M15`).
    pub fn set_attachment_clock_ms(&self, now_ms: Option<u64>) {
        *self
            .attachment_clock_ms
            .write()
            .unwrap_or_else(PoisonError::into_inner) = now_ms;
    }

    /// Inspect all per-attachment validation/delivery reports recorded by this worker (`M15`).
    #[must_use]
    pub fn attachment_reports(&self) -> Vec<AttachmentDeliveryReport> {
        self.attachment_reports
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Validate whether `account_id` may re-fetch `attachment` on `channel` at `now_ms`,
    /// enforcing active case membership, revocation cutoffs, TTL expiry, size, and MIME (`M15`).
    pub async fn validate_attachment_refetch(
        &self,
        case_key: &OmniKey,
        account_id: &str,
        message_id: &str,
        attachment: &CaseAttachmentRef,
        channel: &ChannelId,
        now_ms: u64,
    ) -> Result<AttachmentValidation, SupportHostError> {
        let case = self.case_host.load_case(case_key).await?;
        let has_active_access = case.participants.get(account_id).is_some_and(|p| {
            if p.access != ParticipantAccess::Active {
                return false;
            }
            case.messages
                .iter()
                .find(|m| m.message_id == message_id)
                .is_some_and(|m| {
                    m.visibility == BindingVisibility::ExternalClient
                        || p.role.can_view_internal_notes()
                })
        });
        let policy = self.resolve_attachment_policy(channel);
        Ok(policy.validate(
            attachment.size_bytes,
            &attachment.mime_type,
            attachment.created_at_ms,
            now_ms,
            has_active_access,
        ))
    }

    fn resolve_attachment_policy(&self, channel: &ChannelId) -> AttachmentPolicy {
        self.attachment_policies
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(channel)
            .cloned()
            .unwrap_or_else(|| AttachmentPolicy::for_channel(channel))
    }

    fn current_attachment_now_ms(&self, fallback_ms: u64) -> u64 {
        self.attachment_clock_ms
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .unwrap_or(fallback_ms)
    }

    /// Override retry backoff and attempt limit for retryable failures.
    #[must_use]
    pub const fn with_retry_policy(mut self, retry_backoff: Duration, max_attempts: u32) -> Self {
        self.retry_backoff = retry_backoff;
        self.max_attempts = max_attempts;
        self
    }

    /// Register a sink bound to a specific `(integration_id, channel)`.
    pub fn register_integration_sink(
        &self,
        integration_id: IntegrationId,
        channel: ChannelId,
        sink: Arc<dyn OmniPushSink>,
    ) {
        self.integration_sinks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((integration_id, channel), sink);
    }

    /// Register a fallback sink for any integration on `channel`.
    pub fn register_channel_sink(&self, channel: ChannelId, sink: Arc<dyn OmniPushSink>) {
        self.channel_sinks
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(channel, sink);
    }

    fn resolve_sink(
        &self,
        integration_id: &IntegrationId,
        channel: &ChannelId,
    ) -> Option<Arc<dyn OmniPushSink>> {
        if let Some(sink) = self
            .integration_sinks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(integration_id.clone(), channel.clone()))
            .cloned()
        {
            return Some(sink);
        }
        self.channel_sinks
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(channel)
            .cloned()
    }

    /// Claim and deliver at most one pending outbox job for `case_key`.
    ///
    /// Safe to invoke concurrently from both direct callers and a background worker loop:
    /// every attempt acquires a fenced durable claim before invoking the platform sink.
    pub async fn deliver_next(
        &self,
        case_key: &OmniKey,
    ) -> Result<DeliveryStepOutcome, SupportHostError> {
        self.deliver_next_with_after_send_hook(case_key, |_, _| true)
            .await
    }

    /// Claim and deliver at most one pending outbox job strictly within `binding_id`'s
    /// isolated recipient queue (`M08`), preserving per-binding version ordering while
    /// ensuring 429/backoff/Unknown failures on other recipients never stall this binding.
    pub async fn deliver_next_for_binding(
        &self,
        case_key: &OmniKey,
        binding_id: &str,
    ) -> Result<DeliveryStepOutcome, SupportHostError> {
        self.deliver_next_for_binding_with_hook(case_key, binding_id, |_, _| true)
            .await
    }

    /// Drain all currently claimable delivery jobs strictly for `binding_id` (`M08`).
    pub async fn drain_binding(
        &self,
        case_key: &OmniKey,
        binding_id: &str,
    ) -> Result<Vec<DeliveryStepOutcome>, SupportHostError> {
        let mut outcomes = Vec::new();
        loop {
            let step = self.deliver_next_for_binding(case_key, binding_id).await?;
            let done = matches!(
                step,
                DeliveryStepOutcome::Idle
                    | DeliveryStepOutcome::BlockedByUnknown { .. }
                    | DeliveryStepOutcome::SimulatedCrashAfterSend { .. }
                    | DeliveryStepOutcome::NoSender { .. }
                    | DeliveryStepOutcome::Failed {
                        status: EffectStatus::Pending,
                        ..
                    }
            );
            if !matches!(step, DeliveryStepOutcome::Idle) {
                outcomes.push(step);
            }
            if done {
                break;
            }
        }
        Ok(outcomes)
    }

    /// Drain every distinct recipient binding present in `case_key`'s outbox **independently**
    /// (`M08`), so a rate-limited, slow, permanently failed, or `Unknown` platform never slows
    /// down or blocks healthy recipients.
    pub async fn drain_all_bindings(
        &self,
        case_key: &OmniKey,
    ) -> Result<BTreeMap<String, Vec<DeliveryStepOutcome>>, SupportHostError> {
        let jobs = self.case_host.outbox_jobs(case_key).await?;
        let binding_ids: BTreeSet<String> = jobs.into_iter().map(|(_, j)| j.binding_id).collect();
        let mut per_binding = BTreeMap::new();
        for binding_id in binding_ids {
            let steps = self.drain_binding(case_key, &binding_id).await?;
            per_binding.insert(binding_id, steps);
        }
        Ok(per_binding)
    }

    /// Drain all currently claimable delivery jobs for `case_key` until `Idle` or blocked.
    pub async fn drain_case(
        &self,
        case_key: &OmniKey,
    ) -> Result<Vec<DeliveryStepOutcome>, SupportHostError> {
        let mut outcomes = Vec::new();
        loop {
            let step = self.deliver_next(case_key).await?;
            let done = matches!(
                step,
                DeliveryStepOutcome::Idle
                    | DeliveryStepOutcome::BlockedByUnknown { .. }
                    | DeliveryStepOutcome::SimulatedCrashAfterSend { .. }
                    | DeliveryStepOutcome::NoSender { .. }
            );
            if !matches!(step, DeliveryStepOutcome::Idle) {
                outcomes.push(step);
            }
            if done {
                break;
            }
        }
        Ok(outcomes)
    }

    /// Same as [`Self::deliver_next`], invoking `after_send_before_record` right after the
    /// network sink returns and before persisting the remote ID / outbox acknowledgment.
    /// Returning `false` simulates a crash between network send and durable ID write.
    pub async fn deliver_next_with_after_send_hook<F>(
        &self,
        case_key: &OmniKey,
        after_send_before_record: F,
    ) -> Result<DeliveryStepOutcome, SupportHostError>
    where
        F: FnOnce(&DeliveryJob, &PushDeliveryStatus) -> bool + Send,
    {
        self.deliver_next_filtered(case_key, None, after_send_before_record)
            .await
    }

    /// Same as [`Self::deliver_next_for_binding`] with an optional post-send fault hook.
    pub async fn deliver_next_for_binding_with_hook<F>(
        &self,
        case_key: &OmniKey,
        binding_id: &str,
        after_send_before_record: F,
    ) -> Result<DeliveryStepOutcome, SupportHostError>
    where
        F: FnOnce(&DeliveryJob, &PushDeliveryStatus) -> bool + Send,
    {
        self.deliver_next_filtered(case_key, Some(binding_id), after_send_before_record)
            .await
    }

    #[expect(
        clippy::too_many_lines,
        reason = "fenced durable effect claim, access re-check, sink dispatch, and copy ledger commit"
    )]
    async fn deliver_next_filtered<F>(
        &self,
        case_key: &OmniKey,
        binding_filter: Option<&str>,
        after_send_before_record: F,
    ) -> Result<DeliveryStepOutcome, SupportHostError>
    where
        F: FnOnce(&DeliveryJob, &PushDeliveryStatus) -> bool + Send,
    {
        let addr = case_key.storage_key();
        let lock_key = binding_filter.map_or_else(|| addr.clone(), |b| format!("{addr}:lane:{b}"));
        let _claim_guard = self.claim_locks.lock(lock_key).await;
        let durable = self.case_host.durable_host();

        let Some(actor) = durable.actor(&addr).await? else {
            return Ok(DeliveryStepOutcome::Idle);
        };
        let (owner_id, owner_epoch) = if actor.owner_id == self.case_host.owner_id()
            && actor.owner_epoch >= self.case_host.owner_epoch()
        {
            (actor.owner_id, actor.owner_epoch)
        } else {
            let next_epoch = actor
                .owner_epoch
                .max(self.case_host.owner_epoch())
                .saturating_add(1);
            let claimed = durable
                .claim_owner(&addr, self.case_host.owner_id(), next_epoch)
                .await?;
            (claimed.owner_id, claimed.owner_epoch)
        };

        let claim_res = match binding_filter {
            Some(binding_id) => {
                let target = format!("binding:{binding_id}");
                durable
                    .claim_next_effect_for_target(&addr, &target, &owner_id, owner_epoch)
                    .await
            }
            None => {
                durable
                    .claim_next_effect(&addr, &owner_id, owner_epoch)
                    .await
            }
        };
        let record = match claim_res {
            Ok(Some(rec)) => rec,
            Ok(None) => return Ok(DeliveryStepOutcome::Idle),
            Err(DurableError::BlockedByUnknown(effect_id)) => {
                let job = self.find_job_for_effect(case_key, &effect_id).await?;
                if let Some(j) = &job {
                    self.record_copy_outcome(
                        case_key,
                        j,
                        CopySyncStatus::Unknown,
                        None,
                        None,
                        "unknown",
                    )
                    .await?;
                }
                return Ok(DeliveryStepOutcome::BlockedByUnknown { effect_id, job });
            }
            Err(err) => return Err(err.into()),
        };

        let mut job: DeliveryJob = serde_json::from_slice(&record.payload)?;
        let current_case = self.case_host.load_case(case_key).await?;

        if !current_case.check_binding_delivery_allowed(&job.binding_id, job.visibility) {
            let _ = durable
                .mark_effect_retry_or_fail(
                    &record.id,
                    &owner_id,
                    owner_epoch,
                    "access_revoked",
                    None,
                    1,
                )
                .await?;
            self.record_copy_outcome(
                case_key,
                &job,
                CopySyncStatus::Failed,
                None,
                None,
                "revoked",
            )
            .await?;
            return Ok(DeliveryStepOutcome::SuppressedAccessRevoked {
                effect_id: record.id,
                job,
            });
        }

        // M14: surface explicit status when a destination channel lacks native edit or delete.
        let mutation_caps = ChannelMutationSupport::for_channel(&job.channel);
        if (job.kind == DeliveryJobKind::Edit && !mutation_caps.supports_edit)
            || (job.kind == DeliveryJobKind::Delete && !mutation_caps.supports_delete)
        {
            let behavior = if job.kind == DeliveryJobKind::Edit {
                mutation_caps.unsupported_edit_behavior
            } else {
                mutation_caps.unsupported_delete_behavior
            };
            let op_name = if job.kind == DeliveryJobKind::Edit {
                "edit"
            } else {
                "delete"
            };
            let reason = format!(
                "unsupported_operation:{op_name} on channel `{}` ({})",
                job.channel, mutation_caps.notes
            );
            let _ = durable
                .mark_effect_retry_or_fail(&record.id, &owner_id, owner_epoch, &reason, None, 1)
                .await?;
            self.record_copy_outcome(
                case_key,
                &job,
                CopySyncStatus::Failed,
                None,
                None,
                "unsupported",
            )
            .await?;
            return Ok(DeliveryStepOutcome::UnsupportedOperation {
                effect_id: record.id,
                operation: job.kind,
                job,
                behavior,
                reason,
            });
        }

        // M15: evaluate attachments per destination channel policy independently of text;
        // invalid/oversized/expired attachments are reported explicitly without dropping text!
        let mut pending_attachment_reports = Vec::new();
        if !job.attachments.is_empty() {
            let policy = self.resolve_attachment_policy(&job.channel);
            let mut valid_attachments = Vec::new();
            for att in &job.attachments {
                let eval_now = self.current_attachment_now_ms(att.created_at_ms);
                let validation = policy.validate(
                    att.size_bytes,
                    &att.mime_type,
                    att.created_at_ms,
                    eval_now,
                    true,
                );
                if validation == AttachmentValidation::Allowed {
                    valid_attachments.push(att.clone());
                }
                pending_attachment_reports.push(AttachmentDeliveryReport {
                    message_id: job.message_id.clone(),
                    binding_id: job.binding_id.clone(),
                    channel: job.channel.clone(),
                    attachment_id: att.attachment_id.clone(),
                    validation,
                    text_delivered: false,
                });
            }
            job.attachments = valid_attachments;
        }

        if job.reply_to_remote_message_id.is_none()
            && let Some(parent_id) = job.in_reply_to_message_id.as_deref()
        {
            job.reply_to_remote_message_id = current_case
                .remote_id_for_binding(parent_id, &job.binding_id)
                .map(str::to_owned);
        }

        let Some(sink) = self.resolve_sink(&job.integration_id, &job.channel) else {
            let _ = durable
                .mark_effect_retry_or_fail(
                    &record.id,
                    &owner_id,
                    owner_epoch,
                    "no_sender",
                    Some(self.retry_backoff),
                    self.max_attempts,
                )
                .await?;
            return Ok(DeliveryStepOutcome::NoSender {
                effect_id: record.id,
                job,
            });
        };

        let (peer, reply) = build_outbound_delivery(&job);
        let status = sink.deliver_push_receipt(&peer, &[reply]).await;

        if !after_send_before_record(&job, &status) {
            return Ok(DeliveryStepOutcome::SimulatedCrashAfterSend {
                effect_id: record.id,
                job,
                unsaved_status: status,
            });
        }

        match status {
            PushDeliveryStatus::Delivered {
                remote_message_id,
                remote_thread_id,
            } => {
                if !pending_attachment_reports.is_empty() {
                    for rep in &mut pending_attachment_reports {
                        rep.text_delivered = true;
                    }
                    self.attachment_reports
                        .write()
                        .unwrap_or_else(PoisonError::into_inner)
                        .extend(pending_attachment_reports);
                }
                durable
                    .mark_effect_delivered(&record.id, &owner_id, owner_epoch)
                    .await?;
                self.record_copy_outcome(
                    case_key,
                    &job,
                    CopySyncStatus::Delivered,
                    remote_message_id.clone(),
                    remote_thread_id.clone(),
                    "delivered",
                )
                .await?;
                Ok(DeliveryStepOutcome::Delivered {
                    effect_id: record.id,
                    job,
                    remote_message_id,
                    remote_thread_id,
                })
            }
            PushDeliveryStatus::Unknown { reason } => {
                durable
                    .mark_effect_unknown(&record.id, &owner_id, owner_epoch, &reason)
                    .await?;
                self.record_copy_outcome(
                    case_key,
                    &job,
                    CopySyncStatus::Unknown,
                    None,
                    None,
                    "unknown",
                )
                .await?;
                Ok(DeliveryStepOutcome::BlockedByUnknown {
                    effect_id: record.id,
                    job: Some(job),
                })
            }
            PushDeliveryStatus::Failed { error, retryable } => {
                let retry_after = retryable.then_some(self.retry_backoff);
                let next_status = durable
                    .mark_effect_retry_or_fail(
                        &record.id,
                        &owner_id,
                        owner_epoch,
                        &error,
                        retry_after,
                        if retryable { self.max_attempts } else { 1 },
                    )
                    .await?;
                if next_status == EffectStatus::Failed {
                    self.record_copy_outcome(
                        case_key,
                        &job,
                        CopySyncStatus::Failed,
                        None,
                        None,
                        "failed",
                    )
                    .await?;
                }
                Ok(DeliveryStepOutcome::Failed {
                    effect_id: record.id,
                    job,
                    status: next_status,
                    error,
                })
            }
            PushDeliveryStatus::NoSender => {
                let _ = durable
                    .mark_effect_retry_or_fail(
                        &record.id,
                        &owner_id,
                        owner_epoch,
                        "no_sender",
                        Some(self.retry_backoff),
                        self.max_attempts,
                    )
                    .await?;
                Ok(DeliveryStepOutcome::NoSender {
                    effect_id: record.id,
                    job,
                })
            }
            PushDeliveryStatus::Queued { .. } => {
                let _ = durable
                    .mark_effect_retry_or_fail(
                        &record.id,
                        &owner_id,
                        owner_epoch,
                        "queued_not_delivered",
                        Some(self.retry_backoff),
                        self.max_attempts,
                    )
                    .await?;
                Ok(DeliveryStepOutcome::Failed {
                    effect_id: record.id,
                    job,
                    status: EffectStatus::Pending,
                    error: String::from("sink reported queued rather than delivered"),
                })
            }
        }
    }

    /// Reconcile a blocked `Unknown` outbox effect and synchronize the [`SupportCase`] copy ledger.
    pub async fn reconcile_delivery(
        &self,
        case_key: &OmniKey,
        effect_id: &DurableEffectId,
        action: ReconcileDeliveryAction,
        authorized: bool,
    ) -> Result<EffectStatus, SupportHostError> {
        let durable = self.case_host.durable_host();
        let durable_action = match &action {
            ReconcileDeliveryAction::ConfirmDelivered { .. } => ReconcileAction::ConfirmDelivered,
            ReconcileDeliveryAction::RequeuePending => ReconcileAction::RequeuePending,
            ReconcileDeliveryAction::MarkFailed => ReconcileAction::MarkFailed,
        };
        let status = durable
            .reconcile_unknown(effect_id, durable_action, authorized)
            .await?;
        if let Some(job) = self.find_job_for_effect(case_key, effect_id).await? {
            match action {
                ReconcileDeliveryAction::ConfirmDelivered {
                    remote_message_id,
                    remote_thread_id,
                } => {
                    self.record_copy_outcome(
                        case_key,
                        &job,
                        CopySyncStatus::Delivered,
                        remote_message_id,
                        remote_thread_id,
                        "reconcile_delivered",
                    )
                    .await?;
                }
                ReconcileDeliveryAction::RequeuePending => {
                    self.record_copy_outcome(
                        case_key,
                        &job,
                        CopySyncStatus::Queued,
                        None,
                        job.thread_id.clone(),
                        "reconcile_requeue",
                    )
                    .await?;
                }
                ReconcileDeliveryAction::MarkFailed => {
                    self.record_copy_outcome(
                        case_key,
                        &job,
                        CopySyncStatus::Failed,
                        None,
                        None,
                        "reconcile_failed",
                    )
                    .await?;
                }
            }
        }
        Ok(status)
    }

    async fn find_job_for_effect(
        &self,
        case_key: &OmniKey,
        effect_id: &DurableEffectId,
    ) -> Result<Option<DeliveryJob>, SupportHostError> {
        let records = self.case_host.outbox_records(case_key).await?;
        let Some(rec) = records.into_iter().find(|r| &r.id == effect_id) else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&rec.payload)?))
    }

    async fn record_copy_outcome(
        &self,
        case_key: &OmniKey,
        job: &DeliveryJob,
        status: CopySyncStatus,
        remote_message_id: Option<String>,
        remote_thread_id: Option<String>,
        tag: &str,
    ) -> Result<(), SupportHostError> {
        let cmd_id = format!(
            "copy:{}:{}:{}:{tag}",
            job.message_id, job.binding_id, job.message_version
        );
        let _ = self
            .case_host
            .submit(
                case_key,
                &cmd_id,
                SupportCommand::RecordCopyOutcome {
                    org_id: job.org_id.clone(),
                    message_id: job.message_id.clone(),
                    binding_id: job.binding_id.clone(),
                    version: job.message_version,
                    integration_id: job.integration_id.clone(),
                    status,
                    remote_message_id,
                    remote_thread_id,
                },
            )
            .await?;
        Ok(())
    }
}

fn build_outbound_delivery(job: &DeliveryJob) -> (ChannelPeer, OmniReply) {
    let mut peer = ChannelPeer {
        user: ChannelUserId::new(
            job.channel.clone(),
            job.owner_account_id
                .clone()
                .unwrap_or_else(|| job.binding_id.clone()),
        ),
        conversation_id: job.conversation_id.clone(),
        workspace_id: Some(job.integration_id.to_string()),
        thread_id: job.thread_id.clone(),
        display_name: None,
        locale: None,
    };
    if job.channel.is_slack()
        && peer.thread_id.is_none()
        && let Some(reply_ts) = &job.reply_to_remote_message_id
    {
        peer.thread_id = Some(reply_ts.clone());
    }

    let mut options = ChannelOptions::new().with_ext::<SupportDeliveryMeta>(|meta| {
        meta.case_id.clone_from(&job.case_id);
        meta.message_id.clone_from(&job.message_id);
        meta.binding_id.clone_from(&job.binding_id);
        meta.author_account_id.clone_from(&job.author_account_id);
        meta.reply_to_remote_message_id
            .clone_from(&job.reply_to_remote_message_id);
        meta.thread_id.clone_from(&job.thread_id);
    });

    if job.channel.is_telegram() {
        options = options.with_telegram(|tg| {
            tg.reply_to_message_id = job
                .reply_to_remote_message_id
                .as_deref()
                .and_then(|raw| raw.parse::<i64>().ok());
            tg.message_thread_id = job
                .thread_id
                .as_deref()
                .and_then(|raw| raw.parse::<i64>().ok());
        });
    } else if job.channel.is_slack()
        && let Some(ts) = peer.thread_id.as_deref()
    {
        options
            .extensions
            .insert(ChannelId::SLACK, json!({ "thread_ts": ts }));
    }

    let reply = OmniReply::Text {
        text: OmniRichText::plain(job.text.clone()),
        options,
    };
    (peer, reply)
}

mod btreemap_entries {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub(super) fn serialize<S, K, V>(map: &BTreeMap<K, V>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
        K: Serialize,
        V: Serialize,
    {
        let entries: Vec<(&K, &V)> = map.iter().collect();
        entries.serialize(serializer)
    }

    pub(super) fn deserialize<'de, D, K, V>(deserializer: D) -> Result<BTreeMap<K, V>, D::Error>
    where
        D: Deserializer<'de>,
        K: Deserialize<'de> + Ord,
        V: Deserialize<'de>,
    {
        let entries: Vec<(K, V)> = Vec::deserialize(deserializer)?;
        Ok(entries.into_iter().collect())
    }
}

// ============================================================================
// M09: Web Support History Cursor Catch-Up, Compaction Gap Resync, and
// Multi-Tab Revocation Hub
// ============================================================================

/// One ordered event delivered to a Web client during cursor catch-up or live streaming (`M09`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebCaseFrame {
    /// Strictly monotonic durable stream position (deduplication cursor).
    pub cursor: u64,
    /// Committed support event visible to this participant's role.
    pub event: SupportEvent,
    /// True during catch-up replay before switching to live stream frames.
    pub replay: bool,
}

/// Result of catching up a Web tab from its persisted client cursor (`M09`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebHistoryPoll {
    /// Ordered missed events strictly after the client's `last_cursor`, with zero duplicates.
    Events {
        /// Missed events visible to this account's role.
        frames: Vec<WebCaseFrame>,
        /// New highest stream position observed (`last_cursor` if no new events).
        next_cursor: u64,
    },
    /// Compaction pruned history past `last_cursor`; client must resync from current snapshot.
    ResyncRequired {
        /// Next position expected by the client (`last_cursor + 1`).
        expected_next: u64,
        /// Earliest stream position still retained after compaction.
        earliest_available: u64,
        /// Current role-filtered visible messages snapshot for resynchronization.
        snapshot_messages: Vec<CaseMessage>,
    },
    /// Participant access is revoked; client must terminate all open tabs.
    Revoked,
}

/// Open browser tab session registered in [`WebSupportSessionHub`] (`M09`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebTabSession {
    /// Unique tab identifier (one user may open multiple tabs simultaneously).
    pub tab_id: String,
    /// Account owning this browser tab.
    pub account_id: String,
    /// Last durable stream position acknowledged by this tab.
    pub last_cursor: u64,
    /// True while connected; set to `false` immediately upon revocation.
    pub open: bool,
    /// Frames delivered to this tab in strict cursor order without duplicates.
    pub delivered: Vec<WebCaseFrame>,
}

/// Multi-tab Web support history & revocation coordinator backed by [`SupportCaseHost`] (`M09`).
#[derive(Clone, Default)]
pub struct WebSupportSessionHub {
    tabs: Arc<RwLock<BTreeMap<(String, String), WebTabSession>>>,
}

impl WebSupportSessionHub {
    /// Create an empty Web support session hub.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Durable event stream ID emitted by [`SupportCaseHost`] for `case_key`.
    #[must_use]
    pub fn stream_id_for(case_key: &OmniKey) -> String {
        format!("support-stream:{}", case_key.storage_key())
    }

    /// Register or reconnect a browser tab for `(case_key, account_id)` starting from
    /// `last_cursor`, catching up missed history strictly before live delivery.
    pub async fn connect_and_catch_up(
        &self,
        case_host: &SupportCaseHost,
        case_key: &OmniKey,
        account_id: &str,
        tab_id: &str,
        last_cursor: u64,
    ) -> Result<WebHistoryPoll, SupportHostError> {
        let case = case_host.load_case(case_key).await?;
        let Some(participant) = case.participants.get(account_id) else {
            return Ok(WebHistoryPoll::Revoked);
        };
        if participant.access != ParticipantAccess::Active {
            self.revoke_account_tabs(case_key, account_id);
            return Ok(WebHistoryPoll::Revoked);
        }

        let stream_id = Self::stream_id_for(case_key);
        let poll = case_host
            .durable_host()
            .read_stream_after(&stream_id, last_cursor, 4096)
            .await?;

        let result = match poll {
            relega_storage::SubscriptionPoll::Gap { report, .. } => {
                let snapshot_messages = case
                    .visible_messages_for(account_id)
                    .into_iter()
                    .cloned()
                    .collect();
                WebHistoryPoll::ResyncRequired {
                    expected_next: report.expected_next,
                    earliest_available: report.earliest_available,
                    snapshot_messages,
                }
            }
            relega_storage::SubscriptionPoll::Events(raw_events) => {
                let mut frames = Vec::new();
                let mut next_cursor = last_cursor;
                for raw in raw_events {
                    next_cursor = next_cursor.max(raw.position);
                    let ev: SupportEvent = serde_json::from_slice(&raw.payload)?;
                    if event_visible_to_role(&case, &ev, participant.role) {
                        frames.push(WebCaseFrame {
                            cursor: raw.position,
                            event: ev,
                            replay: true,
                        });
                    }
                }
                let tab_key = (case_key.storage_key(), tab_id.to_owned());
                self.tabs
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(
                        tab_key,
                        WebTabSession {
                            tab_id: tab_id.to_owned(),
                            account_id: account_id.to_owned(),
                            last_cursor: next_cursor,
                            open: true,
                            delivered: frames.clone(),
                        },
                    );
                WebHistoryPoll::Events {
                    frames,
                    next_cursor,
                }
            }
        };
        Ok(result)
    }

    /// Push a committed live event at `cursor` to all open, authorized tabs for `case_key`,
    /// deduplicating any event `cursor <= tab.last_cursor` and immediately closing all tabs
    /// belonging to a newly revoked participant.
    pub fn publish_live(
        &self,
        case: &SupportCase,
        case_key: &OmniKey,
        cursor: u64,
        event: &SupportEvent,
    ) {
        if let SupportEvent::ParticipantRevoked {
            target_account_id, ..
        } = event
        {
            self.revoke_account_tabs(case_key, target_account_id);
        }
        let case_addr = case_key.storage_key();
        let mut guard = self.tabs.write().unwrap_or_else(PoisonError::into_inner);
        for ((addr, _), tab) in guard.iter_mut() {
            if addr != &case_addr || !tab.open {
                continue;
            }
            let Some(part) = case.participants.get(&tab.account_id) else {
                tab.open = false;
                continue;
            };
            if part.access != ParticipantAccess::Active {
                tab.open = false;
                continue;
            }
            if cursor <= tab.last_cursor {
                continue;
            }
            tab.last_cursor = cursor;
            if event_visible_to_role(case, event, part.role) {
                tab.delivered.push(WebCaseFrame {
                    cursor,
                    event: event.clone(),
                    replay: false,
                });
            }
        }
    }

    /// Immediately close every open tab owned by `account_id` on `case_key`.
    pub fn revoke_account_tabs(&self, case_key: &OmniKey, account_id: &str) -> usize {
        let case_addr = case_key.storage_key();
        let mut closed = 0;
        let mut guard = self.tabs.write().unwrap_or_else(PoisonError::into_inner);
        for ((addr, _), tab) in guard.iter_mut() {
            if addr == &case_addr && tab.account_id == account_id && tab.open {
                tab.open = false;
                closed += 1;
            }
        }
        closed
    }

    /// Snapshot one registered browser tab for assertions or inspection.
    #[must_use]
    pub fn tab(&self, case_key: &OmniKey, tab_id: &str) -> Option<WebTabSession> {
        self.tabs
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&(case_key.storage_key(), tab_id.to_owned()))
            .cloned()
    }
}

fn event_visible_to_role(case: &SupportCase, event: &SupportEvent, role: ParticipantRole) -> bool {
    match event {
        SupportEvent::MessageRecorded { message, .. } => {
            message.visibility == BindingVisibility::ExternalClient
                || role.can_view_internal_notes()
        }
        SupportEvent::MessageEdited { message_id, .. }
        | SupportEvent::MessageDeleted { message_id, .. }
        | SupportEvent::ReactionToggled { message_id, .. } => {
            if role.can_view_internal_notes() {
                true
            } else {
                case.messages
                    .iter()
                    .find(|m| m.message_id == *message_id)
                    .is_some_and(|m| m.visibility == BindingVisibility::ExternalClient)
            }
        }
        SupportEvent::CaseOpened { .. }
        | SupportEvent::OperatorAssigned { .. }
        | SupportEvent::CaseClosed { .. }
        | SupportEvent::ParticipantRevoked { .. } => true,
        SupportEvent::ParticipantUpserted { .. }
        | SupportEvent::BindingAttached { .. }
        | SupportEvent::CopyOutcomeRecorded { .. } => role.can_view_internal_notes(),
    }
}

// ============================================================================
// M10: Discord Thread-to-Case Routing Policy (Independent Guild Threads,
// Internal Discussion vs Explicit Client Reply, No General Fallback, Reconnect Dedup)
// ============================================================================

/// Routing entry binding one Discord thread inside a guild to one support case (`M10`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordThreadBinding {
    /// Owning organization boundary.
    pub org_id: OrganizationId,
    /// Bound support case ID.
    pub case_id: String,
    /// Bound [`ChatBinding::binding_id`].
    pub binding_id: String,
    /// Discord integration ID.
    pub integration_id: IntegrationId,
    /// Discord guild ID.
    pub guild_id: String,
    /// Discord parent channel ID (never used as a fallback if `thread_id` is deleted!).
    pub parent_channel_id: String,
    /// Authoritative Discord thread channel ID.
    pub thread_id: String,
    /// Prefix that explicitly promotes a staff thread message to a client-facing public reply
    /// (for example `"/reply "` or `"!public "`); plain thread messages stay `InternalStaff`.
    pub public_reply_prefix: String,
}

/// Multi-thread Discord support router isolating threads within the same guild, separating
/// private thread discussions from explicit client replies, and preventing reconnect loops (`M10`).
#[derive(Clone, Debug, Default)]
pub struct DiscordThreadRouter {
    by_thread: BTreeMap<(IntegrationId, String, String), DiscordThreadBinding>,
}

impl DiscordThreadRouter {
    /// Create an empty Discord thread router.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Bind a Discord `(integration_id, guild_id, thread_id)` to a [`SupportCase`].
    pub fn register_thread(&mut self, binding: DiscordThreadBinding) {
        self.by_thread.insert(
            (
                binding.integration_id.clone(),
                binding.guild_id.clone(),
                binding.thread_id.clone(),
            ),
            binding,
        );
    }

    /// Look up the bound case for `(integration_id, guild_id, thread_id)`.
    #[must_use]
    pub fn resolve(
        &self,
        integration_id: &IntegrationId,
        guild_id: &str,
        thread_id: &str,
    ) -> Option<&DiscordThreadBinding> {
        self.by_thread.get(&(
            integration_id.clone(),
            guild_id.to_owned(),
            thread_id.to_owned(),
        ))
    }

    /// Route an inbound Discord Gateway thread message into either [`SupportCommand::PostPublicReply`]
    /// (only when explicitly prefixed with `public_reply_prefix` or flagged `explicit_public_action`)
    /// or [`SupportCommand::PostInternalNote`] (default for internal staff thread discussion),
    /// while ignoring bot-authored messages and deduplicating reconnect replays via
    /// `(integration_id, remote_event_id)`.
    #[expect(
        clippy::too_many_arguments,
        reason = "maps full Discord Gateway thread dispatch fields into a SupportCommand"
    )]
    pub async fn ingest_thread_message(
        &self,
        case_host: &SupportCaseHost,
        integration_id: &IntegrationId,
        guild_id: &str,
        thread_id: &str,
        author_account_id: &str,
        is_bot_author: bool,
        discord_message_id: &str,
        gateway_event_id: &str,
        content: &str,
        explicit_public_action: bool,
    ) -> Result<Option<SupportSubmitOutcome>, SupportHostError> {
        if is_bot_author {
            return Ok(None);
        }
        let Some(binding) = self.resolve(integration_id, guild_id, thread_id) else {
            return Ok(None);
        };
        let case_key = OmniKey::shared_case(binding.org_id.as_str(), binding.case_id.clone());
        let trimmed = content.trim();
        let (is_public, body) = if explicit_public_action {
            (true, trimmed)
        } else if !binding.public_reply_prefix.is_empty()
            && let Some(stripped) = trimmed.strip_prefix(&binding.public_reply_prefix)
        {
            (true, stripped.trim())
        } else {
            (false, trimmed)
        };

        let origin_remote = RemoteMessageRef {
            integration_id: binding.integration_id.clone(),
            channel: ChannelId::DISCORD,
            conversation_id: binding.parent_channel_id.clone(),
            thread_id: Some(binding.thread_id.clone()),
            remote_message_id: discord_message_id.to_owned(),
        };
        let cmd_id = format!("dc:{}:{gateway_event_id}", binding.integration_id);
        let msg_id = format!("dc-msg-{discord_message_id}");

        let cmd = if is_public {
            SupportCommand::PostPublicReply {
                org_id: binding.org_id.clone(),
                actor_account_id: author_account_id.to_owned(),
                message_id: msg_id,
                text: body.to_owned(),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: Some(binding.binding_id.clone()),
                origin_remote: Some(origin_remote),
                remote_event_id: Some(gateway_event_id.to_owned()),
            }
        } else {
            SupportCommand::PostInternalNote {
                org_id: binding.org_id.clone(),
                actor_account_id: author_account_id.to_owned(),
                message_id: msg_id,
                text: body.to_owned(),
                in_reply_to: None,
                reply_to_remote: None,
                origin_binding_id: Some(binding.binding_id.clone()),
                origin_remote: Some(origin_remote),
                remote_event_id: Some(gateway_event_id.to_owned()),
            }
        };
        let outcome = case_host.submit(&case_key, &cmd_id, cmd).await?;
        Ok(Some(outcome))
    }
}

// ============================================================================
// M16: Ephemeral Best-Effort Typing & Presence Signals (Strictly Separated
// from Durable Message History)
// ============================================================================

/// Ephemeral presence/typing indicator kind (`M16`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EphemeralSignalKind {
    /// Participant started typing in a case conversation.
    Typing,
    /// Participant became online/active in the conversation.
    PresenceOnline,
    /// Participant became idle/away.
    PresenceAway,
}

/// Ephemeral, coalescible, droppable signal (`DeliveryPolicy::BestEffort`, `Operation::Signal`)
/// strictly separated from durable [`SupportCase`] history (`M16`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EphemeralSignal {
    /// Target organization ID.
    pub org_id: OrganizationId,
    /// Target case ID.
    pub case_id: String,
    /// Acting participant account ID.
    pub actor_account_id: String,
    /// Originating channel.
    pub channel: ChannelId,
    /// Indicator kind (`Typing`, `PresenceOnline`, `PresenceAway`).
    pub kind: EphemeralSignalKind,
    /// Timestamp in epoch milliseconds.
    pub timestamp_ms: u64,
}

impl EphemeralSignal {
    /// Explicit messaging contract delivery policy (`DeliveryPolicy::BestEffort`).
    #[must_use]
    pub const fn delivery_policy(&self) -> DeliveryPolicy {
        DeliveryPolicy::BestEffort
    }

    /// Explicit messaging contract operation class (`Operation::Signal`).
    #[must_use]
    pub const fn operation(&self) -> Operation {
        Operation::Signal
    }
}

#[derive(Default)]
struct SignalBusInner {
    queue: VecDeque<EphemeralSignal>,
    dropped_under_load: u64,
    delivered_total: u64,
}

/// Bounded in-memory bus for [`EphemeralSignal`]s that drops/coalesces excess typing indicators
/// under load while leaving durable [`SupportCaseHost`] history completely untouched (`M16`).
#[derive(Clone)]
pub struct EphemeralSignalBus {
    capacity: usize,
    inner: Arc<RwLock<SignalBusInner>>,
}

impl EphemeralSignalBus {
    /// Construct a bounded ephemeral signal bus holding at most `capacity` queued signals.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            inner: Arc::new(RwLock::new(SignalBusInner::default())),
        }
    }

    /// Publish an ephemeral typing/presence signal. Returns `true` when queued, or `false` when
    /// dropped due to queue saturation or unsupported target channel (never blocks durable sends!).
    pub fn publish(&self, signal: EphemeralSignal) -> bool {
        let caps = ChannelMutationSupport::for_channel(&signal.channel);
        if signal.kind == EphemeralSignalKind::Typing && !caps.supports_typing_signal {
            self.inner
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .dropped_under_load += 1;
            return false;
        }
        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        if guard.queue.len() >= self.capacity {
            guard.dropped_under_load += 1;
            return false;
        }
        guard.queue.push_back(signal);
        true
    }

    /// Drain all currently queued ephemeral signals.
    #[must_use]
    pub fn drain(&self) -> Vec<EphemeralSignal> {
        let mut guard = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        let out: Vec<EphemeralSignal> = guard.queue.drain(..).collect();
        guard.delivered_total += u64::try_from(out.len()).unwrap_or(0);
        out
    }

    /// Total signals dropped due to load or unsupported channels.
    #[must_use]
    pub fn dropped_count(&self) -> u64 {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .dropped_under_load
    }

    /// Total signals drained for delivery.
    #[must_use]
    pub fn delivered_count(&self) -> u64 {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .delivered_total
    }
}
