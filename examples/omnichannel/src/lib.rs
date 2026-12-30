//! One bilingual `SupportDesk` bot described once with `#[derive(OmniCommands)]`,
//! `#[derive(OmniForm)]`, `omni_dialog!`, `OmniBot`, and `relega-i18n`, then hosted
//! simultaneously on **Telegram**, **Discord**, and **Web** over a single SQLite store.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use axum::Router;
use relega_discord::InteractionEnvelope;
use relega_i18n::Catalog;
use relega_omni::runners::web::{OmniWebConfig, omni_web_router};
use relega_omni::runtime::{
    discord_event_from_interaction, telegram_event_from_update, web_event_from_json,
};
use relega_omni::{
    ChannelOptions, OmniBot, OmniButtonStyle, OmniChannel, OmniCommands, OmniCtx, OmniForm,
    OmniNav, OmniRichText, OmniRuntime, OmniSession, OmniTurnResult, omni_dialog,
};
use relega_storage::KeyValueStore;
use relega_telegram_types::model::Update;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const EN_TOML: &str = include_str!("../locales/en.toml");
const RU_TOML: &str = include_str!("../locales/ru.toml");

/// Embedded single-page Web UI served at `GET /`.
pub const INDEX_HTML: &str = include_str!("../index.html");

/// Concrete bot type for the shared Support Desk application.
pub type SupportDeskBot = OmniBot<DeskState, DeskCommand>;

/// Persisted session type managed by [`OmniRuntime`] for [`SupportDeskBot`].
pub type SupportDeskSession = OmniSession<DeskState>;

/// Build the embedded RU/EN [`Catalog`] from `locales/en.toml` and `locales/ru.toml`.
#[must_use]
pub fn desk_catalog() -> Catalog {
    let mut catalog = Catalog::new("en");
    catalog
        .add_toml("en", EN_TOML)
        .expect("embedded en.toml must be valid");
    catalog
        .add_toml("ru", RU_TOML)
        .expect("embedded ru.toml must be valid");
    catalog
}

/// Ticket priority shared across forms, screens, and Discord accent colors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TicketPriority {
    /// Low urgency.
    Low,
    /// Standard priority.
    #[default]
    Normal,
    /// High priority.
    High,
    /// Escalated P1 incident.
    P1,
}

impl TicketPriority {
    /// Translation key inside `locales/*.toml`.
    #[must_use]
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::Low => "priority.low",
            Self::Normal => "priority.normal",
            Self::High => "priority.high",
            Self::P1 => "priority.p1",
        }
    }

    /// Discord Components V2 container accent color (`0xRRGGBB`).
    #[must_use]
    pub const fn accent_color(self) -> u32 {
        match self {
            Self::Low => 0x57_F287,
            Self::Normal => 0x58_65F2,
            Self::High => 0xFE_E75C,
            Self::P1 => 0xED_4245,
        }
    }
}

impl fmt::Display for TicketPriority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::P1 => "p1",
        };
        f.write_str(label)
    }
}

impl FromStr for TicketPriority {
    type Err = ();

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Ok(Self::Low),
            "normal" => Ok(Self::Normal),
            "high" => Ok(Self::High),
            "p1" => Ok(Self::P1),
            _ => Err(()),
        }
    }
}

/// One comment attached to a support ticket from Telegram, Discord, or Web.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketComment {
    /// Originating platform.
    pub channel: OmniChannel,
    /// Author display name or platform ID.
    pub author: String,
    /// Comment text.
    pub body: String,
}

/// One support ticket persisted in SQLite and shared across linked channels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ticket {
    /// Monotonic per-account ticket number (`1`, `2`, ...).
    pub id: u64,
    /// Short ticket subject.
    pub subject: String,
    /// Current priority.
    pub priority: TicketPriority,
    /// Optional detailed description.
    pub details: Option<String>,
    /// Whether the ticket is resolved.
    pub resolved: bool,
    /// Resolution summary once closed.
    pub resolution_note: Option<String>,
    /// Chronological comments timeline.
    #[serde(default)]
    pub comments: Vec<TicketComment>,
    /// Channels that touched this ticket.
    #[serde(default)]
    pub channels_seen: Vec<OmniChannel>,
}

