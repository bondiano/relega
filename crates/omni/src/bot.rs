//! High-level declarative [`OmniBot`] builder composing [`OmniCommand`], [`OmniDialog`],
//! [`OmniFormSpec`], async DI/grant handlers (`Provides<T>` / `Res<T>` / `!Sync Grant<G>`),
//! automatic Telegram step-by-step form execution, stale-button recovery, proactive
//! [`relega_flow::BgManager`] live updates, media/reaction hooks, and persisted locale
//! preferences over [`crate::OmniActor`].

use std::collections::BTreeMap;
use std::future::Future;
use std::marker::PhantomData;
use std::mem::{replace, take};
use std::sync::Arc;

use relega_core::router::Grant;
use relega_flow::{
    BgDialogCommand, BgDialogOp, BgDialogResult, BgUpdateMode, apply_json_merge_patch,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::adapter::{ChannelCapabilities, FormCapability};
use crate::dialog::{
    DialogAdapter, DialogSessionState, DynActionOutcome, DynFormOutcome, DynNav, ErasedDialog,
    OmniDialog, TypedDialogAdapter,
};
use crate::event::{OmniCommand, OmniCommandError, OmniCommandSpec, OmniEvent, link_command_spec};
use crate::form::{
    FormOrigin, OmniFormSpec, PendingFormAction, PendingFormState, parse_form_action,
};
use crate::runtime::{BgDialogTurnResult, BotDirective, OmniActor, OmniCtx, OmniFuture, OmniReply};
use crate::ui::{ChannelOptions, OmniAttachment, OmniForm, OmniFormFieldKind};

/// Persisted session envelope managed automatically by [`OmniBot`].
///
/// Keeps user domain `state`, active dialog step + `back` history + `@<rev>` revision,
/// in-progress Telegram linear form state, and persisted locale preference together so
/// restarts and `/link` handoffs preserve the full conversation cleanly.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OmniSession<St> {
    /// Application domain state shared across Telegram, Discord, and Web.
    pub state: St,
    /// Currently active `omni_dialog!` session, if any.
    #[serde(default)]
    pub dialog: Option<DialogSessionState>,
    /// Currently active Telegram step-by-step form collection, if any.
    #[serde(default)]
    pub pending_form: Option<PendingFormState>,
    /// Persisted user locale preference (e.g. `"en"`, `"ru"` set via `/lang`).
    #[serde(default)]
    pub locale: Option<String>,
}

type AsyncCommandHandler<St, D, C> =
    Box<dyn Fn(St, OmniCtx<D>, C) -> OmniFuture<'static, St> + Send + Sync>;
type AsyncTextHandler<St, D> =
    Box<dyn Fn(St, OmniCtx<D>, String) -> OmniFuture<'static, St> + Send + Sync>;
type AsyncMediaHandler<St, D> = Box<
    dyn Fn(St, OmniCtx<D>, Vec<OmniAttachment>, Option<String>) -> OmniFuture<'static, St>
        + Send
        + Sync,
>;
type AsyncReactionHandler<St, D> =
    Box<dyn Fn(St, OmniCtx<D>, String, String, bool) -> OmniFuture<'static, St> + Send + Sync>;
type FieldValidator = Box<dyn Fn(&str, Option<&str>, &OmniCtx) -> Result<(), String> + Send + Sync>;
type AsyncBotFormRunner<St, D> = Box<
    dyn Fn(
            St,
            OmniCtx<D>,
            BTreeMap<String, String>,
        ) -> OmniFuture<'static, (St, Result<(), String>)>
        + Send
        + Sync,
>;

struct RegisteredForm<St, D> {
    validate_field: FieldValidator,
    handle: AsyncBotFormRunner<St, D>,
}

/// Declarative multi-channel bot builder implementing [`OmniActor`] once for Telegram, Discord,
/// and Web with full async handlers, `Provides<T>`/`Res<T>` DI, `!Sync Grant<G>`, `TurnScope`,
/// `omni_dialog!`, `#[derive(OmniForm)]`, media/reaction routing, and `BgManager` live updates.
pub struct OmniBot<St, C, D = ()> {
    deps: Arc<D>,
    command_handler: Option<AsyncCommandHandler<St, D, C>>,
    text_handler: Option<AsyncTextHandler<St, D>>,
    media_handler: Option<AsyncMediaHandler<St, D>>,
    reaction_handler: Option<AsyncReactionHandler<St, D>>,
    dialogs: BTreeMap<&'static str, Box<dyn ErasedDialog<St, D>>>,
    forms: BTreeMap<&'static str, RegisteredForm<St, D>>,
    include_link_command: bool,
    _cmd: PhantomData<fn(C)>,
}

