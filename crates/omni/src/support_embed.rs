//! Public embeddable multi-channel support orchestration facade ([`SupportDesk`]) with
//! pluggable authorization ([`SupportAuthPolicy`]), custom destination routing
//! ([`SupportRoutePolicy`]), pluggable durable storage ([`DynDurableHost`]), and
//! lossless migration from legacy [`OmniKey::LinkedAccount`] identities (`M13`).
//!
//! External services embed [`SupportDesk`] directly through public `relega_omni` APIs
//! without copying any example crate code while preserving existing `/link` flows.

use std::collections::BTreeMap;
use std::sync::Arc;

use relega_storage::{DynDurableHost, KeyValueStore};

use crate::channel::{
    BindingVisibility, CaseParticipant, ChannelId, ChatBinding, IdentityLinker, IntegrationId,
    LinkError, OmniKey, OrganizationId, ParticipantAccess, ParticipantRole, ThreadKey,
};
#[cfg(feature = "inspect")]
use crate::inspect_bridge::OmniSupportInspectAdapter;
use crate::runtime::OmniPushSink;
use crate::support::{
    CaseAttachmentRef, CaseMessage, DeliveryStepOutcome, DiscordThreadRouter, EphemeralSignalBus,
    SupportCase, SupportCaseHost, SupportCommand, SupportDeliveryWorker, SupportHostError,
    SupportSubmitOutcome, WebSupportSessionHub,
};

/// Domain action evaluated by [`SupportAuthPolicy`] prior to submitting a [`SupportCommand`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SupportAction {
    /// Assign an operator to the case.
    AssignCase,
    /// Post a client-visible public reply.
    PostPublicReply,
    /// Post a staff-only internal note.
    PostInternalNote,
    /// Edit an existing message.
    EditMessage,
    /// Delete an existing message.
    DeleteMessage,
    /// Toggle an emoji reaction on a message.
    ToggleReaction,
    /// Revoke another participant's access.
    RevokeParticipant,
    /// Close the case.
    CloseCase,
}

/// Caller identity supplied by an embedding application, carrying application-specific custom
/// role tags alongside a canonical [`ParticipantRole`] mapping (`M13`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SupportPrincipal {
    /// Canonical account identifier inside the embedding application.
    pub account_id: String,
    /// Application-defined custom role labels (for example `"tier2_lead"`, `"billing_auditor"`).
    pub custom_roles: Vec<String>,
    /// Fallback Relega [`ParticipantRole`] when no custom policy override applies.
    pub fallback_role: ParticipantRole,
}

impl SupportPrincipal {
    /// Construct a principal with a canonical role and optional custom role labels.
    #[must_use]
    pub fn new(
        account_id: impl Into<String>,
        fallback_role: ParticipantRole,
        custom_roles: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            account_id: account_id.into(),
            custom_roles: custom_roles.into_iter().map(Into::into).collect(),
            fallback_role,
        }
    }
}

/// Pluggable authorization extension point allowing external services to enforce custom roles
/// and business rules on top of [`SupportCase`] invariants (`M13`).
pub trait SupportAuthPolicy: Send + Sync {
    /// Map an external [`SupportPrincipal`] onto the canonical [`ParticipantRole`] stored on
    /// the [`SupportCase`].
    fn map_role(&self, principal: &SupportPrincipal) -> ParticipantRole {
        principal.fallback_role
    }

    /// Authorize `principal` performing `action` on `case`.
    ///
    /// Returning `Err(reason)` blocks submission before any durable write or outbox job is created.
    fn authorize(
        &self,
        principal: &SupportPrincipal,
        action: SupportAction,
        case: &SupportCase,
    ) -> Result<(), String>;
}

/// Default [`SupportAuthPolicy`] delegating directly to canonical [`ParticipantRole`] rules.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultSupportAuthPolicy;

impl DefaultSupportAuthPolicy {
    /// Evaluate canonical permission rules for an already-mapped [`ParticipantRole`].
    #[must_use]
    pub const fn role_allows(role: ParticipantRole, action: SupportAction) -> bool {
        match action {
            SupportAction::PostPublicReply
            | SupportAction::EditMessage
            | SupportAction::DeleteMessage
            | SupportAction::ToggleReaction => true,
            SupportAction::PostInternalNote => role.can_view_internal_notes(),
            SupportAction::AssignCase
            | SupportAction::RevokeParticipant
            | SupportAction::CloseCase => {
                matches!(role, ParticipantRole::Operator | ParticipantRole::System)
            }
        }
    }
}