impl Ticket {
    fn record_channel(&mut self, channel: OmniChannel) {
        if !self.channels_seen.contains(&channel) {
            self.channels_seen.push(channel);
        }
    }
}

/// Durable Support Desk state persisted per account across Telegram, Discord, and Web.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeskState {
    /// Next ticket ID to allocate.
    pub next_id: u64,
    /// All tickets owned by this session / linked account.
    #[serde(default)]
    pub tickets: Vec<Ticket>,
    /// Currently inspected ticket ID inside [`TicketDesk`].
    #[serde(default)]
    pub selected: Option<u64>,
    /// Distinct channels observed across this account.
    #[serde(default)]
    pub channels_seen: Vec<OmniChannel>,
}

impl DeskState {
    fn touch_channel(&mut self, channel: OmniChannel) {
        if !self.channels_seen.contains(&channel) {
            self.channels_seen.push(channel);
        }
    }

    /// Create a new ticket and select it.
    pub fn create_ticket(
        &mut self,
        subject: String,
        priority: TicketPriority,
        details: Option<String>,
        channel: OmniChannel,
    ) -> u64 {
        self.touch_channel(channel.clone());
        self.next_id = self.next_id.saturating_add(1);
        let id = self.next_id;
        self.tickets.push(Ticket {
            id,
            subject,
            priority,
            details,
            resolved: false,
            resolution_note: None,
            comments: Vec::new(),
            channels_seen: vec![channel],
        });
        self.selected = Some(id);
        id
    }

    /// Borrow the currently selected ticket, if it exists.
    #[must_use]
    pub fn selected_ticket(&self) -> Option<&Ticket> {
        let id = self.selected?;
        self.tickets.iter().find(|t| t.id == id)
    }

    /// Mutably borrow the currently selected ticket, if it exists.
    pub fn selected_ticket_mut(&mut self) -> Option<&mut Ticket> {
        let id = self.selected?;
        self.tickets.iter_mut().find(|t| t.id == id)
    }

    /// Count `(open, resolved)` tickets.
    #[must_use]
    pub fn counts(&self) -> (usize, usize) {
        let resolved = self.tickets.iter().filter(|t| t.resolved).count();
        (self.tickets.len().saturating_sub(resolved), resolved)
    }
}

/// Shared commands automatically synced to Telegram (`setMyCommands` with RU/EN locales),
/// Discord (`sync_commands` with `description_localizations`), and Web (`/api/meta`).
#[derive(Debug, PartialEq, Eq, OmniCommands)]
pub enum DeskCommand {
    /// Open the shared Support Desk workspace
    #[omni(desc_key = "cmd.start")]
    Start,
    /// Create a new support ticket via interactive form
    #[omni(desc_key = "cmd.new")]
    New,
    /// Quick-create a ticket with a multi-word subject
    #[omni(desc_key = "cmd.open")]
    Open {
        /// Short ticket subject
        subject: String,
    },
    /// Browse all tickets across linked channels
    #[omni(desc_key = "cmd.list")]
    List,
    /// Show compact ticket desk summary
    #[omni(desc_key = "cmd.status")]
    Status,
    /// Switch UI language (en / ru)
    #[omni(desc_key = "cmd.lang")]
    Lang {
        /// Optional target locale (`en` or `ru`)
        locale: Option<String>,
    },
    /// Cancel the active form or close the dialog
    #[omni(desc_key = "cmd.cancel")]
    Cancel,
}

fn valid_subject(s: &str) -> bool {
    s.trim().chars().count() >= 3
}

fn non_empty_text(s: &str) -> bool {
    !s.trim().is_empty()
}

