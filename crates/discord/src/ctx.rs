//! Interaction handler context [`Ctx`] with automatic 3-second ACK/defer watchdog,
//! Components V2 & Modals V2 reply helpers, and [`Grant`] permission checks.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use relega_discord_cache::InMemoryCache;
use relega_discord_client::requests::{
    CreateInteractionResponse, ExecuteWebhook, GetEntitlements, UpdateOriginalWebhookMessage,
};
use relega_discord_client::{Client, ClientError, DiscordFile, Transport};
use relega_discord_types::components::{
    ComponentTreeError, MessageComponent, validate_modal, validate_v2_tree,
};
use relega_discord_types::models::{
    CreateInteractionResponseBodyUnion, CreateMessageInteractionCallbackRequest,
    ExecuteWebhookBodyUnion, IncomingWebhookInteractionRequest, IncomingWebhookRequestPartial,
    IncomingWebhookUpdateForInteractionCallbackRequestPartial, IncomingWebhookUpdateRequestPartial,
    InteractionCallbackTypes, ModalInteractionCallbackRequest, PollCreateRequest, RichEmbed,
    StringOrSnowflakeList, UpdateMessageInteractionCallbackRequest,
};
use relega_discord_types::{MessageFlags, Patch, Permissions, Snowflake};
use serde_json::{Value, json};
use thiserror::Error;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until};

use crate::command::SlashOptionChoice;
use crate::entitlements::{
    Entitled, EntitlementCache, EntitlementInfo, MissingEntitlement, Sku, check_entitlement,
};
use crate::interaction::{
    AckState, Grant, InteractionAckMetrics, InteractionEnvelope, InteractionKind, MissingPermission,
};

/// Default watchdog threshold (2.2s) ensuring every interaction is acknowledged well inside
/// Discord's hard 3,000ms deadline.
pub const DEFAULT_AUTO_DEFER_AFTER: Duration = Duration::from_millis(2_200);

/// Discord's hard initial interaction acknowledgement deadline (3,000ms).
pub const HARD_INTERACTION_DEADLINE: Duration = Duration::from_millis(3_000);

const DISCORD_ERR_UNKNOWN_INTERACTION: i64 = 10_062;
const DISCORD_ERR_ALREADY_ACKNOWLEDGED: i64 = 40_060;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InitialAckFailure {
    /// Failed before the HTTP request ever left this process (e.g. JSON encode).
    PreSend,
    /// HTTP receipt lost (transport drop/timeout, decode failure, or 5xx ambiguity).
    Unknown,
    /// Discord explicitly reported the interaction was already acknowledged (code `40060`).
    AlreadyAcknowledged,
    /// Discord explicitly reported the interaction token expired (`10062`).
    ExpiredToken,
    /// Discord explicitly rejected the payload with a non-5xx client error.
    DefiniteRejection,
}

const fn classify_initial_ack_error<E>(err: &ClientError<E>) -> InitialAckFailure {
    match err {
        ClientError::Encode(_) => InitialAckFailure::PreSend,
        ClientError::Api(api) => match api.code {
            Some(DISCORD_ERR_ALREADY_ACKNOWLEDGED) => InitialAckFailure::AlreadyAcknowledged,
            Some(DISCORD_ERR_UNKNOWN_INTERACTION) => InitialAckFailure::ExpiredToken,
            _ if api.status >= 500 => InitialAckFailure::Unknown,
            _ => InitialAckFailure::DefiniteRejection,
        },
        _ => InitialAckFailure::Unknown,
    }
}

fn record_missed_deadline_if_overdue(
    created_at: Instant,
    recorded: &AtomicBool,
    metrics: &InteractionAckMetrics,
) {
    if created_at.elapsed() >= HARD_INTERACTION_DEADLINE && !recorded.swap(true, Ordering::AcqRel) {
        metrics.record_missed_deadline();
    }
}

fn record_missed_deadline_now(recorded: &AtomicBool, metrics: &InteractionAckMetrics) {
    if !recorded.swap(true, Ordering::AcqRel) {
        metrics.record_missed_deadline();
    }
}