impl SupportAuthPolicy for DefaultSupportAuthPolicy {
    fn authorize(
        &self,
        principal: &SupportPrincipal,
        action: SupportAction,
        _case: &SupportCase,
    ) -> Result<(), String> {
        let role = self.map_role(principal);
        if Self::role_allows(role, action) {
            Ok(())
        } else {
            Err(format!(
                "principal `{}` with role `{role:?}` is not allowed to perform `{action:?}`",
                principal.account_id
            ))
        }
    }
}

/// Pluggable destination routing hook allowing external services to filter or prioritize which
/// attached [`ChatBinding`]s receive deliveries (`M13`).
pub trait SupportRoutePolicy: Send + Sync {
    /// Select the ordered subset of `candidates` that should receive `message`.
    ///
    /// Implementations may only narrow `candidates` (never add external bindings to an
    /// `InternalStaff` message).
    fn select_bindings<'a>(
        &self,
        case: &'a SupportCase,
        message: &CaseMessage,
        candidates: Vec<&'a ChatBinding>,
    ) -> Vec<&'a ChatBinding>;
}

/// Default [`SupportRoutePolicy`] preserving every authorized candidate binding.
#[derive(Clone, Copy, Debug, Default)]
pub struct DefaultSupportRoutePolicy;

impl SupportRoutePolicy for DefaultSupportRoutePolicy {
    fn select_bindings<'a>(
        &self,
        _case: &'a SupportCase,
        _message: &CaseMessage,
        candidates: Vec<&'a ChatBinding>,
    ) -> Vec<&'a ChatBinding> {
        candidates
    }
}

/// Result of migrating an existing [`OmniKey::LinkedAccount`] into a [`SupportCase`] (`M13`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedAccountMigrationReport {
    /// Original unified linked account ID preserved in [`IdentityLinker`].
    pub linked_account_id: String,
    /// Target shared support case key.
    pub case_key: OmniKey,
    /// Number of linked platform peers converted into active [`ChatBinding`]s.
    pub migrated_bindings: usize,
    /// Channel tags attached during migration.
    pub channels_migrated: Vec<ChannelId>,
}

