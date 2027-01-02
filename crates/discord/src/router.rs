//! Typed Discord [`DiscordRouter`] with **static `GatewayIntents` inference**,
//! privileged-intent startup guard, automatic cache updates, and inline [`WaitRegistry`].

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use relega_discord_cache::{DiscordCache as _, InMemoryCache};
use relega_discord_client::{Client, Transport};
use relega_discord_types::{GatewayDispatchKind, GatewayIntents, UserId};
use serde_json::Value;
use thiserror::Error;
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::command::{ContextCommands, SlashCommandSpec, SlashCommands};
use crate::ctx::{Ctx, CtxError, DEFAULT_AUTO_DEFER_AFTER};
use crate::custom_id::CustomId;
use crate::entitlements::{Entitled, EntitlementCache, EntitlementInfo, MissingEntitlement, Sku};
use crate::hybrid::{
    HybridConfig, HybridCtx, PrefixInvocation, format_command_usage, parse_prefix_command,
    tokenize_prefix_args,
};
use crate::interaction::{Grant, InteractionAckMetrics, InteractionEnvelope, InteractionKind};
use crate::modal::DiscordModal;

type BoxHandlerFuture<E> = Pin<Box<dyn Future<Output = Result<(), CtxError<E>>> + Send>>;
type InteractionHandler<T> =
    Arc<dyn Fn(Arc<Ctx<T>>) -> BoxHandlerFuture<<T as Transport>::Error> + Send + Sync>;
type DispatchHandler<T> = Arc<
    dyn Fn(Arc<Client<T>>, Arc<InMemoryCache>, Value) -> Pin<Box<dyn Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

/// Startup error raised when registered handlers require privileged Gateway intents that
/// were not explicitly approved by the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error(
    "Discord router requires privileged intents ({missing:?}) not opted into; pass them via allow_privileged_intents(...)"
)]
pub struct PrivilegedIntentError {
    /// Privileged intents required by registered handlers but not explicitly enabled.
    pub missing: GatewayIntents,
}

/// Result of dispatching one incoming Discord interaction or Gateway event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteOutcome {
    /// Delivered to a registered handler (or satisfied an active `WaitRegistry` waiter).
    Handled,
    /// No handler matched the event.
    Unhandled,
}

/// One-shot inline waiter registry for awaiting the next component click or modal submit
/// matching a specific `custom_id` and user.
#[derive(Default)]
pub struct WaitRegistry {
    active_waiters: AtomicUsize,
    waiters: Mutex<HashMap<(String, UserId), oneshot::Sender<InteractionEnvelope>>>,
}

impl WaitRegistry {
    /// Create an empty wait registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Wait for the next interaction from `user_id` matching `custom_id` up to `limit`.
    pub async fn wait_for(
        &self,
        custom_id: impl Into<String>,
        user_id: UserId,
        limit: Duration,
    ) -> Option<InteractionEnvelope> {
        struct WaitCleanup<'a> {
            registry: &'a WaitRegistry,
            key: (String, UserId),
            armed: bool,
        }
        impl Drop for WaitCleanup<'_> {
            fn drop(&mut self) {
                if self.armed {
                    let mut guard = self.registry.waiters.lock();
                    guard.remove(&self.key);
                    self.registry
                        .active_waiters
                        .store(guard.len(), Ordering::Release);
                }
            }
        }

        let key = (custom_id.into(), user_id);
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.waiters.lock();
            guard.insert(key.clone(), tx);
            self.active_waiters.store(guard.len(), Ordering::Release);
        }
        let mut cleanup = WaitCleanup {
            registry: self,
            key,
            armed: true,
        };
        if let Ok(Ok(env)) = timeout(limit, rx).await {
            cleanup.armed = false;
            Some(env)
        } else {
            None
        }
    }

    fn try_fulfill(&self, env: &InteractionEnvelope) -> bool {
        if self.active_waiters.load(Ordering::Acquire) == 0 {
            return false;
        }
        let Some(cid) = env.custom_id() else {
            return false;
        };
        let key = (cid.to_owned(), env.user_id);
        let sender = {
            let mut guard = self.waiters.lock();
            let removed = guard.remove(&key);
            self.active_waiters.store(guard.len(), Ordering::Release);
            removed
        };
        if let Some(tx) = sender {
            return tx.send(env.clone()).is_ok();
        }
        false
    }
}