/// Typed form to create a ticket:
/// - Discord: native Modals V2 (`TextInput` + `StringSelect` + optional paragraph `TextInput`)
/// - Web: interactive modal (`<input>`, `<select>`, `<textarea>`)
/// - Telegram: automatic 3-step prompt with inline priority buttons, Skip, and Cancel
#[derive(Clone, Debug, PartialEq, Eq, OmniForm)]
#[omni_form(
    id = "create_ticket",
    title = "New Support Ticket",
    title_key = "form.create.title"
)]
pub struct CreateTicketForm {
    /// Short ticket subject.
    #[field(
        label = "Subject",
        label_key = "form.create.subject",
        placeholder = "e.g. VPN gateway timeout in eu-west",
        placeholder_key = "form.create.subject_ph",
        validate = valid_subject,
        err_key = "form.err.subject"
    )]
    pub subject: String,
    /// Initial priority chosen via portable `Select`.
    #[field(
        label = "Priority",
        label_key = "form.create.priority",
        select_keys = [
            ("low", "priority.low"),
            ("normal", "priority.normal"),
            ("high", "priority.high"),
        ]
    )]
    pub priority: TicketPriority,
    /// Optional detailed description.
    #[field(
        label = "Details",
        label_key = "form.create.details",
        placeholder = "Steps to reproduce or impact",
        placeholder_key = "form.create.details_ph",
        multiline
    )]
    pub details: Option<String>,
}

/// Typed form for appending a comment to the active ticket.
#[derive(Clone, Debug, PartialEq, Eq, OmniForm)]
#[omni_form(
    id = "comment_form",
    title = "Add Comment",
    title_key = "form.comment.title"
)]
pub struct CommentForm {
    /// Comment body.
    #[field(
        label = "Comment",
        label_key = "form.comment.body",
        placeholder_key = "form.comment.body_ph",
        multiline,
        validate = non_empty_text,
        err_key = "form.err.comment"
    )]
    pub body: String,
}

/// Typed form for closing the active ticket with a resolution summary.
#[derive(Clone, Debug, PartialEq, Eq, OmniForm)]
#[omni_form(
    id = "resolve_form",
    title = "Resolve Ticket",
    title_key = "form.resolve.title"
)]
pub struct ResolveForm {
    /// Resolution summary note.
    #[field(
        label = "Resolution Summary",
        label_key = "form.resolve.note",
        placeholder_key = "form.resolve.note_ph",
        multiline,
        validate = non_empty_text,
        err_key = "form.err.note"
    )]
    pub note: String,
}

fn author_label(ctx: &OmniCtx) -> String {
    ctx.peer()
        .display_name
        .clone()
        .unwrap_or_else(|| ctx.peer().user.canonical_id())
}

