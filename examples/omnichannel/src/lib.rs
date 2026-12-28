//! Shared `SupportDesk` omni-channel actor hosted simultaneously on Telegram, Discord, and Web
//! over a single SQLite store with cross-channel `/link <code>` session handoff.

use std::future::{Future, ready};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use relega_discord::InteractionEnvelope;
use relega_omni::runtime::{
    discord_event_from_interaction, telegram_event_from_update, web_event_from_json,
};
use relega_omni::{
    ChannelOptions, OmniActor, OmniChannel, OmniCommands, OmniCtx, OmniEvent, OmniForm, OmniReply,
    OmniRichText, OmniRuntime, OmniTurnResult, omni_dialog,
};
use relega_storage::KeyValueStore;
use relega_telegram_types::model::Update;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Shared commands automatically registered across Telegram, Discord, and Web.
#[derive(Debug, PartialEq, Eq, OmniCommands)]
pub enum DeskCommand {
    /// Open a new support ticket shared across all linked channels
    Open {
        /// Short ticket subject
        subject: String,
    },
    /// Show the active ticket dashboard
    Status,
    /// Open the resolution notes form
    Resolve,
}

omni_dialog! {
    pub TicketWizard {
        id: "tkt",
        step Open {
            title: "Active Support Ticket",
            action Escalate("esc", "Escalate P1"),
            action Close("cls", "Mark Resolved"),
        },
        step Resolved {
            title: "Ticket Resolved",
        }
    }
}

/// Durable ticket state persisted in SQLite and shared across linked Telegram, Discord, and Web peers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketState {
    /// Active ticket subject.
    pub subject: Option<String>,
    /// Priority label (`"normal"` or `"P1"`).
    pub priority: String,
    /// Whether the ticket is resolved.
    pub resolved: bool,
    /// Optional resolution note submitted via Discord Modals V2 or Web form.
    pub resolution_note: Option<String>,
    /// Monotonic UI revision for `@<rev>` stale-button fencing.
    pub revision: u64,
    /// History of channels that interacted with this ticket.
    pub channels_seen: Vec<OmniChannel>,
}

/// Shared omni-channel actor implementing the support desk workflow once for every platform.
#[derive(Clone, Copy, Debug, Default)]
pub struct SupportDeskActor;

impl SupportDeskActor {
    fn handle_sync(state: &mut TicketState, ctx: &OmniCtx, event: OmniEvent) {
        if !state.channels_seen.contains(&ctx.channel()) {
            state.channels_seen.push(ctx.channel());
        }
        if let Some(Ok(cmd)) = event.parse_command::<DeskCommand>() {
            Self::handle_command(state, ctx, cmd);
            return;
        }
        if let OmniEvent::Action { action_id, .. } = &event
            && let Some((action, rev)) = TicketWizardAction::decode_fenced(action_id)
        {
            Self::handle_action(state, ctx, action, rev);
            return;
        }
        if let OmniEvent::FormSubmit { form_id, values } = event
            && form_id == "resolve_form"
        {
            state.resolved = true;
            state.resolution_note = values.get("note").cloned();
            state.revision += 1;
            let note = state.resolution_note.as_deref().unwrap_or("");
            ctx.screen(TicketWizard::render_screen(
                TicketWizardStep::Resolved,
                &format!("Resolved: {note}"),
                state.revision,
            ));
        }
    }

    fn handle_command(state: &mut TicketState, ctx: &OmniCtx, cmd: DeskCommand) {
        match cmd {
            DeskCommand::Open { subject } => {
                state.subject = Some(subject.clone());
                state.priority = String::from("normal");
                state.resolved = false;
                state.resolution_note = None;
                state.revision += 1;
                let screen = TicketWizard::render_screen(
                    TicketWizardStep::Open,
                    &format!("Subject: {subject} | Priority: {}", state.priority),
                    state.revision,
                )
                .with_options(
                    ChannelOptions::new()
                        .with_telegram(|t| t.disable_notification = true)
                        .with_discord(|d| {
                            d.ephemeral = false;
                            d.accent_color = Some(0x58_65F2);
                        })
                        .with_web(|w| w.event_tag = Some(String::from("ticket.opened"))),
                );
                ctx.screen(screen);
            }
            DeskCommand::Status => {
                let subj = state.subject.as_deref().unwrap_or("(none)");
                let prio = if state.priority.is_empty() {
                    "none"
                } else {
                    &state.priority
                };
                ctx.reply_rich(
                    OmniRichText::new()
                        .push_bold("Ticket: ")
                        .push_plain(subj)
                        .push_plain(" | priority=")
                        .push_code(prio)
                        .push_plain(format!(" | resolved={}", state.resolved)),
                    ChannelOptions::new().with_discord(|d| d.ephemeral = true),
                );
            }
            DeskCommand::Resolve => {
                ctx.form(OmniForm::new("resolve_form", "Resolve Ticket").field(
                    "note",
                    "Resolution summary",
                    true,
                    true,
                ));
            }
        }
    }