/// Reply configuration flags (ephemeral visibility, embeds, files).
#[derive(Clone, Debug, Default)]
pub struct ReplyOptions {
    /// Send reply visible only to the invoking user (`MessageFlags::EPHEMERAL`).
    pub ephemeral: bool,
    /// Optional legacy embeds (mutually exclusive with Components V2).
    pub embeds: Vec<RichEmbed>,
    /// Optional file attachments uploaded as `files[N]`.
    pub files: Vec<DiscordFile>,
}

/// Errors produced by [`Ctx`] operations.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum CtxError<E> {
    /// Underlying Discord REST client/API error.
    #[error(transparent)]
    Client(#[from] ClientError<E>),
    /// Invoking user lacked required Discord permissions.
    #[error(transparent)]
    MissingPermission(#[from] MissingPermission),
    /// Invoking user or guild lacked a required Discord monetization SKU entitlement.
    #[error(transparent)]
    MissingEntitlement(#[from] MissingEntitlement),
    /// Components V2 layout violated Discord limits.
    #[error("Components V2 validation failed")]
    InvalidComponents,
    /// Dynamic component or modal `custom_id` was empty or exceeded Discord's 100-byte limit.
    #[error(
        "Discord custom_id length {len} is outside 1..=100 bytes; shorten payload before sending"
    )]
    InvalidCustomId {
        /// Encoded byte length of the offending `custom_id`.
        len: usize,
    },
    /// Modal cannot be shown after the interaction was already deferred or acknowledged.
    #[error("cannot show a modal after the interaction has already been acknowledged")]
    AlreadyAcknowledged,
    /// Initial callback left the process without an authoritative HTTP receipt; refusing
    /// duplicate initial responses so callers can handle the ambiguous outcome explicitly.
    #[error("initial interaction ACK outcome is unknown; refusing duplicate callback")]
    AckUnknown,
}

/// Ergonomic handler context for one Discord interaction turn.
///
/// Automatically transitions between initial interaction callback (`POST /interactions/.../callback`),
/// deferred original-message update (`PATCH /webhooks/.../messages/@original`), and webhook
/// follow-ups (`POST /webhooks/...`), backed by an optional 3-second auto-defer watchdog.
pub struct Ctx<T: Transport> {
    client: Arc<Client<T>>,
    cache: Arc<InMemoryCache>,
    entitlements: Arc<EntitlementCache>,
    interaction: InteractionEnvelope,
    ack: Arc<Mutex<AckState>>,
    watchdog: Mutex<Option<JoinHandle<()>>>,
    created_at: Instant,
    missed_deadline_recorded: Arc<AtomicBool>,
    metrics: Arc<InteractionAckMetrics>,
}