struct ComponentEntry<T: Transport> {
    matcher: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    handler: InteractionHandler<T>,
}

/// High-level typed Discord interaction & Gateway event router with static intent inference.
pub struct DiscordRouter<T: Transport + 'static> {
    inferred_intents: GatewayIntents,
    allowed_privileged: GatewayIntents,
    auto_defer_after: Option<Duration>,
    auto_defer_ephemeral: bool,
    command_specs: Vec<SlashCommandSpec>,
    slash_handlers: Vec<InteractionHandler<T>>,
    slash_index: HashMap<String, usize>,
    context_handlers: Vec<InteractionHandler<T>>,
    context_index: HashMap<u8, HashMap<String, usize>>,
    component_handlers: Vec<ComponentEntry<T>>,
    modal_handlers: Vec<InteractionHandler<T>>,
    modal_index: HashMap<&'static str, usize>,
    autocomplete_handlers: Vec<InteractionHandler<T>>,
    autocomplete_index: HashMap<String, usize>,
    dispatch_handlers: Vec<(GatewayDispatchKind, DispatchHandler<T>)>,
    entitlements: Arc<EntitlementCache>,
    ack_metrics: Arc<InteractionAckMetrics>,
    waits: Arc<WaitRegistry>,
}

impl<T: Transport + 'static> Default for DiscordRouter<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Transport + 'static> DiscordRouter<T> {
    /// Create an empty router with 2.2s automatic defer watchdog enabled and zero intents required.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inferred_intents: GatewayIntents::EMPTY,
            allowed_privileged: GatewayIntents::EMPTY,
            auto_defer_after: Some(DEFAULT_AUTO_DEFER_AFTER),
            auto_defer_ephemeral: false,
            command_specs: Vec::new(),
            slash_handlers: Vec::new(),
            slash_index: HashMap::new(),
            context_handlers: Vec::new(),
            context_index: HashMap::new(),
            component_handlers: Vec::new(),
            modal_handlers: Vec::new(),
            modal_index: HashMap::new(),
            autocomplete_handlers: Vec::new(),
            autocomplete_index: HashMap::new(),
            dispatch_handlers: Vec::new(),
            entitlements: Arc::new(EntitlementCache::new()),
            ack_metrics: Arc::new(InteractionAckMetrics::new()),
            waits: Arc::new(WaitRegistry::new()),
        }
    }

    /// Borrow the shared [`InteractionAckMetrics`] recording initial callback attempts,
    /// auto-defers, missed 3-second deadlines, unknown HTTP receipts, and privacy fallbacks.
    #[must_use]
    pub fn ack_metrics(&self) -> Arc<InteractionAckMetrics> {
        Arc::clone(&self.ack_metrics)
    }

    /// Borrow the shared [`EntitlementCache`] kept synchronized with Gateway
    /// `ENTITLEMENT_CREATE` / `ENTITLEMENT_UPDATE` / `ENTITLEMENT_DELETE` events.
    #[must_use]
    pub fn entitlements(&self) -> Arc<EntitlementCache> {
        Arc::clone(&self.entitlements)
    }

    /// Explicitly opt into Discord privileged intents (`MESSAGE_CONTENT`, `GUILD_MEMBERS`, `GUILD_PRESENCES`).
    #[must_use]
    pub const fn allow_privileged_intents(mut self, intents: GatewayIntents) -> Self {
        self.allowed_privileged = self.allowed_privileged.union(intents);
        self
    }

    /// Configure or disable the automatic 3-second interaction defer watchdog.
    #[must_use]
    pub const fn auto_defer(mut self, after: Option<Duration>, ephemeral: bool) -> Self {
        self.auto_defer_after = after;
        self.auto_defer_ephemeral = ephemeral;
        self
    }

    /// Borrow the shared [`WaitRegistry`] for inline component/modal waiting.
    #[must_use]
    pub fn waits(&self) -> Arc<WaitRegistry> {
        Arc::clone(&self.waits)
    }

    /// Return all registered application command specs ready for [`crate::sync_commands`].
    #[must_use]
    pub fn command_specs(&self) -> &[SlashCommandSpec] {
        &self.command_specs
    }

    /// Return the exact minimal [`GatewayIntents`] bitmask inferred from all registered handlers.
    #[must_use]
    pub const fn inferred_intents(&self) -> GatewayIntents {
        self.inferred_intents
    }

    /// Validate that every privileged intent inferred from registered handlers was explicitly
    /// opted into via [`Self::allow_privileged_intents`].
    pub const fn validated_intents(&self) -> Result<GatewayIntents, PrivilegedIntentError> {
        let needed_priv = self.inferred_intents.privileged_subset();
        let missing_bits = needed_priv.bits() & !self.allowed_privileged.bits();
        if missing_bits != 0 {
            return Err(PrivilegedIntentError {
                missing: GatewayIntents::from_bits_retain(missing_bits),
            });
        }
        Ok(self.inferred_intents)
    }

    /// Register a `#[derive(SlashCommands)]` handler (requires **zero** Gateway intents!).
    #[must_use]
    pub fn slash<C, H, Fut>(mut self, handler: H) -> Self
    where
        C: SlashCommands + Send + 'static,
        H: Fn(Arc<Ctx<T>>, C) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        let specs = C::command_specs();
        let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
        self.command_specs.extend(specs);
        let handler = Arc::new(handler);
        let idx = self.slash_handlers.len();
        for name in names {
            self.slash_index.entry(name).or_insert(idx);
        }
        self.slash_handlers.push(Arc::new(move |ctx| {
            let h = Arc::clone(&handler);
            Box::pin(async move {
                let name = ctx.interaction().command_name().unwrap_or("");
                let resolved = ctx.interaction().data.get("resolved");
                match C::parse_interaction(name, ctx.interaction().options(), resolved) {
                    Ok(cmd) => h(ctx, cmd).await,
                    Err(err) => {
                        let _ = ctx.reply_ephemeral(format!("Invalid command: {err}")).await;
                        Ok(())
                    }
                }
            })
        }));
        self
    }

    /// Register a `#[derive(SlashCommands)]` handler as a **hybrid** command answering
    /// both native Discord Slash Commands (`/cmd`) and classic text prefix commands
    /// (`<prefix>cmd ...`, for example `!cmd ...`).
    ///
    /// Automatically infers `GUILD_MESSAGES | DIRECT_MESSAGES | MESSAGE_CONTENT` so
    /// [`Self::validated_intents`] requires explicit opt-in via
    /// [`Self::allow_privileged_intents`].
    #[must_use]
    pub fn hybrid<C, H, Fut>(self, prefix: impl Into<String>, handler: H) -> Self
    where
        C: SlashCommands + Send + 'static,
        H: Fn(Arc<HybridCtx<T>>, C) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        self.hybrid_with_config(HybridConfig::new(prefix), handler)
    }

    /// Register a hybrid prefix + slash command handler using an explicit [`HybridConfig`]
    /// (multiple prefixes, optional `@Bot` mention prefix, and reply reference control).
    #[must_use]
    pub fn hybrid_with_config<C, H, Fut>(mut self, config: HybridConfig, handler: H) -> Self
    where
        C: SlashCommands + Send + 'static,
        H: Fn(Arc<HybridCtx<T>>, C) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        let specs = C::command_specs();
        let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
        self.command_specs.extend(specs.clone());
        let handler = Arc::new(handler);

        // 1. Slash command dispatch path.
        let slash_handler = Arc::clone(&handler);
        let idx = self.slash_handlers.len();
        for name in names {
            self.slash_index.entry(name).or_insert(idx);
        }
        self.slash_handlers.push(Arc::new(move |ctx| {
            let h = Arc::clone(&slash_handler);
            Box::pin(async move {
                let name = ctx.interaction().command_name().unwrap_or("");
                let resolved = ctx.interaction().data.get("resolved");
                match C::parse_interaction(name, ctx.interaction().options(), resolved) {
                    Ok(cmd) => h(Arc::new(HybridCtx::from_slash(ctx)), cmd).await,
                    Err(err) => {
                        let _ = ctx.reply_ephemeral(format!("Invalid command: {err}")).await;
                        Ok(())
                    }
                }
            })
        }));

        // 2. Text prefix command dispatch path (`MESSAGE_CREATE`).
        self.inferred_intents |= GatewayIntents::GUILD_MESSAGES
            | GatewayIntents::DIRECT_MESSAGES
            | GatewayIntents::MESSAGE_CONTENT;
        let entitlements = Arc::clone(&self.entitlements);
        let prefix_handler = Arc::clone(&handler);
        let specs = Arc::new(specs);
        self.dispatch_handlers.push((
            GatewayDispatchKind::MessageCreate,
            Arc::new(move |client, cache, data| {
                let config = config.clone();
                let entitlements = Arc::clone(&entitlements);
                let h = Arc::clone(&prefix_handler);
                let specs = Arc::clone(&specs);
                Box::pin(async move {
                    let content = data.get("content").and_then(Value::as_str).unwrap_or("");
                    let Some((matched_prefix, after_prefix)) = config.strip_prefix(content) else {
                        return;
                    };
                    let Some(invocation) =
                        PrefixInvocation::from_message_json(&data, matched_prefix, Some(&cache))
                    else {
                        return;
                    };
                    if invocation.user_is_bot {
                        return;
                    }
                    let ctx = Arc::new(HybridCtx::from_prefix(
                        client,
                        cache,
                        entitlements,
                        invocation,
                        config.reply_reference,
                    ));
                    match parse_prefix_command::<C>(after_prefix) {
                        Ok(Some(cmd)) => {
                            let _ = h(ctx, cmd).await;
                        }
                        Ok(None) => {}
                        Err(err) => {
                            let toks = tokenize_prefix_args(after_prefix);
                            let cmd_name = toks.first().map_or("", |t| t.text.as_str());
                            let usage =
                                format_command_usage(ctx.prefix().unwrap_or("!"), &specs, cmd_name);
                            let _ = ctx.reply(format!("Invalid command: {err}\n{usage}")).await;
                        }
                    }
                })
            }),
        ));
        self
    }

    /// Register a monetization-gated `#[derive(SlashCommands)]` handler requiring active SKU `S`.
    ///
    /// Checks `InteractionEnvelope.entitlements`, then the shared [`EntitlementCache`], and
    /// mints a turn-scoped `!Sync` [`Grant<Entitled<S>>`] for `handler` — or invokes `on_denied`
    /// when the user/guild is not entitled.
    #[must_use]
    pub fn slash_entitled<C, S, Denied, DeniedFut, H, Fut>(
        mut self,
        on_denied: Denied,
        handler: H,
    ) -> Self
    where
        C: SlashCommands + Send + 'static,
        S: Sku,
        Denied: Fn(Arc<Ctx<T>>, C, MissingEntitlement) -> DeniedFut + Send + Sync + 'static,
        DeniedFut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
        H: Fn(Arc<Ctx<T>>, C, Grant<Entitled<S>>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        let specs = C::command_specs();
        let names: Vec<String> = specs.iter().map(|s| s.name.clone()).collect();
        self.command_specs.extend(specs);
        let on_denied = Arc::new(on_denied);
        let handler = Arc::new(handler);
        let idx = self.slash_handlers.len();
        for name in names {
            self.slash_index.entry(name).or_insert(idx);
        }
        self.slash_handlers.push(Arc::new(move |ctx| {
            let on_denied = Arc::clone(&on_denied);
            let h = Arc::clone(&handler);
            Box::pin(async move {
                let name = ctx.interaction().command_name().unwrap_or("");
                let resolved = ctx.interaction().data.get("resolved");
                match C::parse_interaction(name, ctx.interaction().options(), resolved) {
                    Ok(cmd) => match ctx.require_entitlement::<S>() {
                        Ok(grant) => h(ctx, cmd, grant).await,
                        Err(missing) => on_denied(ctx, cmd, missing).await,
                    },
                    Err(err) => {
                        let _ = ctx.reply_ephemeral(format!("Invalid command: {err}")).await;
                        Ok(())
                    }
                }
            })
        }));
        self
    }

    /// Register a `#[derive(ContextCommands)]` User/Message context menu handler.
    #[must_use]
    pub fn context<C, H, Fut>(mut self, handler: H) -> Self
    where
        C: ContextCommands + Send + 'static,
        H: Fn(Arc<Ctx<T>>, C) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        let specs = C::command_specs();
        let keys: Vec<(u8, String)> = specs
            .iter()
            .map(|s| (s.kind as u8, s.name.clone()))
            .collect();
        self.command_specs.extend(specs);
        let handler = Arc::new(handler);
        let idx = self.context_handlers.len();
        for (kind, name) in keys {
            self.context_index
                .entry(kind)
                .or_default()
                .entry(name)
                .or_insert(idx);
        }
        self.context_handlers.push(Arc::new(move |ctx| {
            let h = Arc::clone(&handler);
            Box::pin(async move {
                let kind = ctx.interaction().command_type();
                let name = ctx.interaction().command_name().unwrap_or("");
                let Some(target) = ctx.interaction().target_id() else {
                    return Ok(());
                };
                match C::parse_context(kind, name, target) {
                    Ok(cmd) => h(ctx, cmd).await,
                    Err(_) => Ok(()),
                }
            })
        }));
        self
    }

    /// Register a `#[derive(CustomId)]` button/select component handler.
    #[must_use]
    pub fn component<Id, H, Fut>(mut self, handler: H) -> Self
    where
        Id: CustomId + Send + 'static,
        H: Fn(Arc<Ctx<T>>, Id) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.component_handlers.push(ComponentEntry {
            matcher: Arc::new(Id::matches),
            handler: Arc::new(move |ctx| {
                let h = Arc::clone(&handler);
                Box::pin(async move {
                    let raw = ctx.interaction().custom_id().unwrap_or("");
                    match Id::decode(raw) {
                        Ok(id) => h(ctx, id).await,
                        Err(err) => {
                            let _ = ctx.reply_ephemeral(format!("Invalid action: {err}")).await;
                            Ok(())
                        }
                    }
                })
            }),
        });
        self
    }

    /// Register a `#[derive(DiscordModal)]` modal submission handler.
    #[must_use]
    pub fn modal<M, H, Fut>(mut self, handler: H) -> Self
    where
        M: DiscordModal + Send + 'static,
        H: Fn(Arc<Ctx<T>>, M) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let idx = self.modal_handlers.len();
        self.modal_index.entry(M::CUSTOM_ID).or_insert(idx);
        self.modal_handlers.push(Arc::new(move |ctx| {
            let h = Arc::clone(&handler);
            Box::pin(async move {
                match M::from_modal_submit(ctx.interaction().modal_components()) {
                    Ok(parsed) => h(ctx, parsed).await,
                    Err(err) => {
                        let _ = ctx.reply_ephemeral(format!("Invalid form: {err}")).await;
                        Ok(())
                    }
                }
            })
        }));
        self
    }

    /// Register an autocomplete handler for `command_name`.
    #[must_use]
    pub fn autocomplete<H, Fut>(mut self, command_name: impl Into<String>, handler: H) -> Self
    where
        H: Fn(Arc<Ctx<T>>, String, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), CtxError<T::Error>>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let command_name = command_name.into();
        let idx = self.autocomplete_handlers.len();
        self.autocomplete_index.entry(command_name).or_insert(idx);
        self.autocomplete_handlers.push(Arc::new(move |ctx| {
            let h = Arc::clone(&handler);
            Box::pin(async move {
                let focused = ctx
                    .interaction()
                    .focused_autocomplete_option()
                    .map(|(opt, val)| (opt.to_owned(), val));
                if let Some((opt, val)) = focused {
                    h(ctx, opt, val).await
                } else {
                    Ok(())
                }
            })
        }));
        self
    }

    /// Register a `MESSAGE_CREATE` handler (infers `GUILD_MESSAGES | DIRECT_MESSAGES`).
    #[must_use]
    pub fn on_message<H, Fut>(mut self, handler: H) -> Self
    where
        H: Fn(Arc<Client<T>>, Arc<InMemoryCache>, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.inferred_intents |= GatewayIntents::GUILD_MESSAGES | GatewayIntents::DIRECT_MESSAGES;
        let h = Arc::new(handler);
        self.dispatch_handlers.push((
            GatewayDispatchKind::MessageCreate,
            Arc::new(move |client, cache, data| Box::pin(h(client, cache, data))),
        ));
        self
    }

    /// Register a `MESSAGE_CREATE` handler reading message text content
    /// (infers privileged `MESSAGE_CONTENT` intent!).
    #[must_use]
    pub fn on_message_content<H, Fut>(mut self, handler: H) -> Self
    where
        H: Fn(Arc<Client<T>>, Arc<InMemoryCache>, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.inferred_intents |= GatewayIntents::MESSAGE_CONTENT;
        self.on_message(handler)
    }

    /// Register a `GUILD_MEMBER_ADD` handler (infers privileged `GUILD_MEMBERS` intent!).
    #[must_use]
    pub fn on_guild_member_add<H, Fut>(mut self, handler: H) -> Self
    where
        H: Fn(Arc<Client<T>>, Arc<InMemoryCache>, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.inferred_intents |= GatewayIntents::GUILDS | GatewayIntents::GUILD_MEMBERS;
        let h = Arc::new(handler);
        self.dispatch_handlers.push((
            GatewayDispatchKind::GuildMemberAdd,
            Arc::new(move |client, cache, data| Box::pin(h(client, cache, data))),
        ));
        self
    }

    /// Register a `VOICE_STATE_UPDATE` handler (infers `GUILD_VOICE_STATES`).
    #[must_use]
    pub fn on_voice_state<H, Fut>(mut self, handler: H) -> Self
    where
        H: Fn(Arc<Client<T>>, Arc<InMemoryCache>, Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        self.inferred_intents |= GatewayIntents::GUILD_VOICE_STATES;
        let h = Arc::new(handler);
        self.dispatch_handlers.push((
            GatewayDispatchKind::VoiceStateUpdate,
            Arc::new(move |client, cache, data| Box::pin(h(client, cache, data))),
        ));
        self
    }

    /// Register an `ENTITLEMENT_CREATE` Gateway handler (also updates [`Self::entitlements`]).
    #[must_use]
    pub fn on_entitlement_create<H, Fut>(mut self, handler: H) -> Self
    where
        H: Fn(Arc<Client<T>>, EntitlementInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let h = Arc::new(handler);
        self.dispatch_handlers.push((
            GatewayDispatchKind::EntitlementCreate,
            Arc::new(move |client, _cache, data| {
                let h = Arc::clone(&h);
                Box::pin(async move {
                    if let Some(info) = EntitlementInfo::from_json(&data) {
                        h(client, info).await;
                    }
                })
            }),
        ));
        self
    }

    /// Register an `ENTITLEMENT_UPDATE` Gateway handler (also updates [`Self::entitlements`]).
    #[must_use]
    pub fn on_entitlement_update<H, Fut>(mut self, handler: H) -> Self
    where
        H: Fn(Arc<Client<T>>, EntitlementInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let h = Arc::new(handler);
        self.dispatch_handlers.push((
            GatewayDispatchKind::EntitlementUpdate,
            Arc::new(move |client, _cache, data| {
                let h = Arc::clone(&h);
                Box::pin(async move {
                    if let Some(info) = EntitlementInfo::from_json(&data) {
                        h(client, info).await;
                    }
                })
            }),
        ));
        self
    }

    /// Register an `ENTITLEMENT_DELETE` Gateway handler (also removes from [`Self::entitlements`]).
    #[must_use]
    pub fn on_entitlement_delete<H, Fut>(mut self, handler: H) -> Self
    where
        H: Fn(Arc<Client<T>>, EntitlementInfo) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = ()> + Send + 'static,
    {
        let h = Arc::new(handler);
        self.dispatch_handlers.push((
            GatewayDispatchKind::EntitlementDelete,
            Arc::new(move |client, _cache, data| {
                let h = Arc::clone(&h);
                Box::pin(async move {
                    if let Some(info) = EntitlementInfo::from_json(&data) {
                        h(client, info).await;
                    }
                })
            }),
        ));
        self
    }

    /// Dispatch a single parsed [`InteractionEnvelope`] through the router.
    pub async fn dispatch_interaction(
        &self,
        client: Arc<Client<T>>,
        cache: Arc<InMemoryCache>,
        env: InteractionEnvelope,
    ) -> Result<RouteOutcome, CtxError<T::Error>> {
        if env.user_is_bot {
            return Ok(RouteOutcome::Unhandled);
        }
        if matches!(
            env.kind,
            InteractionKind::MessageComponent | InteractionKind::ModalSubmit
        ) && self.waits.try_fulfill(&env)
        {
            return Ok(RouteOutcome::Handled);
        }

        let handler = self.match_interaction_handler(&env);
        let Some(handler) = handler else {
            return Ok(RouteOutcome::Unhandled);
        };

        let ctx = Arc::new(Ctx::with_entitlements_and_metrics(
            client,
            cache,
            Arc::clone(&self.entitlements),
            Arc::clone(&self.ack_metrics),
            env,
        ));
        if let Some(delay) = self.auto_defer_after {
            ctx.arm_auto_defer(delay, self.auto_defer_ephemeral);
        }
        let result = handler(Arc::clone(&ctx)).await;
        ctx.disarm_auto_defer().await;
        result.map(|()| RouteOutcome::Handled)
    }

    /// Dispatch a raw Gateway v10 event, updating `cache` automatically before routing.
    pub async fn dispatch_gateway_dispatch(
        &self,
        client: Arc<Client<T>>,
        cache: Arc<InMemoryCache>,
        kind: &GatewayDispatchKind,
        data: Value,
    ) -> Result<RouteOutcome, CtxError<T::Error>> {
        cache.apply_dispatch(kind, &data);
        if matches!(
            kind,
            GatewayDispatchKind::EntitlementCreate | GatewayDispatchKind::EntitlementUpdate
        ) && let Some(info) = EntitlementInfo::from_json(&data)
        {
            self.entitlements.upsert(info);
        } else if *kind == GatewayDispatchKind::EntitlementDelete
            && let Some(info) = EntitlementInfo::from_json(&data)
        {
            self.entitlements.remove(info.id);
        }
        if *kind == GatewayDispatchKind::InteractionCreate
            && let Some(env) = InteractionEnvelope::from_json(&data)
        {
            return self.dispatch_interaction(client, cache, env).await;
        }
        let mut handled = false;
        for (target, handler) in &self.dispatch_handlers {
            if target == kind {
                handler(Arc::clone(&client), Arc::clone(&cache), data.clone()).await;
                handled = true;
            }
        }
        Ok(if handled {
            RouteOutcome::Handled
        } else {
            RouteOutcome::Unhandled
        })
    }

    fn match_interaction_handler(
        &self,
        env: &InteractionEnvelope,
    ) -> Option<InteractionHandler<T>> {
        match env.kind {
            InteractionKind::ApplicationCommand => {
                let name = env.command_name()?;
                let cmd_type = env.command_type();
                if cmd_type == 1 {
                    let &idx = self.slash_index.get(name)?;
                    self.slash_handlers.get(idx).map(Arc::clone)
                } else {
                    let &idx = self.context_index.get(&cmd_type)?.get(name)?;
                    self.context_handlers.get(idx).map(Arc::clone)
                }
            }
            InteractionKind::MessageComponent => {
                let cid = env.custom_id()?;
                self.component_handlers
                    .iter()
                    .find(|e| (e.matcher)(cid))
                    .map(|e| Arc::clone(&e.handler))
            }
            InteractionKind::ModalSubmit => {
                let cid = env.custom_id()?;
                let &idx = self.modal_index.get(cid)?;
                self.modal_handlers.get(idx).map(Arc::clone)
            }
            InteractionKind::ApplicationCommandAutocomplete => {
                let name = env.command_name()?;
                let &idx = self.autocomplete_index.get(name)?;
                self.autocomplete_handlers.get(idx).map(Arc::clone)
            }
            InteractionKind::Ping => None,
        }
    }
}