    fn handle_action(state: &mut TicketState, ctx: &OmniCtx, action: TicketWizardAction, rev: u64) {
        if rev != state.revision {
            ctx.reply("Ignored stale button from an older screen revision.");
            return;
        }
        match action {
            TicketWizardAction::OpenEscalate => {
                state.priority = String::from("P1");
                state.revision += 1;
                let subj = state.subject.as_deref().unwrap_or("(none)");
                ctx.screen(
                    TicketWizard::render_screen(
                        TicketWizardStep::Open,
                        &format!("ESCALATED P1: {subj}"),
                        state.revision,
                    )
                    .with_options(
                        ChannelOptions::new().with_discord(|d| d.accent_color = Some(0xED_4245)),
                    ),
                );
            }
            TicketWizardAction::OpenClose => {
                state.resolved = true;
                state.revision += 1;
                ctx.screen(TicketWizard::render_screen(
                    TicketWizardStep::Resolved,
                    "Ticket closed via interactive button.",
                    state.revision,
                ));
            }
        }
    }
}

impl OmniActor for SupportDeskActor {
    type State = TicketState;

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        Self::handle_sync(state, ctx, event);
        ready(())
    }
}

/// Dispatch a Telegram [`Update`] into the shared [`OmniRuntime`], returning rendered HTML/keyboard payloads.
pub async fn dispatch_telegram_update<S: KeyValueStore + Clone>(
    runtime: &OmniRuntime<SupportDeskActor, S>,
    update: &Update,
) -> Option<OmniTurnResult<TicketState>> {
    let (peer, event, raw) = telegram_event_from_update(update)?;
    runtime.dispatch(peer, event, Some(raw)).await.ok()
}

/// Dispatch a Discord [`InteractionEnvelope`] into the shared [`OmniRuntime`], returning rendered V2/modal payloads.
pub async fn dispatch_discord_interaction<S: KeyValueStore + Clone>(
    runtime: &OmniRuntime<SupportDeskActor, S>,
    env: &InteractionEnvelope,
) -> Option<OmniTurnResult<TicketState>> {
    let (peer, event, raw) = discord_event_from_interaction(env)?;
    runtime.dispatch(peer, event, Some(raw)).await.ok()
}

/// Build an Axum Web router exposing `POST /web/{room_id}/{user_id}` and `GET /healthz` over the
/// SAME shared [`OmniRuntime`] used by Telegram and Discord.
pub fn web_router<S: KeyValueStore + Clone + 'static>(
    runtime: Arc<OmniRuntime<SupportDeskActor, S>>,
) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/web/{room_id}/{user_id}", post(handle_web_post::<S>))
        .with_state(runtime)
}

async fn handle_web_post<S: KeyValueStore + Clone + 'static>(
    State(runtime): State<Arc<OmniRuntime<SupportDeskActor, S>>>,
    Path((room_id, user_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let Some((peer, event, raw)) = web_event_from_json(&room_id, &user_id, &body) else {
        return Json(json!({ "ok": false, "error": "invalid web event payload" }));
    };
    match runtime.dispatch(peer, event, Some(raw)).await {
        Ok(res) => {
            let replies: Vec<Value> = res.replies.iter().map(OmniReply::to_web_json).collect();
            Json(json!({
                "ok": true,
                "key": res.key.to_string(),
                "state": res.state,
                "replies": replies,
            }))
        }
        Err(err) => Json(json!({ "ok": false, "error": err.to_string() })),
    }
}