impl<T: Transport + 'static> Ctx<T> {
    /// Construct a new interaction context without spawning a background watchdog.
    #[must_use]
    pub fn new(
        client: Arc<Client<T>>,
        cache: Arc<InMemoryCache>,
        interaction: InteractionEnvelope,
    ) -> Self {
        Self::with_entitlements_and_metrics(
            client,
            cache,
            Arc::new(EntitlementCache::new()),
            Arc::new(InteractionAckMetrics::new()),
            interaction,
        )
    }

    /// Construct a new interaction context backed by a shared [`EntitlementCache`].
    #[must_use]
    pub fn with_entitlements(
        client: Arc<Client<T>>,
        cache: Arc<InMemoryCache>,
        entitlements: Arc<EntitlementCache>,
        interaction: InteractionEnvelope,
    ) -> Self {
        Self::with_entitlements_and_metrics(
            client,
            cache,
            entitlements,
            Arc::new(InteractionAckMetrics::new()),
            interaction,
        )
    }

    /// Construct a new interaction context backed by a shared [`EntitlementCache`] and
    /// [`InteractionAckMetrics`].
    #[must_use]
    pub fn with_entitlements_and_metrics(
        client: Arc<Client<T>>,
        cache: Arc<InMemoryCache>,
        entitlements: Arc<EntitlementCache>,
        metrics: Arc<InteractionAckMetrics>,
        interaction: InteractionEnvelope,
    ) -> Self {
        Self {
            client,
            cache,
            entitlements,
            interaction,
            ack: Arc::new(Mutex::new(AckState::Pending)),
            watchdog: Mutex::new(None),
            created_at: Instant::now(),
            missed_deadline_recorded: Arc::new(AtomicBool::new(false)),
            metrics,
        }
    }

    /// Borrow the [`InteractionAckMetrics`] attached to this interaction context.
    #[must_use]
    pub fn metrics(&self) -> &InteractionAckMetrics {
        &self.metrics
    }

    /// Arm the 3-second auto-defer watchdog: if the handler has not acknowledged the
    /// interaction after `delay`, automatically send `DEFERRED_CHANNEL_MESSAGE_WITH_SOURCE`
    /// (or `DEFERRED_UPDATE_MESSAGE` for component clicks) before Discord expires the token.
    pub fn arm_auto_defer(&self, delay: Duration, ephemeral: bool) {
        if matches!(
            self.interaction.kind,
            InteractionKind::Ping | InteractionKind::ApplicationCommandAutocomplete
        ) {
            return;
        }
        let client = Arc::clone(&self.client);
        let ack = Arc::clone(&self.ack);
        let interaction_id = self.interaction.id;
        let token = self.interaction.token.clone();
        let is_component = self.interaction.kind == InteractionKind::MessageComponent;
        let created_at = self.created_at;
        let missed_recorded = Arc::clone(&self.missed_deadline_recorded);
        let metrics = Arc::clone(&self.metrics);

        let deadline = created_at + delay;
        let handle = tokio::spawn(async move {
            sleep_until(deadline).await;
            let mut guard = ack.lock().await;
            if *guard != AckState::Pending {
                return;
            }
            record_missed_deadline_if_overdue(created_at, &missed_recorded, &metrics);
            let payload = if is_component {
                json!({ "type": 6 })
            } else if ephemeral {
                json!({ "type": 5, "data": { "flags": MessageFlags::EPHEMERAL.bits() } })
            } else {
                json!({ "type": 5 })
            };
            let req = CreateInteractionResponse::new(
                interaction_id,
                token,
                CreateInteractionResponseBodyUnion::Unknown(payload),
            );
            metrics.record_initial_response_attempt();
            match client.execute(req).await {
                Ok(_) => {
                    *guard = AckState::Deferred { ephemeral };
                    metrics.record_auto_defer_sent();
                }
                Err(err) => match classify_initial_ack_error(&err) {
                    InitialAckFailure::PreSend | InitialAckFailure::DefiniteRejection => {}
                    InitialAckFailure::AlreadyAcknowledged => {
                        *guard = AckState::Responded;
                    }
                    InitialAckFailure::ExpiredToken => {
                        record_missed_deadline_now(&missed_recorded, &metrics);
                        *guard = AckState::Unknown { ephemeral };
                        metrics.record_unknown_ack();
                    }
                    InitialAckFailure::Unknown => {
                        *guard = AckState::Unknown { ephemeral };
                        metrics.record_unknown_ack();
                    }
                },
            }
        });
        if let Ok(mut slot) = self.watchdog.try_lock()
            && let Some(prev) = slot.replace(handle)
        {
            prev.abort();
        }
    }

    /// Cancel the auto-defer watchdog cleanly when the handler finishes, recording a missed
    /// deadline if the interaction remained unacknowledged past [`HARD_INTERACTION_DEADLINE`].
    pub async fn disarm_auto_defer(&self) {
        if let Some(handle) = self.watchdog.lock().await.take() {
            handle.abort();
        }
        let guard = self.ack.lock().await;
        if *guard == AckState::Pending {
            record_missed_deadline_if_overdue(
                self.created_at,
                &self.missed_deadline_recorded,
                &self.metrics,
            );
        }
    }

    async fn execute_initial_callback(
        &self,
        guard: &mut AckState,
        req: CreateInteractionResponse,
        next_state: AckState,
        ephemeral: bool,
    ) -> Result<(), CtxError<T::Error>> {
        record_missed_deadline_if_overdue(
            self.created_at,
            &self.missed_deadline_recorded,
            &self.metrics,
        );
        self.metrics.record_initial_response_attempt();
        match self.client.execute(req).await {
            Ok(_) => {
                *guard = next_state;
                Ok(())
            }
            Err(err) => match classify_initial_ack_error(&err) {
                InitialAckFailure::PreSend | InitialAckFailure::DefiniteRejection => {
                    Err(CtxError::Client(err))
                }
                InitialAckFailure::AlreadyAcknowledged => {
                    *guard = AckState::Responded;
                    Err(CtxError::AlreadyAcknowledged)
                }
                InitialAckFailure::ExpiredToken => {
                    record_missed_deadline_now(&self.missed_deadline_recorded, &self.metrics);
                    *guard = AckState::Unknown { ephemeral };
                    self.metrics.record_unknown_ack();
                    Err(CtxError::Client(err))
                }
                InitialAckFailure::Unknown => {
                    *guard = AckState::Unknown { ephemeral };
                    self.metrics.record_unknown_ack();
                    Err(CtxError::AckUnknown)
                }
            },
        }
    }

    /// Borrow the underlying [`InteractionEnvelope`].
    #[must_use]
    pub const fn interaction(&self) -> &InteractionEnvelope {
        &self.interaction
    }

    /// Borrow the pooled [`Client<T>`].
    #[must_use]
    pub fn client(&self) -> &Client<T> {
        &self.client
    }

    /// Borrow the shared [`InMemoryCache`].
    #[must_use]
    pub fn cache(&self) -> &InMemoryCache {
        &self.cache
    }

    /// Return the current [`AckState`].
    pub async fn ack_state(&self) -> AckState {
        *self.ack.lock().await
    }

    /// Return the invoking user's locale (`Interaction.locale`).
    #[must_use]
    pub fn locale(&self) -> Option<&str> {
        self.interaction.locale.as_deref()
    }

    /// Return the guild's preferred locale (`Interaction.guild_locale`).
    #[must_use]
    pub fn guild_locale(&self) -> Option<&str> {
        self.interaction.guild_locale.as_deref()
    }

    /// Borrow the shared [`EntitlementCache`] synced with Gateway monetization events.
    #[must_use]
    pub fn entitlements(&self) -> &EntitlementCache {
        &self.entitlements
    }

    /// Verify that the invoking member holds `required` Discord [`Permissions`], returning a
    /// `!Sync` [`Grant`] proof token.
    pub fn require_perm(&self, required: Permissions) -> Result<Grant, MissingPermission> {
        Grant::check(self.interaction.member_permissions, required)
    }

    /// Fast zero-network check verifying that the invoking user or guild holds an active
    /// Discord monetization entitlement for SKU `S` (checking `InteractionEnvelope.entitlements`
    /// first, then [`Self::entitlements`] cache), returning a turn-scoped `!Sync`
    /// [`Grant<Entitled<S>>`].
    pub fn require_entitlement<S: Sku>(&self) -> Result<Grant<Entitled<S>>, MissingEntitlement> {
        check_entitlement(
            &self.interaction.entitlements,
            &self.entitlements,
            self.interaction.user_id,
            self.interaction.guild_id,
        )
    }

    /// Verify an entitlement for SKU `S` using `InteractionEnvelope.entitlements` +
    /// [`EntitlementCache`], falling back to a live REST `GET /applications/{app}/entitlements`
    /// query on cache miss and caching any active results.
    pub async fn require_entitlement_or_fetch<S: Sku>(
        &self,
    ) -> Result<Grant<Entitled<S>>, CtxError<T::Error>> {
        if let Ok(grant) = self.require_entitlement::<S>() {
            return Ok(grant);
        }
        let mut req = GetEntitlements::new(self.interaction.application_id)
            .user_id(self.interaction.user_id)
            .sku_ids(StringOrSnowflakeList::List(vec![Snowflake::new(S::SKU_ID)]))
            .exclude_ended(true)
            .exclude_deleted(true);
        if let Some(gid) = self.interaction.guild_id {
            req = req.guild_id(gid);
        }
        let fetched = self.client.execute(req).await?;
        for resp in &fetched.0 {
            self.entitlements
                .upsert(EntitlementInfo::from_response(resp));
        }
        Ok(self.require_entitlement::<S>()?)
    }

    /// Explicitly defer the interaction (`"Bot is thinking..."`).
    pub async fn defer(&self, ephemeral: bool) -> Result<(), CtxError<T::Error>> {
        let mut guard = self.ack.lock().await;
        match *guard {
            AckState::Pending => {}
            AckState::Unknown { .. } => return Err(CtxError::AckUnknown),
            AckState::Deferred { .. } | AckState::Responded => return Ok(()),
        }
        let body = if ephemeral {
            json!({ "type": 5, "data": { "flags": MessageFlags::EPHEMERAL.bits() } })
        } else {
            json!({ "type": 5 })
        };
        let req = CreateInteractionResponse::new(
            self.interaction.id,
            self.interaction.token.clone(),
            CreateInteractionResponseBodyUnion::Unknown(body),
        );
        self.execute_initial_callback(&mut guard, req, AckState::Deferred { ephemeral }, ephemeral)
            .await
    }

    /// Send a public text reply (handles initial ACK, deferred edit, or follow-up automatically).
    pub async fn reply(&self, content: impl Into<String>) -> Result<(), CtxError<T::Error>> {
        self.reply_with(content, ReplyOptions::default()).await
    }

    /// Send an ephemeral text reply visible only to the invoking user.
    pub async fn reply_ephemeral(
        &self,
        content: impl Into<String>,
    ) -> Result<(), CtxError<T::Error>> {
        self.reply_with(
            content,
            ReplyOptions {
                ephemeral: true,
                ..ReplyOptions::default()
            },
        )
        .await
    }

    /// Send a text/embed/file reply with explicit [`ReplyOptions`].
    pub async fn reply_with(
        &self,
        content: impl Into<String>,
        options: ReplyOptions,
    ) -> Result<(), CtxError<T::Error>> {
        let text = content.into();
        let flags = if options.ephemeral {
            Some(i64::from(MessageFlags::EPHEMERAL.bits()))
        } else {
            None
        };
        let embeds = if options.embeds.is_empty() {
            None
        } else {
            Some(options.embeds)
        };
        let mut guard = self.ack.lock().await;
        match *guard {
            AckState::Pending => {
                let mut req = CreateInteractionResponse::new(
                    self.interaction.id,
                    self.interaction.token.clone(),
                    CreateInteractionResponseBodyUnion::CreateMessageInteractionCallback(
                        CreateMessageInteractionCallbackRequest {
                            data: Some(IncomingWebhookInteractionRequest {
                                content: Some(text),
                                embeds,
                                flags,
                                ..Default::default()
                            }),
                            r#type: InteractionCallbackTypes::ChannelMessageWithSource,
                        },
                    ),
                );
                req.files = options.files;
                self.execute_initial_callback(
                    &mut guard,
                    req,
                    AckState::Responded,
                    options.ephemeral,
                )
                .await?;
            }
            AckState::Deferred {
                ephemeral: deferred_ephemeral,
            } if options.ephemeral && !deferred_ephemeral => {
                // Privacy invariant: editing a public deferred `@original` placeholder on Discord
                // exposes the text publicly even if `EPHEMERAL` is set. Route private replies via
                // an ephemeral follow-up webhook instead so privacy is never broken.
                let mut req = ExecuteWebhook::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    ExecuteWebhookBodyUnion::IncomingWebhookRequestPartial(
                        IncomingWebhookRequestPartial {
                            content: Some(text),
                            embeds,
                            flags,
                            ..Default::default()
                        },
                    ),
                );
                req.files = options.files;
                self.client.execute(req).await?;
                self.metrics.record_privacy_preserved_followup();
                *guard = AckState::Responded;
            }
            AckState::Deferred { .. } => {
                let mut req = UpdateOriginalWebhookMessage::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    IncomingWebhookUpdateRequestPartial {
                        content: Patch::Set(text),
                        embeds: match embeds {
                            Some(e) => Patch::Set(e),
                            None => Patch::Unchanged,
                        },
                        ..Default::default()
                    },
                );
                req.files = options.files;
                self.client.execute(req).await?;
                *guard = AckState::Responded;
            }
            AckState::Responded => {
                let mut req = ExecuteWebhook::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    ExecuteWebhookBodyUnion::IncomingWebhookRequestPartial(
                        IncomingWebhookRequestPartial {
                            content: Some(text),
                            embeds,
                            flags,
                            ..Default::default()
                        },
                    ),
                );
                req.files = options.files;
                self.client.execute(req).await?;
            }
            AckState::Unknown { .. } => return Err(CtxError::AckUnknown),
        }
        Ok(())
    }

    /// Send a Components V2 message (`IS_COMPONENTS_V2`), validating tree limits first.
    pub async fn reply_v2(
        &self,
        components: Vec<MessageComponent>,
        ephemeral: bool,
    ) -> Result<(), CtxError<T::Error>> {
        let _ = validate_v2_tree(&components).map_err(|err| match err {
            ComponentTreeError::InvalidCustomIdLen(len) => CtxError::InvalidCustomId { len },
            _ => CtxError::InvalidComponents,
        })?;
        let flags = if ephemeral {
            MessageFlags::IS_COMPONENTS_V2.union(MessageFlags::EPHEMERAL)
        } else {
            MessageFlags::IS_COMPONENTS_V2
        };
        let mut guard = self.ack.lock().await;
        match *guard {
            AckState::Pending => {
                let req = CreateInteractionResponse::new(
                    self.interaction.id,
                    self.interaction.token.clone(),
                    CreateInteractionResponseBodyUnion::CreateMessageInteractionCallback(
                        CreateMessageInteractionCallbackRequest {
                            data: Some(IncomingWebhookInteractionRequest {
                                components: Some(components),
                                flags: Some(i64::from(flags.bits())),
                                ..Default::default()
                            }),
                            r#type: InteractionCallbackTypes::ChannelMessageWithSource,
                        },
                    ),
                );
                self.execute_initial_callback(&mut guard, req, AckState::Responded, ephemeral)
                    .await?;
            }
            AckState::Deferred {
                ephemeral: deferred_ephemeral,
            } if ephemeral && !deferred_ephemeral => {
                let req = ExecuteWebhook::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    ExecuteWebhookBodyUnion::IncomingWebhookRequestPartial(
                        IncomingWebhookRequestPartial {
                            components: Some(components),
                            flags: Some(i64::from(flags.bits())),
                            ..Default::default()
                        },
                    ),
                );
                self.client.execute(req).await?;
                self.metrics.record_privacy_preserved_followup();
                *guard = AckState::Responded;
            }
            AckState::Deferred { .. } => {
                let req = UpdateOriginalWebhookMessage::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    IncomingWebhookUpdateRequestPartial {
                        components: Patch::Set(components),
                        flags: Patch::Set(i64::from(flags.bits())),
                        ..Default::default()
                    },
                );
                self.client.execute(req).await?;
                *guard = AckState::Responded;
            }
            AckState::Responded => {
                let req = ExecuteWebhook::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    ExecuteWebhookBodyUnion::IncomingWebhookRequestPartial(
                        IncomingWebhookRequestPartial {
                            components: Some(components),
                            flags: Some(i64::from(flags.bits())),
                            ..Default::default()
                        },
                    ),
                );
                self.client.execute(req).await?;
            }
            AckState::Unknown { .. } => return Err(CtxError::AckUnknown),
        }
        Ok(())
    }

    /// Update the live message carrying a clicked component in place using Components V2.
    pub async fn update_v2(
        &self,
        components: Vec<MessageComponent>,
        ephemeral: bool,
    ) -> Result<(), CtxError<T::Error>> {
        let _ = validate_v2_tree(&components).map_err(|err| match err {
            ComponentTreeError::InvalidCustomIdLen(len) => CtxError::InvalidCustomId { len },
            _ => CtxError::InvalidComponents,
        })?;
        let flags = if ephemeral {
            MessageFlags::IS_COMPONENTS_V2.union(MessageFlags::EPHEMERAL)
        } else {
            MessageFlags::IS_COMPONENTS_V2
        };
        let mut guard = self.ack.lock().await;
        match *guard {
            AckState::Pending => {
                let req = CreateInteractionResponse::new(
                    self.interaction.id,
                    self.interaction.token.clone(),
                    CreateInteractionResponseBodyUnion::UpdateMessageInteractionCallback(
                        UpdateMessageInteractionCallbackRequest {
                            data: Patch::Set(
                                IncomingWebhookUpdateForInteractionCallbackRequestPartial {
                                    components: Patch::Set(components),
                                    flags: Patch::Set(i64::from(flags.bits())),
                                    ..Default::default()
                                },
                            ),
                            r#type: InteractionCallbackTypes::UpdateMessage,
                        },
                    ),
                );
                self.execute_initial_callback(&mut guard, req, AckState::Responded, ephemeral)
                    .await?;
            }
            AckState::Deferred { .. } | AckState::Responded => {
                let req = UpdateOriginalWebhookMessage::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    IncomingWebhookUpdateRequestPartial {
                        components: Patch::Set(components),
                        flags: Patch::Set(i64::from(flags.bits())),
                        ..Default::default()
                    },
                );
                self.client.execute(req).await?;
                *guard = AckState::Responded;
            }
            AckState::Unknown { .. } => return Err(CtxError::AckUnknown),
        }
        Ok(())
    }

    /// Open a native Discord Modals V2 dialog (must be the initial response before deferring).
    pub async fn show_modal(
        &self,
        modal: ModalInteractionCallbackRequest,
    ) -> Result<(), CtxError<T::Error>> {
        validate_modal(&modal).map_err(|err| match err {
            ComponentTreeError::InvalidCustomIdLen(len) => CtxError::InvalidCustomId { len },
            _ => CtxError::InvalidComponents,
        })?;
        let mut guard = self.ack.lock().await;
        match *guard {
            AckState::Pending => {}
            AckState::Unknown { .. } => return Err(CtxError::AckUnknown),
            AckState::Deferred { .. } | AckState::Responded => {
                return Err(CtxError::AlreadyAcknowledged);
            }
        }
        let req = CreateInteractionResponse::new(
            self.interaction.id,
            self.interaction.token.clone(),
            CreateInteractionResponseBodyUnion::ModalInteractionCallback(modal),
        );
        self.execute_initial_callback(&mut guard, req, AckState::Responded, false)
            .await
    }

    /// Send a Discord API v10 native Poll reply (handles initial ACK, deferred edit, or follow-up).
    pub async fn reply_poll(
        &self,
        poll: PollCreateRequest,
        content: Option<String>,
    ) -> Result<(), CtxError<T::Error>> {
        let mut guard = self.ack.lock().await;
        match *guard {
            AckState::Pending => {
                let req = CreateInteractionResponse::new(
                    self.interaction.id,
                    self.interaction.token.clone(),
                    CreateInteractionResponseBodyUnion::CreateMessageInteractionCallback(
                        CreateMessageInteractionCallbackRequest {
                            data: Some(IncomingWebhookInteractionRequest {
                                content,
                                poll: Some(poll),
                                ..Default::default()
                            }),
                            r#type: InteractionCallbackTypes::ChannelMessageWithSource,
                        },
                    ),
                );
                self.execute_initial_callback(&mut guard, req, AckState::Responded, false)
                    .await?;
            }
            AckState::Deferred { .. } | AckState::Responded => {
                let req = ExecuteWebhook::new(
                    self.interaction.application_id,
                    self.interaction.token.clone(),
                    ExecuteWebhookBodyUnion::IncomingWebhookRequestPartial(
                        IncomingWebhookRequestPartial {
                            content,
                            poll: Some(poll),
                            ..Default::default()
                        },
                    ),
                );
                self.client.execute(req).await?;
                *guard = AckState::Responded;
            }
            AckState::Unknown { .. } => return Err(CtxError::AckUnknown),
        }
        Ok(())
    }

    /// Respond to an `APPLICATION_COMMAND_AUTOCOMPLETE` interaction with up to 25 choices.
    pub async fn autocomplete(
        &self,
        choices: &[SlashOptionChoice],
    ) -> Result<(), CtxError<T::Error>> {
        let mut guard = self.ack.lock().await;
        match *guard {
            AckState::Pending => {}
            AckState::Unknown { .. } => return Err(CtxError::AckUnknown),
            AckState::Deferred { .. } | AckState::Responded => return Ok(()),
        }
        let arr: Vec<Value> = choices
            .iter()
            .take(25)
            .map(|c| json!({ "name": c.name, "value": c.value }))
            .collect();
        let req = CreateInteractionResponse::new(
            self.interaction.id,
            self.interaction.token.clone(),
            CreateInteractionResponseBodyUnion::Unknown(json!({
                "type": 8,
                "data": { "choices": arr }
            })),
        );
        self.execute_initial_callback(&mut guard, req, AckState::Responded, false)
            .await
    }
}

impl<T: Transport> Drop for Ctx<T> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.watchdog.try_lock()
            && let Some(handle) = slot.take()
        {
            handle.abort();
        }
    }
}