/// Error returned by [`SupportDesk`] operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SupportDeskError {
    /// Pluggable [`SupportAuthPolicy`] denied the requested action before persistence.
    #[error("support policy denied action: {0}")]
    PolicyDenied(String),
    /// Underlying durable host or case submission error.
    #[error("support host error: {0}")]
    Host(#[from] SupportHostError),
    /// Identity linker storage error during `LinkedAccount` migration.
    #[error("identity linker error: {0}")]
    Link(#[from] LinkError),
}

/// Public embeddable multi-channel support service uniting durable case state, isolated
/// delivery queues, Web cursor catch-up, Discord thread routing, ephemeral typing signals,
/// pluggable auth/routing policies, and `LinkedAccount` migration (`M13`).
#[derive(Clone)]
pub struct SupportDesk {
    host: SupportCaseHost,
    worker: SupportDeliveryWorker,
    web_hub: WebSupportSessionHub,
    signals: EphemeralSignalBus,
    auth: Arc<dyn SupportAuthPolicy>,
    route: Arc<dyn SupportRoutePolicy>,
}

impl SupportDesk {
    /// Build a [`SupportDesk`] over any [`DynDurableHost`] using default auth and routing policies.
    #[must_use]
    pub fn new(durable: DynDurableHost, owner_id: impl Into<String>, owner_epoch: u64) -> Self {
        let host = SupportCaseHost::new(durable, owner_id, owner_epoch);
        let worker = SupportDeliveryWorker::new(host.clone());
        Self {
            host,
            worker,
            web_hub: WebSupportSessionHub::new(),
            signals: EphemeralSignalBus::new(64),
            auth: Arc::new(DefaultSupportAuthPolicy),
            route: Arc::new(DefaultSupportRoutePolicy),
        }
    }

    /// Install a custom [`SupportAuthPolicy`] enforcing application-defined roles (`M13`).
    #[must_use]
    pub fn with_auth_policy(mut self, policy: Arc<dyn SupportAuthPolicy>) -> Self {
        self.auth = policy;
        self
    }

    /// Install a custom [`SupportRoutePolicy`] controlling destination binding selection (`M13`).
    #[must_use]
    pub fn with_route_policy(mut self, policy: Arc<dyn SupportRoutePolicy>) -> Self {
        self.route = policy;
        self
    }

    /// Override the bounded [`EphemeralSignalBus`] capacity (`M16`).
    #[must_use]
    pub fn with_signal_capacity(mut self, capacity: usize) -> Self {
        self.signals = EphemeralSignalBus::new(capacity);
        self
    }

    /// Borrow the underlying [`SupportCaseHost`].
    #[must_use]
    pub const fn case_host(&self) -> &SupportCaseHost {
        &self.host
    }

    /// Borrow the underlying [`SupportDeliveryWorker`].
    #[must_use]
    pub const fn worker(&self) -> &SupportDeliveryWorker {
        &self.worker
    }

    /// Borrow the multi-tab [`WebSupportSessionHub`].
    #[must_use]
    pub const fn web_hub(&self) -> &WebSupportSessionHub {
        &self.web_hub
    }

    /// Borrow the bounded [`EphemeralSignalBus`].
    #[must_use]
    pub const fn signals(&self) -> &EphemeralSignalBus {
        &self.signals
    }

    /// Create a fresh [`DiscordThreadRouter`] configured for Discord thread ingress.
    #[must_use]
    pub fn new_discord_router(&self) -> DiscordThreadRouter {
        DiscordThreadRouter::new()
    }

    /// Construct an [`OmniSupportInspectAdapter`] wired to this desk's durable host & worker.
    #[cfg(feature = "inspect")]
    #[must_use]
    pub fn inspect_adapter(&self) -> OmniSupportInspectAdapter {
        OmniSupportInspectAdapter::new(self.host.clone(), self.worker.clone())
    }

    /// Register a channel push sink for outbound deliveries.
    pub fn register_channel_sink(&self, channel: ChannelId, sink: Arc<dyn OmniPushSink>) {
        self.worker.register_channel_sink(channel, sink);
    }

    /// Register an integration-scoped push sink for outbound deliveries.
    pub fn register_integration_sink(
        &self,
        integration_id: IntegrationId,
        channel: ChannelId,
        sink: Arc<dyn OmniPushSink>,
    ) {
        self.worker
            .register_integration_sink(integration_id, channel, sink);
    }

    /// Open a new support case for `client_account_id`.
    pub async fn open_case(
        &self,
        org_id: &OrganizationId,
        case_id: &str,
        client_account_id: &str,
        subject: &str,
        command_id: &str,
    ) -> Result<OmniKey, SupportDeskError> {
        let key = OmniKey::shared_case(org_id.as_str(), case_id);
        let _ = self
            .host
            .submit(
                &key,
                command_id,
                SupportCommand::OpenCase {
                    org_id: org_id.clone(),
                    case_id: case_id.to_owned(),
                    client_account_id: client_account_id.to_owned(),
                    subject: subject.to_owned(),
                },
            )
            .await?;
        Ok(key)
    }

    /// Register a [`SupportPrincipal`] on `case_key`, mapping its custom roles through the
    /// configured [`SupportAuthPolicy`].
    pub async fn register_principal(
        &self,
        org_id: &OrganizationId,
        case_id: &str,
        principal: &SupportPrincipal,
        command_id: &str,
    ) -> Result<SupportSubmitOutcome, SupportDeskError> {
        let key = OmniKey::shared_case(org_id.as_str(), case_id);
        let role = self.auth.map_role(principal);
        Ok(self
            .host
            .submit(
                &key,
                command_id,
                SupportCommand::UpsertParticipant {
                    org_id: org_id.clone(),
                    participant: CaseParticipant {
                        org_id: org_id.clone(),
                        case_id: case_id.to_owned(),
                        account_id: principal.account_id.clone(),
                        role,
                        access: ParticipantAccess::Active,
                    },
                },
            )
            .await?)
    }

    /// Attach a [`ChatBinding`] to `case_key`.
    pub async fn attach_binding(
        &self,
        org_id: &OrganizationId,
        case_id: &str,
        binding: ChatBinding,
        command_id: &str,
    ) -> Result<SupportSubmitOutcome, SupportDeskError> {
        let key = OmniKey::shared_case(org_id.as_str(), case_id);
        Ok(self
            .host
            .submit(
                &key,
                command_id,
                SupportCommand::AttachBinding {
                    org_id: org_id.clone(),
                    binding,
                },
            )
            .await?)
    }

    /// Execute an authorized [`SupportCommand`] gated by [`SupportAuthPolicy`].
    pub async fn execute(
        &self,
        case_key: &OmniKey,
        principal: &SupportPrincipal,
        action: SupportAction,
        command_id: &str,
        command: SupportCommand,
    ) -> Result<SupportSubmitOutcome, SupportDeskError> {
        let case = self.host.load_case(case_key).await?;
        self.auth
            .authorize(principal, action, &case)
            .map_err(SupportDeskError::PolicyDenied)?;
        Ok(self.host.submit(case_key, command_id, command).await?)
    }

    /// Post a message with attachments through the configured [`SupportAuthPolicy`].
    #[expect(
        clippy::too_many_arguments,
        reason = "convenience wrapper mapping case, principal, message, visibility, and attachments"
    )]
    pub async fn post_message_with_attachments(
        &self,
        org_id: &OrganizationId,
        case_id: &str,
        principal: &SupportPrincipal,
        command_id: &str,
        message_id: &str,
        text: &str,
        visibility: BindingVisibility,
        attachments: Vec<CaseAttachmentRef>,
        origin_binding_id: Option<String>,
    ) -> Result<SupportSubmitOutcome, SupportDeskError> {
        let key = OmniKey::shared_case(org_id.as_str(), case_id);
        let action = match visibility {
            BindingVisibility::ExternalClient => SupportAction::PostPublicReply,
            BindingVisibility::InternalStaff => SupportAction::PostInternalNote,
        };
        self.execute(
            &key,
            principal,
            action,
            command_id,
            SupportCommand::PostMessageWithAttachments {
                org_id: org_id.clone(),
                actor_account_id: principal.account_id.clone(),
                message_id: message_id.to_owned(),
                text: text.to_owned(),
                visibility,
                attachments,
                origin_binding_id,
            },
        )
        .await
    }

    /// Evaluate the configured [`SupportRoutePolicy`] for a committed message, always enforcing
    /// that `InternalStaff` messages can NEVER target external bindings.
    #[must_use]
    pub fn plan_routes<'a>(
        &self,
        case: &'a SupportCase,
        message: &CaseMessage,
    ) -> Vec<&'a ChatBinding> {
        let eligible =
            case.eligible_bindings_for(message.visibility, message.origin_binding_id.as_deref());
        let selected = self.route.select_bindings(case, message, eligible);
        selected
            .into_iter()
            .filter(|b| case.check_binding_delivery_allowed(&b.binding_id, message.visibility))
            .collect()
    }

    /// Drain all recipient bindings for `case_key` independently.
    pub async fn drain_case_bindings(
        &self,
        case_key: &OmniKey,
    ) -> Result<BTreeMap<String, Vec<DeliveryStepOutcome>>, SupportDeskError> {
        Ok(self.worker.drain_all_bindings(case_key).await?)
    }

    /// Losslessly migrate an existing [`OmniKey::LinkedAccount`] from [`IdentityLinker`] into a
    /// shared [`SupportCase`], attaching every linked platform peer as an active external
    /// [`ChatBinding`] while leaving all existing `/link` mappings intact (`M13`).
    pub async fn migrate_linked_account_to_case<S, F>(
        &self,
        linker: &IdentityLinker<S>,
        linked_account_id: &str,
        org_id: &OrganizationId,
        case_id: &str,
        subject: &str,
        mut integration_for_channel: F,
    ) -> Result<LinkedAccountMigrationReport, SupportDeskError>
    where
        S: KeyValueStore,
        F: FnMut(&ChannelId) -> IntegrationId,
    {
        let linked_key = OmniKey::LinkedAccount(linked_account_id.to_owned());
        let peers_record = linker.load_peers(&linked_key).await?;
        let case_key = self
            .open_case(
                org_id,
                case_id,
                linked_account_id,
                subject,
                &format!("migrate-open:{case_id}"),
            )
            .await?;

        let mut migrated_bindings = 0;
        let mut channels_migrated = Vec::new();
        for (channel, peer) in peers_record.peers_by_channel {
            let thread = match peer.thread_id {
                Some(tid) => ThreadKey::threaded(peer.conversation_id.clone(), tid),
                None => ThreadKey::root(peer.conversation_id.clone()),
            };
            let binding_id = format!("migrated:{}:{}", channel.as_str(), peer.conversation_id);
            let binding = ChatBinding {
                binding_id: binding_id.clone(),
                org_id: org_id.clone(),
                integration_id: integration_for_channel(&channel),
                channel: channel.clone(),
                thread,
                visibility: BindingVisibility::ExternalClient,
                owner_account_id: Some(linked_account_id.to_owned()),
                active: true,
            };
            let _ = self
                .attach_binding(
                    org_id,
                    case_id,
                    binding,
                    &format!("migrate-bind:{case_id}:{binding_id}"),
                )
                .await?;
            migrated_bindings += 1;
            channels_migrated.push(channel);
        }

        Ok(LinkedAccountMigrationReport {
            linked_account_id: linked_account_id.to_owned(),
            case_key,
            migrated_bindings,
            channels_migrated,
        })
    }
}