impl<St, C> Default for OmniBot<St, C, ()>
where
    St: Default + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    C: OmniCommand + Send + 'static,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<St, C> OmniBot<St, C, ()>
where
    St: Default + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    C: OmniCommand + Send + 'static,
{
    /// Create an empty [`OmniBot`] with `()` dependencies for domain state `St` and command enum `C`.
    #[must_use]
    pub fn new() -> Self {
        Self::with_deps(())
    }
}

impl<St, C, D> OmniBot<St, C, D>
where
    St: Default + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    C: OmniCommand + Send + 'static,
    D: Send + Sync + 'static,
{
    /// Create an empty [`OmniBot`] carrying typed application dependencies `D`
    /// accessible inside every async handler via `ctx.deps()`, `ctx.provide::<T>()`, and `ctx.res::<T>()`.
    #[must_use]
    pub fn with_deps(deps: D) -> Self {
        Self {
            deps: Arc::new(deps),
            command_handler: None,
            text_handler: None,
            media_handler: None,
            reaction_handler: None,
            dialogs: BTreeMap::new(),
            forms: BTreeMap::new(),
            include_link_command: true,
            _cmd: PhantomData,
        }
    }

    /// Control whether [`Self::command_specs`] includes the built-in `/link [code]` command
    /// (enabled by default).
    #[must_use]
    pub const fn with_link_command_spec(mut self, include: bool) -> Self {
        self.include_link_command = include;
        self
    }

    /// Register an **async** typed slash command handler for `C`.
    #[must_use]
    pub fn on_command<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(St, OmniCtx<D>, C) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = St> + Send + 'static,
    {
        self.command_handler = Some(Box::new(move |st, ctx, cmd| Box::pin(f(st, ctx, cmd))));
        self
    }

    /// Register a synchronous typed slash command handler for `C` (convenience wrapper).
    #[must_use]
    pub fn on_command_sync(
        mut self,
        f: impl Fn(&mut St, &OmniCtx<D>, C) + Send + Sync + 'static,
    ) -> Self {
        let f = Arc::new(f);
        self.command_handler = Some(Box::new(move |mut st, ctx, cmd| {
            let f = Arc::clone(&f);
            Box::pin(async move {
                f(&mut st, &ctx, cmd);
                st
            })
        }));
        self
    }

    /// Register an **authorized async** slash command handler: runs `check`, mints a `!Sync`
    /// [`Grant<G>`] on `Some(proof)`, and passes it directly into `handler`; invokes `on_denied`
    /// when unauthorized.
    #[must_use]
    pub fn on_command_authorized<G, Check, CheckFut, Denied, DeniedFut, H, HFut>(
        mut self,
        check: Check,
        on_denied: Denied,
        handler: H,
    ) -> Self
    where
        G: Send + 'static,
        Check: Fn(&St, &OmniCtx<D>, &C) -> CheckFut + Send + Sync + 'static,
        CheckFut: Future<Output = Option<G>> + Send + 'static,
        Denied: Fn(St, OmniCtx<D>, C) -> DeniedFut + Send + Sync + 'static,
        DeniedFut: Future<Output = St> + Send + 'static,
        H: Fn(St, OmniCtx<D>, C, Grant<G>) -> HFut + Send + Sync + 'static,
        HFut: Future<Output = St> + Send + 'static,
    {
        let check = Arc::new(check);
        let on_denied = Arc::new(on_denied);
        let handler = Arc::new(handler);
        self.command_handler = Some(Box::new(move |st, ctx, cmd| {
            let check = Arc::clone(&check);
            let on_denied = Arc::clone(&on_denied);
            let handler = Arc::clone(&handler);
            Box::pin(async move {
                let maybe_proof = check(&st, &ctx, &cmd).await;
                if let Some(proof) = maybe_proof {
                    let grant = ctx.grant(proof);
                    handler(st, ctx, cmd, grant).await
                } else {
                    on_denied(st, ctx, cmd).await
                }
            })
        }));
        self
    }

    /// Register an **async** fallback plain-text handler invoked when neither an active form
    /// nor an active dialog's `on text` consumed the message.
    #[must_use]
    pub fn on_text<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(St, OmniCtx<D>, String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = St> + Send + 'static,
    {
        self.text_handler = Some(Box::new(move |st, ctx, text| Box::pin(f(st, ctx, text))));
        self
    }

    /// Register a synchronous fallback plain-text handler (convenience wrapper).
    #[must_use]
    pub fn on_text_sync(
        mut self,
        f: impl Fn(&mut St, &OmniCtx<D>, &str) + Send + Sync + 'static,
    ) -> Self {
        let f = Arc::new(f);
        self.text_handler = Some(Box::new(move |mut st, ctx, text| {
            let f = Arc::clone(&f);
            Box::pin(async move {
                f(&mut st, &ctx, &text);
                st
            })
        }));
        self
    }

    /// Register an **async** handler for inbound media attachments (`OmniEvent::Media`).
    #[must_use]
    pub fn on_media<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(St, OmniCtx<D>, Vec<OmniAttachment>, Option<String>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = St> + Send + 'static,
    {
        self.media_handler = Some(Box::new(move |st, ctx, att, cap| {
            Box::pin(f(st, ctx, att, cap))
        }));
        self
    }

    /// Register an **async** handler for inbound emoji reactions (`OmniEvent::Reaction`).
    #[must_use]
    pub fn on_reaction<F, Fut>(mut self, f: F) -> Self
    where
        F: Fn(St, OmniCtx<D>, String, String, bool) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = St> + Send + 'static,
    {
        self.reaction_handler = Some(Box::new(move |st, ctx, msg_id, emoji, added| {
            Box::pin(f(st, ctx, msg_id, emoji, added))
        }));
        self
    }

    /// Attach a state-machine dialog generated by `omni_dialog!` with `Deps = ()`
    /// (compatible with any bot dependency type `D`).
    #[must_use]
    pub fn dialog<Dg: OmniDialog<State = St, Deps = ()>>(mut self, dialog: Dg) -> Self {
        let _ = self
            .dialogs
            .insert(Dg::ID, Box::new(DialogAdapter::<Dg, D>::new(dialog)));
        self
    }

    /// Attach a state-machine dialog generated by `omni_dialog!` that uses `deps: D`
    /// directly inside its sync or async loaders and action handlers.
    #[must_use]
    pub fn dialog_with_deps<Dg: OmniDialog<State = St, Deps = D>>(mut self, dialog: Dg) -> Self {
        let _ = self
            .dialogs
            .insert(Dg::ID, Box::new(TypedDialogAdapter::new(dialog)));
        self
    }

    /// Attach an **async** typed [`OmniFormSpec`] handler callable from top-level commands
    /// (`ctx.open_form::<F>()`).
    #[must_use]
    pub fn on_form<F, H, Fut>(mut self, f: H) -> Self
    where
        F: OmniFormSpec + Send + 'static,
        H: Fn(St, OmniCtx<D>, F) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = St> + Send + 'static,
    {
        let f = Arc::new(f);
        let entry = RegisteredForm {
            validate_field: Box::new(|field_id, raw, ctx| F::validate_field(field_id, raw, ctx)),
            handle: Box::new(move |st, ctx, values| {
                let f = Arc::clone(&f);
                Box::pin(async move {
                    let untyped = ctx.untyped();
                    match F::from_values(&values, &untyped) {
                        Ok(parsed) => {
                            let next = f(st, ctx, parsed).await;
                            (next, Ok(()))
                        }
                        Err(err) => (st, Err(err.to_string())),
                    }
                })
            }),
        };
        let _ = self.forms.insert(F::FORM_ID, entry);
        self
    }

    /// Attach a synchronous typed [`OmniFormSpec`] handler (convenience wrapper).
    #[must_use]
    pub fn on_form_sync<F: OmniFormSpec + Send + 'static>(
        self,
        f: impl Fn(&mut St, &OmniCtx<D>, F) + Send + Sync + 'static,
    ) -> Self {
        let f = Arc::new(f);
        self.on_form(move |mut st, ctx, parsed: F| {
            let f = Arc::clone(&f);
            async move {
                f(&mut st, &ctx, parsed);
                st
            }
        })
    }

    /// Return all command registration specs (`C::command_specs()` plus optional `/link`).
    #[must_use]
    pub fn command_specs(&self) -> Vec<OmniCommandSpec> {
        let mut specs = C::command_specs().to_vec();
        if self.include_link_command && !specs.iter().any(|s| s.name == "link") {
            specs.push(link_command_spec());
        }
        specs
    }

    #[expect(
        clippy::too_many_lines,
        reason = "ordered omni turn pipeline: commands, BgDialog, forms, actions, media, reactions, text"
    )]
    async fn handle_async(
        &self,
        session: &mut OmniSession<St>,
        ctx: &OmniCtx<D>,
        event: OmniEvent,
    ) {
        let untyped = ctx.untyped();

        // 0. Proactive background live-dialog command (`BgManager`).
        if let OmniEvent::BgDialog(bg_cmd) = event {
            let res = self.handle_bg_dialog(session, ctx, bg_cmd).await;
            ctx.scope().insert(BgDialogTurnResult(res));
            Self::finalize_turn(session, &untyped);
            return;
        }

        // 1. Top-level commands always interrupt an active Telegram linear form cleanly.
        if let OmniEvent::Command {
            ref name, ref args, ..
        } = event
        {
            match C::parse_omni(name, args) {
                Ok(cmd) => {
                    session.pending_form = None;
                    if let Some(handler) = &self.command_handler {
                        let current = take(&mut session.state);
                        session.state = handler(current, ctx.clone(), cmd).await;
                        self.apply_directives(session, ctx).await;
                    }
                    Self::finalize_turn(session, &untyped);
                    return;
                }
                Err(OmniCommandError::MissingArgument(arg)) => {
                    let usage = C::spec_for(name).map_or_else(|| format!("/{name}"), |s| s.usage());
                    ctx.reply(
                        ctx.t_args("omni.cmd.missing_arg", &[("arg", arg), ("usage", &usage)]),
                    );
                    Self::finalize_turn(session, &untyped);
                    return;
                }
                Err(OmniCommandError::InvalidArgument { name: arg, value }) => {
                    let usage = C::spec_for(name).map_or_else(|| format!("/{name}"), |s| s.usage());
                    ctx.reply(ctx.t_args(
                        "omni.cmd.invalid_arg",
                        &[("arg", arg), ("value", &value), ("usage", &usage)],
                    ));
                    Self::finalize_turn(session, &untyped);
                    return;
                }
                Err(OmniCommandError::UnknownCommand(_)) => {
                    if name == "cancel" {
                        self.handle_builtin_cancel(session, ctx).await;
                        Self::finalize_turn(session, &untyped);
                        return;
                    }
                }
            }
        }

        // 2. Active Telegram step-by-step form runner intercepts form callbacks and text input.
        if session.pending_form.is_some()
            && self.try_handle_pending_form(session, ctx, &event).await
        {
            Self::finalize_turn(session, &untyped);
            return;
        }

        // 3. Direct FormSubmit (Discord Modals V2 / Web modal / completed Telegram linear form).
        if let OmniEvent::FormSubmit { form_id, values } = event {
            self.dispatch_form_submit(session, ctx, &form_id, values, None)
                .await;
            Self::finalize_turn(session, &untyped);
            return;
        }

        // 4. Interactive button clicks (`OmniEvent::Action`).
        if let OmniEvent::Action { action_id, .. } = event {
            if parse_form_action(&action_id).is_some() {
                ctx.toast(ctx.t("omni.dialog.stale"));
                self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                    .await;
                Self::finalize_turn(session, &untyped);
                return;
            }
            self.dispatch_dialog_action(session, ctx, &action_id).await;
            Self::finalize_turn(session, &untyped);
            return;
        }

        // 5. Media attachments (`OmniEvent::Media`).
        if let OmniEvent::Media {
            attachments,
            caption,
            ..
        } = event
        {
            if let Some(handler) = &self.media_handler {
                let current = take(&mut session.state);
                session.state = handler(current, ctx.clone(), attachments, caption).await;
                self.apply_directives(session, ctx).await;
            }
            Self::finalize_turn(session, &untyped);
            return;
        }

        // 6. Emoji reactions (`OmniEvent::Reaction`).
        if let OmniEvent::Reaction {
            message_id,
            emoji,
            added,
        } = event
        {
            if let Some(handler) = &self.reaction_handler {
                let current = take(&mut session.state);
                session.state = handler(current, ctx.clone(), message_id, emoji, added).await;
                self.apply_directives(session, ctx).await;
            }
            Self::finalize_turn(session, &untyped);
            return;
        }

        // 7. Ordinary text messages -> active dialog `on text` or bot fallback `.on_text(...)`.
        if let OmniEvent::Text { text } = event {
            if let Some(nav) = self.try_dialog_text(session, ctx, &text).await {
                self.apply_nav(session, ctx, nav).await;
            } else if let Some(handler) = &self.text_handler {
                let current = take(&mut session.state);
                session.state = handler(current, ctx.clone(), text).await;
                self.apply_directives(session, ctx).await;
            }
            Self::finalize_turn(session, &untyped);
            return;
        }

        Self::finalize_turn(session, &untyped);
    }

    async fn handle_bg_dialog(
        &self,
        session: &mut OmniSession<St>,
        ctx: &OmniCtx<D>,
        cmd: BgDialogCommand,
    ) -> BgDialogResult {
        let Some(active) = session.dialog.as_ref() else {
            return BgDialogResult {
                applied: false,
                new_revision: None,
                active_window: None,
            };
        };
        if let Some(expected) = &cmd.dialog_id
            && expected != &active.dialog_id
        {
            return BgDialogResult {
                applied: false,
                new_revision: Some(active.revision),
                active_window: Some(active.step_wire.clone()),
            };
        }

        match cmd.op {
            BgDialogOp::Refresh => {
                if let Some(d) = session.dialog.as_mut() {
                    d.revision = d.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, cmd.mode).await;
            }
            BgDialogOp::PatchState { patch } => {
                if let Ok(mut state_val) = serde_json::to_value(&session.state) {
                    apply_json_merge_patch(&mut state_val, &patch);
                    if let Ok(updated) = serde_json::from_value::<St>(state_val) {
                        session.state = updated;
                    }
                }
                if let Some(d) = session.dialog.as_mut() {
                    d.revision = d.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, cmd.mode).await;
            }
            BgDialogOp::SwitchWindow { window_wire, patch } => {
                if let Some(patch) = patch
                    && let Ok(mut state_val) = serde_json::to_value(&session.state)
                {
                    apply_json_merge_patch(&mut state_val, &patch);
                    if let Ok(updated) = serde_json::from_value::<St>(state_val) {
                        session.state = updated;
                    }
                }
                if let Some(d) = session.dialog.as_mut() {
                    let prev = replace(&mut d.step_wire, window_wire);
                    d.history.push(prev);
                    d.revision = d.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, cmd.mode).await;
            }
            BgDialogOp::Close { final_text } => {
                let next_rev = session
                    .dialog
                    .as_ref()
                    .map(|d| d.revision.saturating_add(1));
                session.dialog = None;
                if let Some(msg) = final_text {
                    ctx.reply(msg);
                }
                return BgDialogResult {
                    applied: true,
                    new_revision: next_rev,
                    active_window: None,
                };
            }
        }

        BgDialogResult {
            applied: true,
            new_revision: session.dialog.as_ref().map(|d| d.revision),
            active_window: session.dialog.as_ref().map(|d| d.step_wire.clone()),
        }
    }

    async fn handle_builtin_cancel(&self, session: &mut OmniSession<St>, ctx: &OmniCtx<D>) {
        if session.pending_form.take().is_some() {
            ctx.toast(ctx.t("omni.form.cancelled"));
            self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                .await;
            return;
        }
        if session.dialog.take().is_some() {
            ctx.reply(ctx.t("omni.dialog.cancelled"));
        }
    }

    fn validate_pending_field(
        &self,
        form_id: &str,
        field_id: &str,
        raw: Option<&str>,
        ctx: &OmniCtx,
    ) -> Result<(), String> {
        for dialog in self.dialogs.values() {
            if let Some(res) = dialog.validate_form_field(form_id, field_id, raw, ctx) {
                return res;
            }
        }
        if let Some(reg) = self.forms.get(form_id) {
            return (reg.validate_field)(field_id, raw, ctx);
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "handles Cancel, Skip, Select, and text steps for Telegram linear form runner"
    )]
    async fn try_handle_pending_form(
        &self,
        session: &mut OmniSession<St>,
        ctx: &OmniCtx<D>,
        event: &OmniEvent,
    ) -> bool {
        let untyped = ctx.untyped();
        let Some(mut pending) = session.pending_form.take() else {
            return false;
        };

        let Some(field) = pending.form.fields.get(pending.field_index).cloned() else {
            return false;
        };

        match event {
            OmniEvent::Action { action_id, .. } => {
                let Some(action) = parse_form_action(action_id) else {
                    session.pending_form = Some(pending);
                    ctx.toast(ctx.t("omni.dialog.stale"));
                    if let Some(screen) = session
                        .pending_form
                        .as_ref()
                        .and_then(|p| p.render_step_screen(&untyped))
                    {
                        ctx.screen(screen);
                    }
                    return true;
                };
                match action {
                    PendingFormAction::Cancel => {
                        ctx.toast(ctx.t("omni.form.cancelled"));
                        if session.dialog.is_some() {
                            self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                                .await;
                        } else {
                            ctx.reply(ctx.t("omni.form.cancelled"));
                        }
                        true
                    }
                    PendingFormAction::Skip(idx) => {
                        if idx != pending.field_index || field.required {
                            ctx.toast(ctx.t("omni.dialog.stale"));
                            if let Some(screen) = pending.render_step_screen(&untyped) {
                                ctx.screen(screen);
                            }
                            session.pending_form = Some(pending);
                            return true;
                        }
                        pending.step_error = None;
                        pending.field_index += 1;
                        self.advance_or_submit_pending_form(session, ctx, pending)
                            .await;
                        true
                    }
                    PendingFormAction::Select {
                        field_index,
                        option_index,
                    } => {
                        if field_index != pending.field_index {
                            ctx.toast(ctx.t("omni.dialog.stale"));
                            if let Some(screen) = pending.render_step_screen(&untyped) {
                                ctx.screen(screen);
                            }
                            session.pending_form = Some(pending);
                            return true;
                        }
                        let selected = match &field.kind {
                            OmniFormFieldKind::Select { options } => {
                                options.get(option_index).map(|o| o.value.clone())
                            }
                            OmniFormFieldKind::ShortText | OmniFormFieldKind::MultilineText => None,
                        };
                        let Some(val) = selected else {
                            ctx.toast(ctx.t("omni.dialog.stale"));
                            if let Some(screen) = pending.render_step_screen(&untyped) {
                                ctx.screen(screen);
                            }
                            session.pending_form = Some(pending);
                            return true;
                        };
                        if let Err(err) = self.validate_pending_field(
                            &pending.form.id,
                            &field.id,
                            Some(&val),
                            &untyped,
                        ) {
                            pending.step_error = Some(err);
                            if let Some(screen) = pending.render_step_screen(&untyped) {
                                ctx.screen(screen);
                            }
                            session.pending_form = Some(pending);
                            return true;
                        }
                        pending.values.insert(field.id, val);
                        pending.step_error = None;
                        pending.field_index += 1;
                        self.advance_or_submit_pending_form(session, ctx, pending)
                            .await;
                        true
                    }
                }
            }
            OmniEvent::Text { text } => {
                let normalized = match &field.kind {
                    OmniFormFieldKind::Select { options } => {
                        let trimmed = text.trim();
                        options
                            .iter()
                            .find(|o| {
                                o.value.eq_ignore_ascii_case(trimmed)
                                    || o.label.eq_ignore_ascii_case(trimmed)
                            })
                            .map_or_else(|| trimmed.to_owned(), |o| o.value.clone())
                    }
                    OmniFormFieldKind::ShortText | OmniFormFieldKind::MultilineText => text.clone(),
                };
                if let Err(err) = self.validate_pending_field(
                    &pending.form.id,
                    &field.id,
                    Some(&normalized),
                    &untyped,
                ) {
                    pending.step_error = Some(err);
                    if let Some(screen) = pending.render_step_screen(&untyped) {
                        ctx.screen(screen.send_new());
                    }
                    session.pending_form = Some(pending);
                    return true;
                }
                pending.values.insert(field.id, normalized);
                pending.step_error = None;
                pending.field_index += 1;
                self.advance_or_submit_pending_form(session, ctx, pending)
                    .await;
                true
            }
            OmniEvent::FormSubmit { .. }
            | OmniEvent::Command { .. }
            | OmniEvent::Media { .. }
            | OmniEvent::Reaction { .. }
            | OmniEvent::BgDialog(_) => {
                session.pending_form = Some(pending);
                false
            }
        }
    }

    async fn advance_or_submit_pending_form(
        &self,
        session: &mut OmniSession<St>,
        ctx: &OmniCtx<D>,
        pending: PendingFormState,
    ) {
        let untyped = ctx.untyped();
        if pending.field_index < pending.form.fields.len() {
            if let Some(screen) = pending.render_step_screen(&untyped) {
                ctx.screen(screen);
            }
            session.pending_form = Some(pending);
        } else {
            let form_id = pending.form.id;
            let values = pending.values;
            let origin = pending.origin;
            self.dispatch_form_submit(session, ctx, &form_id, values, Some(&origin))
                .await;
        }
    }

    async fn dispatch_form_submit(
        &self,
        session: &mut OmniSession<St>,
        ctx: &OmniCtx<D>,
        form_id: &str,
        values: BTreeMap<String, String>,
        origin: Option<&FormOrigin>,
    ) {
        let prefer_dialog = !matches!(origin, Some(FormOrigin::Bot));
        if prefer_dialog
            && let Some(active) = session.dialog.as_ref()
            && let Some(dialog) = self.dialogs.get(active.dialog_id.as_str())
        {
            match dialog
                .on_form(&active.step_wire, &mut session.state, ctx, form_id, &values)
                .await
            {
                DynFormOutcome::Nav(nav) => {
                    self.apply_nav(session, ctx, nav).await;
                    return;
                }
                DynFormOutcome::ValidationError(err) => {
                    ctx.alert(err);
                    self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                        .await;
                    return;
                }
                DynFormOutcome::Unhandled => {}
            }
        }

        if let Some(reg) = self.forms.get(form_id) {
            let current = take(&mut session.state);
            let (next_state, res) = (reg.handle)(current, ctx.clone(), values).await;
            session.state = next_state;
            match res {
                Ok(()) => {
                    self.apply_directives(session, ctx).await;
                }
                Err(err) => {
                    ctx.alert(err);
                }
            }
        }
    }

    async fn dispatch_dialog_action(
        &self,
        session: &mut OmniSession<St>,
        ctx: &OmniCtx<D>,
        action_id: &str,
    ) {
        if let Some(active) = session.dialog.as_ref()
            && let Some(dialog) = self.dialogs.get(active.dialog_id.as_str())
        {
            match dialog
                .on_action(
                    &active.step_wire,
                    &mut session.state,
                    ctx,
                    action_id,
                    active.revision,
                )
                .await
            {
                DynActionOutcome::Nav(nav) => {
                    self.apply_nav(session, ctx, nav).await;
                    return;
                }
                DynActionOutcome::StaleRevision => {
                    ctx.toast(ctx.t("omni.dialog.stale"));
                    self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                        .await;
                    return;
                }
                DynActionOutcome::Unhandled => {}
            }
        }

        if self.dialogs.values().any(|d| d.owns_action(action_id)) {
            ctx.toast(ctx.t("omni.dialog.stale"));
            self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                .await;
        }
    }

    async fn try_dialog_text(
        &self,
        session: &mut OmniSession<St>,
        ctx: &OmniCtx<D>,
        text: &str,
    ) -> Option<DynNav> {
        let active = session.dialog.as_ref()?;
        let dialog = self.dialogs.get(active.dialog_id.as_str())?;
        dialog
            .on_text(&active.step_wire, &mut session.state, ctx, text)
            .await
    }

    async fn apply_nav(&self, session: &mut OmniSession<St>, ctx: &OmniCtx<D>, nav: DynNav) {
        let untyped = ctx.untyped();
        match nav {
            DynNav::Goto(next_step) => {
                if let Some(active) = session.dialog.as_mut() {
                    let prev = replace(&mut active.step_wire, next_step);
                    active.history.push(prev);
                    active.revision = active.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                    .await;
            }
            DynNav::Replace(next_step) => {
                if let Some(active) = session.dialog.as_mut() {
                    active.step_wire = next_step;
                    active.revision = active.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                    .await;
            }
            DynNav::Back => {
                if let Some(active) = session.dialog.as_mut() {
                    if let Some(prev) = active.history.pop() {
                        active.step_wire = prev;
                    }
                    active.revision = active.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                    .await;
            }
            DynNav::Stay => {
                if let Some(active) = session.dialog.as_mut() {
                    active.revision = active.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                    .await;
            }
            DynNav::StayWithNotice(msg) => {
                ctx.toast(msg);
                if let Some(active) = session.dialog.as_mut() {
                    active.revision = active.revision.saturating_add(1);
                }
                self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                    .await;
            }
            DynNav::Form(form) => {
                let origin =
                    session
                        .dialog
                        .as_ref()
                        .map_or(FormOrigin::Bot, |d| FormOrigin::Dialog {
                            dialog_id: d.dialog_id.clone(),
                        });
                Self::emit_form(session, &untyped, form, origin);
            }
            DynNav::Done => {
                session.dialog = None;
            }
            DynNav::DoneWithText(text) => {
                session.dialog = None;
                ctx.reply_rich(text, ChannelOptions::new());
            }
        }
    }

    async fn apply_directives(&self, session: &mut OmniSession<St>, ctx: &OmniCtx<D>) {
        let untyped = ctx.untyped();
        let directives = ctx.take_directives();
        for dir in directives {
            match dir {
                BotDirective::OpenDialog {
                    dialog_id,
                    step_wire,
                } => {
                    if let Some(dialog) = self.dialogs.get(dialog_id.as_str()) {
                        let initial = dialog.initial_wire();
                        let mut dstate = DialogSessionState::start(dialog_id, step_wire.clone());
                        if step_wire != initial {
                            dstate.history.push(initial.to_owned());
                        }
                        session.dialog = Some(dstate);
                        self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                            .await;
                    }
                }
                BotDirective::RefreshDialog => {
                    if let Some(active) = session.dialog.as_mut() {
                        active.revision = active.revision.saturating_add(1);
                    }
                    self.render_active_dialog(session, ctx, BgUpdateMode::EditInPlace)
                        .await;
                }
                BotDirective::CloseDialog => {
                    session.dialog = None;
                }
                BotDirective::OpenForm(form) => {
                    Self::emit_form(session, &untyped, form, FormOrigin::Bot);
                }
            }
        }
    }

    fn emit_form(session: &mut OmniSession<St>, ctx: &OmniCtx, form: OmniForm, origin: FormOrigin) {
        let caps = ChannelCapabilities::for_channel(&ctx.channel());
        if caps.forms == FormCapability::LinearTextPrompts {
            let pending = PendingFormState::start(form, origin);
            if let Some(screen) = pending.render_step_screen(ctx) {
                ctx.screen(screen);
            }
            session.pending_form = Some(pending);
        } else {
            ctx.form(form);
        }
    }

    async fn render_active_dialog(
        &self,
        session: &OmniSession<St>,
        ctx: &OmniCtx<D>,
        mode: BgUpdateMode,
    ) {
        let Some(active) = session.dialog.as_ref() else {
            return;
        };
        let Some(dialog) = self.dialogs.get(active.dialog_id.as_str()) else {
            return;
        };
        if let Some(mut screen) = dialog
            .render(
                &active.step_wire,
                &session.state,
                ctx,
                active.revision,
                !active.history.is_empty(),
            )
            .await
        {
            if matches!(mode, BgUpdateMode::Resend) {
                screen = screen.send_new();
            }
            ctx.screen(screen);
        }
    }

    fn finalize_turn(session: &mut OmniSession<St>, ctx: &OmniCtx) {
        if let Some(loc) = ctx.take_locale_override() {
            session.locale = Some(loc);
        }

        let caps = ChannelCapabilities::for_channel(&ctx.channel());
        if caps.forms == FormCapability::LinearTextPrompts {
            let replies = ctx.take_replies();
            let mut rewritten = Vec::with_capacity(replies.len());
            for reply in replies {
                if let OmniReply::Form(form) = reply {
                    let origin =
                        session
                            .dialog
                            .as_ref()
                            .map_or(FormOrigin::Bot, |d| FormOrigin::Dialog {
                                dialog_id: d.dialog_id.clone(),
                            });
                    let pending = PendingFormState::start(form, origin);
                    if let Some(screen) = pending.render_step_screen(ctx) {
                        rewritten.push(OmniReply::Screen(screen));
                    }
                    session.pending_form = Some(pending);
                } else {
                    rewritten.push(reply);
                }
            }
            ctx.set_replies(rewritten);
        }
    }
}

impl<St, C, D> OmniActor for OmniBot<St, C, D>
where
    St: Default + Clone + Serialize + DeserializeOwned + Send + Sync + 'static,
    C: OmniCommand + Send + 'static,
    D: Send + Sync + 'static,
{
    type State = OmniSession<St>;
    type Deps = D;

    fn deps(&self) -> Arc<Self::Deps> {
        Arc::clone(&self.deps)
    }

    fn saved_locale(state: &Self::State) -> Option<&str> {
        state.locale.as_deref()
    }

    async fn handle(&self, state: &mut Self::State, ctx: &OmniCtx<Self::Deps>, event: OmniEvent) {
        let resolved = ctx
            .i18n()
            .resolve_locale(state.locale.as_deref(), ctx.peer().locale.as_deref());
        ctx.set_resolved_locale_without_override(resolved);
        self.handle_async(state, ctx, event).await;
    }
}