fn format_channels(channels: &[OmniChannel]) -> String {
    if channels.is_empty() {
        return String::from("-");
    }
    channels
        .iter()
        .map(OmniChannel::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_ticket_body(ticket: &Ticket, ctx: &OmniCtx) -> OmniRichText {
    let status_key = if ticket.resolved {
        "status.resolved"
    } else {
        "status.open"
    };
    let mut body = OmniRichText::new()
        .push_bold(ctx.t("desk.lbl_subject"))
        .push_plain(&ticket.subject)
        .push_newline()
        .push_bold(ctx.t("desk.lbl_status"))
        .push_code(ctx.t(status_key))
        .push_plain("  ·  ")
        .push_bold(ctx.t("desk.lbl_priority"))
        .push_code(ctx.t(ticket.priority.i18n_key()))
        .push_newline()
        .push_bold(ctx.t("desk.lbl_channels"))
        .push_code(format_channels(&ticket.channels_seen));

    if let Some(details) = &ticket.details {
        body = body
            .push_newline()
            .push_newline()
            .push_bold(ctx.t("desk.lbl_details"))
            .push_plain(details);
    }

    if let Some(note) = &ticket.resolution_note {
        body = body
            .push_newline()
            .push_newline()
            .push_bold(ctx.t("desk.lbl_resolution"))
            .push_plain(note);
    }

    let count_str = ticket.comments.len().to_string();
    body = body
        .push_newline()
        .push_newline()
        .push_bold(ctx.t_args("desk.lbl_comments", &[("count", &count_str)]));
    if ticket.comments.is_empty() {
        body = body.push_newline().push_italic(ctx.t("desk.no_comments"));
    } else {
        for c in ticket.comments.iter().rev().take(5).rev() {
            body = body
                .push_newline()
                .push_code(c.channel.as_str())
                .push_plain(format!(" {}: {}", c.author, c.body));
        }
    }
    body
}

fn toggle_locale(current: &str) -> &'static str {
    if current.to_ascii_lowercase().starts_with("ru") {
        "en"
    } else {
        "ru"
    }
}

omni_dialog! {
    /// Unified multi-channel Support Desk state-machine dialog running on Telegram, Discord, and Web.
    pub TicketDesk for DeskState {
        id: "desk",
        initial: List,

        window List("list") {
            view: |state, ctx, ui| {
                let (open_n, resolved_n) = state.counts();
                let open_s = open_n.to_string();
                let resolved_s = resolved_n.to_string();
                ui.title(ctx.t("desk.list_title"));

                let mut body = OmniRichText::new()
                    .push_bold(ctx.t_args(
                        "desk.list_summary",
                        &[("open", &open_s), ("resolved", &resolved_s)],
                    ))
                    .push_newline()
                    .push_newline();

                if state.tickets.is_empty() {
                    body = body.push_italic(ctx.t("desk.list_empty"));
                } else {
                    body = body.push_plain(ctx.t("desk.list_hint"));
                    for ticket in state.tickets.iter().rev().take(6) {
                        let status_tag = if ticket.resolved { "✓" } else { "●" };
                        let prio = ctx.t(ticket.priority.i18n_key());
                        body = body
                            .push_newline()
                            .push_code(format!("#{}", ticket.id))
                            .push_plain(format!(" {status_tag} {} [{prio}]", ticket.subject));
                    }
                }

                ui.body(body);

                // Dynamic buttons for the most recent tickets (up to 6, 2 per row -> fits Discord & TG limits)
                let recent: Vec<&Ticket> = state.tickets.iter().rev().take(6).collect();
                for pair in recent.chunks(2) {
                    let row = pair
                        .iter()
                        .map(|t| {
                            let mark = if t.resolved { "✓" } else { "•" };
                            let short = truncate_label(&t.subject, 24);
                            let style = if t.priority == TicketPriority::P1 && !t.resolved {
                                OmniButtonStyle::Danger
                            } else if t.resolved {
                                OmniButtonStyle::Secondary
                            } else {
                                OmniButtonStyle::Primary
                            };
                            ui.styled_action(
                                style,
                                TicketDeskAction::ListOpen(t.id),
                                format!("{mark} #{}: {short}", t.id),
                            )
                        })
                        .collect();
                    ui.row(row);
                }

                ui.buttons(|row| {
                    row.styled(
                        OmniButtonStyle::Success,
                        TicketDeskAction::ListNew,
                        ctx.t("desk.btn.new_ticket"),
                    )
                    .styled(
                        OmniButtonStyle::Secondary,
                        TicketDeskAction::ListLang,
                        ctx.t("desk.btn.switch_lang"),
                    );
                });

                ui.options(
                    ChannelOptions::new()
                        .with_telegram(|t| t.disable_notification = true)
                        .with_discord(|d| d.accent_color = Some(0x58_65F2))
                        .with_web(|w| w.event_tag = Some(String::from("desk.list"))),
                );
            };
            on action New("new") => |_state, ctx| {
                OmniNav::form::<CreateTicketForm>(ctx)
            };
            on action Open("open", id: u64) => |state, ctx, id| {
                state.touch_channel(ctx.channel());
                state.selected = Some(id);
                if let Some(t) = state.selected_ticket_mut() {
                    t.record_channel(ctx.channel());
                    if t.resolved {
                        OmniNav::goto(TicketDeskStep::Resolved)
                    } else {
                        OmniNav::goto(TicketDeskStep::Detail)
                    }
                } else {
                    OmniNav::stay_with_notice(ctx.t("desk.missing_ticket"))
                }
            };
            on action Lang("lang") => |_state, ctx| {
                let next = toggle_locale(&ctx.locale());
                ctx.set_locale(next);
                OmniNav::stay_with_notice(ctx.t("desk.toast.lang_switched"))
            };
            on form CreateTicketForm => |state, ctx, form| {
                let id = state.create_ticket(
                    form.subject,
                    form.priority,
                    form.details,
                    ctx.channel(),
                );
                let id_s = id.to_string();
                ctx.toast(ctx.t_args("desk.toast.created", &[("id", &id_s)]));
                OmniNav::goto(TicketDeskStep::Detail)
            };
        }

        window Detail("detail") {
            back: "desk.btn.back_list";
            view: |state, ctx, ui| {
                let Some(ticket) = state.selected_ticket() else {
                    ui.title(ctx.t("desk.list_title"))
                        .text(ctx.t("desk.missing_ticket"));
                    return;
                };
                let id_s = ticket.id.to_string();
                ui.title(ctx.t_args("desk.detail_title", &[("id", &id_s)]))
                    .body(render_ticket_body(ticket, ctx))
                    .buttons(|row| {
                        row.styled(
                            OmniButtonStyle::Danger,
                            TicketDeskAction::DetailEscalate,
                            ctx.t("desk.btn.escalate"),
                        )
                        .primary(
                            TicketDeskAction::DetailComment,
                            ctx.t("desk.btn.comment"),
                        )
                        .styled(
                            OmniButtonStyle::Success,
                            TicketDeskAction::DetailResolve,
                            ctx.t("desk.btn.resolve"),
                        );
                    })
                    .options(
                        ChannelOptions::new()
                            .with_telegram(|t| t.disable_notification = true)
                            .with_discord(|d| d.accent_color = Some(ticket.priority.accent_color()))
                            .with_web(|w| w.event_tag = Some(String::from("desk.detail"))),
                    );
            };
            on action Escalate("esc") => |state, ctx| {
                state.touch_channel(ctx.channel());
                if let Some(ticket) = state.selected_ticket_mut() {
                    ticket.priority = TicketPriority::P1;
                    ticket.record_channel(ctx.channel());
                    let id_s = ticket.id.to_string();
                    OmniNav::stay_with_notice(ctx.t_args("desk.toast.escalated", &[("id", &id_s)]))
                } else {
                    OmniNav::replace(TicketDeskStep::List)
                }
            };
            on action Comment("cmt") => |_state, ctx| {
                OmniNav::form::<CommentForm>(ctx)
            };
            on action Resolve("res") => |_state, ctx| {
                OmniNav::form::<ResolveForm>(ctx)
            };
            on form CommentForm => |state, ctx, form| {
                state.touch_channel(ctx.channel());
                let author = author_label(ctx);
                if let Some(ticket) = state.selected_ticket_mut() {
                    ticket.record_channel(ctx.channel());
                    ticket.comments.push(TicketComment {
                        channel: ctx.channel(),
                        author,
                        body: form.body,
                    });
                    let id_s = ticket.id.to_string();
                    OmniNav::stay_with_notice(
                        ctx.t_args("desk.toast.comment_added", &[("id", &id_s)]),
                    )
                } else {
                    OmniNav::replace(TicketDeskStep::List)
                }
            };
            on form ResolveForm => |state, ctx, form| {
                state.touch_channel(ctx.channel());
                if let Some(ticket) = state.selected_ticket_mut() {
                    ticket.resolved = true;
                    ticket.resolution_note = Some(form.note);
                    ticket.record_channel(ctx.channel());
                    let id_s = ticket.id.to_string();
                    ctx.toast(ctx.t_args("desk.toast.resolved", &[("id", &id_s)]));
                    OmniNav::replace(TicketDeskStep::Resolved)
                } else {
                    OmniNav::replace(TicketDeskStep::List)
                }
            };
            on text => |state, ctx, text| {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    return OmniNav::stay();
                }
                state.touch_channel(ctx.channel());
                let author = author_label(ctx);
                if let Some(ticket) = state.selected_ticket_mut() {
                    ticket.record_channel(ctx.channel());
                    ticket.comments.push(TicketComment {
                        channel: ctx.channel(),
                        author,
                        body: trimmed.to_owned(),
                    });
                    let id_s = ticket.id.to_string();
                    OmniNav::stay_with_notice(
                        ctx.t_args("desk.toast.comment_added", &[("id", &id_s)]),
                    )
                } else {
                    OmniNav::replace(TicketDeskStep::List)
                }
            };
        }

        window Resolved("done") {
            back: "desk.btn.back_list";
            view: |state, ctx, ui| {
                let Some(ticket) = state.selected_ticket() else {
                    ui.title(ctx.t("desk.list_title"))
                        .text(ctx.t("desk.missing_ticket"));
                    return;
                };
                let id_s = ticket.id.to_string();
                ui.title(ctx.t_args("desk.resolved_title", &[("id", &id_s)]))
                    .body(render_ticket_body(ticket, ctx))
                    .buttons(|row| {
                        row.primary(
                            TicketDeskAction::ResolvedReopen,
                            ctx.t("desk.btn.reopen"),
                        );
                    })
                    .options(
                        ChannelOptions::new()
                            .with_discord(|d| d.accent_color = Some(0x57_F287))
                            .with_web(|w| w.event_tag = Some(String::from("desk.resolved"))),
                    );
            };
            on action Reopen("reopen") => |state, ctx| {
                state.touch_channel(ctx.channel());
                if let Some(ticket) = state.selected_ticket_mut() {
                    ticket.resolved = false;
                    ticket.record_channel(ctx.channel());
                    let id_s = ticket.id.to_string();
                    ctx.toast(ctx.t_args("desk.toast.reopened", &[("id", &id_s)]));
                    OmniNav::replace(TicketDeskStep::Detail)
                } else {
                    OmniNav::replace(TicketDeskStep::List)
                }
            };
        }
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Assemble the single [`SupportDeskBot`] definition reused verbatim across Telegram, Discord, and Web.
#[must_use]
pub fn build_support_desk_bot() -> SupportDeskBot {
    OmniBot::new()
        .dialog(TicketDesk)
        .on_form_sync::<CreateTicketForm>(|state, ctx, form| {
            let id = state.create_ticket(form.subject, form.priority, form.details, ctx.channel());
            let id_s = id.to_string();
            ctx.toast(ctx.t_args("desk.toast.created", &[("id", &id_s)]));
            ctx.open_dialog_at::<TicketDesk>(TicketDeskStep::Detail);
        })
        .on_command_sync(|state, ctx, cmd| {
            state.touch_channel(ctx.channel());
            match cmd {
                DeskCommand::Start | DeskCommand::List => {
                    ctx.open_dialog::<TicketDesk>();
                }
                DeskCommand::New => {
                    ctx.open_form::<CreateTicketForm>();
                }
                DeskCommand::Open { subject } => {
                    let id =
                        state.create_ticket(subject, TicketPriority::Normal, None, ctx.channel());
                    let id_s = id.to_string();
                    ctx.toast(ctx.t_args("desk.toast.created", &[("id", &id_s)]));
                    ctx.open_dialog_at::<TicketDesk>(TicketDeskStep::Detail);
                }
                DeskCommand::Status => {
                    let (open, resolved) = state.counts();
                    let total_s = state.tickets.len().to_string();
                    let open_s = open.to_string();
                    let resolved_s = resolved.to_string();
                    let ch_s = format_channels(&state.channels_seen);
                    ctx.reply_rich(
                        OmniRichText::plain(ctx.t_args(
                            "desk.status_summary",
                            &[
                                ("total", &total_s),
                                ("open", &open_s),
                                ("resolved", &resolved_s),
                                ("channels", &ch_s),
                            ],
                        )),
                        ChannelOptions::new().with_discord(|d| d.ephemeral = true),
                    );
                }
                DeskCommand::Lang { locale } => {
                    let next = match locale.as_deref().map(str::trim) {
                        Some(raw) if raw.to_ascii_lowercase().starts_with("ru") => "ru",
                        Some(raw) if raw.to_ascii_lowercase().starts_with("en") => "en",
                        _ => toggle_locale(&ctx.locale()),
                    };
                    ctx.set_locale(next);
                    ctx.toast(ctx.t("desk.toast.lang_switched"));
                    ctx.refresh_dialog();
                }
                DeskCommand::Cancel => {
                    ctx.close_dialog();
                    ctx.reply(ctx.t("omni.dialog.cancelled"));
                }
            }
        })
        .on_text_sync(|_state, ctx, _text| {
            ctx.reply(ctx.t("desk.fallback_hint"));
        })
}

/// Build an [`OmniRuntime`] hosting [`SupportDeskBot`] with the embedded RU/EN [`Catalog`].
#[must_use]
pub fn build_support_desk_runtime<S: KeyValueStore + Clone>(
    store: S,
) -> OmniRuntime<SupportDeskBot, S> {
    OmniRuntime::new(build_support_desk_bot(), store).with_catalog(desk_catalog())
}

/// Dispatch a Telegram [`Update`] into the shared [`OmniRuntime`] (used by tests & custom bridges).
pub async fn dispatch_telegram_update<S: KeyValueStore + Clone>(
    runtime: &OmniRuntime<SupportDeskBot, S>,
    update: &Update,
) -> Option<OmniTurnResult<SupportDeskSession>> {
    let (peer, event, raw) = telegram_event_from_update(update)?;
    runtime.dispatch(peer, event, Some(raw)).await.ok()
}

/// Dispatch a Discord [`InteractionEnvelope`] into the shared [`OmniRuntime`].
pub async fn dispatch_discord_interaction<S: KeyValueStore + Clone>(
    runtime: &OmniRuntime<SupportDeskBot, S>,
    env: &InteractionEnvelope,
) -> Option<OmniTurnResult<SupportDeskSession>> {
    let (peer, event, raw) = discord_event_from_interaction(env)?;
    runtime.dispatch(peer, event, Some(raw)).await.ok()
}

/// Dispatch a Web JSON frame directly into the shared [`OmniRuntime`].
pub async fn dispatch_web_json<S: KeyValueStore + Clone>(
    runtime: &OmniRuntime<SupportDeskBot, S>,
    room_id: &str,
    user_id: &str,
    body: &Value,
) -> Option<OmniTurnResult<SupportDeskSession>> {
    let (peer, event, raw) = web_event_from_json(room_id, user_id, body)?;
    runtime.dispatch(peer, event, Some(raw)).await.ok()
}

/// Build the Axum Web router serving the embedded Web UI (`GET /`), WebSocket (`GET /ws/{room}/{user}`),
/// HTTP JSON (`POST /web/{room}/{user}`), `/api/meta`, and `/healthz` over the SAME [`OmniRuntime`].
pub fn web_router<S: KeyValueStore + Clone + 'static>(
    runtime: Arc<OmniRuntime<SupportDeskBot, S>>,
) -> Router {
    web_router_with_channels(runtime, vec![String::from("web")])
}

/// Build the Axum Web router advertising `active_channels` in `/api/meta` and the Web UI header.
pub fn web_router_with_channels<S: KeyValueStore + Clone + 'static>(
    runtime: Arc<OmniRuntime<SupportDeskBot, S>>,
    active_channels: Vec<String>,
) -> Router {
    let commands = runtime.actor().command_specs();
    let config = OmniWebConfig::new(commands)
        .with_index_html(INDEX_HTML)
        .with_active_channels(active_channels);
    omni_web_router(runtime, config)
}
