//! Live `relega-inspect` runtime wiring for the Bella Vista Restaurant bot.
//!
//! Provides:
//! - [`GuestSessionState`]: serializable per-guest actor state projected into the
//!   observer's Actors inspector, Stage Funnel, and Flight Recorder.
//! - [`InspectSettings`]: environment-driven configuration (`INSPECT_ADDR`,
//!   `INSPECT_UDS`, `INSPECT_TOKEN`, `INSPECT_ALLOW_MUTATIONS`, `INSPECT_NODE_NAME`).
//! - [`build_restaurant_program`]: shared runtime builder wiring `DialogApp`,
//!   route-tracking middleware, `Registry::keyed`, and `InspectHost`.
//! - [`DemoTransport`] and [`seed_demo_guests`]: local Telegram-free simulation helpers
//!   powering `cargo run -p relega-restaurant -- --demo`.

use std::env;
use std::error::Error;
use std::fmt;
use std::future::{Future, ready};
use std::net::SocketAddr;
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use relega_core::bot::{Bot, Change, Context, Plugin, Program};
use relega_core::command::{BotCommands as _, CommandArgsError};
use relega_core::messaging::DeliveryPolicy;
use relega_core::metadata::{PluginMeta, ProgramTopology, RouteDescriptor};
use relega_core::router::RouteMatch;
use relega_core::scope::TurnScope;
use relega_core::session::by_chat_and_sender;
use relega_flow::dialog::types::DialogCtx;
use relega_flow::dialog::{DialogApp, DialogHandle};
use relega_flow::{CommandOutcome, FlowError, FlowStore as _, KvFlowStore, canonical_session_key};
use relega_i18n::telegram::resolve_telegram_locale;
use relega_inspect::{InspectConfig, InspectHost, JsonInspectCodec};
use relega_sqlite::{SqliteDurableHost, SqliteStore};
use relega_storage::{
    AdmitRequest, FactSpec, OutboxSpec, ScheduleSpec, SystemClock, TurnCommit, TurnCommitKind,
    TurnFailure,
};
use relega_telegram_client::{Client, DynClient, Transport};
use relega_telegram_types::model::Update;
use relega_telegram_types::update_info::UpdateEvent;
use relega_tokio::{Actors, Fresh, Priority, Registry};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::dialogs::{
    Booking, Menu, Registration, RestaurantCtx, RestaurantDeps, RestaurantError, booking_dialog,
    menu_dialog, open_bookings_list, registration_dialog, switch_language,
};
use crate::i18n::{Locale, RestaurantCommand};

/// Bot namespace key shared across SQLite persistence, dialogs, and inspect telemetry.
pub const BOT_KEY: &str = "bella-vista";

type RestaurantDialogs = DialogHandle<DynClient, RestaurantDeps, RestaurantError>;

/// Per-guest actor state exposed to `relega-inspect` (`cargo relega inspect`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuestSessionState {
    /// Current guest stage projected into the observer's Live Stage Funnel.
    pub stage: String,
    /// Active UI locale (`en` or `ru`).
    pub locale: Locale,
    /// Active dialog and step (for example `"booking/date"`), if a dialog is open.
    pub active_dialog: Option<String>,
    /// Most recent slash command handled for this guest.
    pub last_command: Option<String>,
    /// Registered guest display name from `RestaurantDb`, if registered.
    pub registered_name: Option<String>,
    /// Number of confirmed bookings persisted for this guest.
    pub bookings_count: usize,
    /// Total Telegram updates handled by this guest actor.
    pub turns: u64,
    /// Free-form operator notes editable live via `cargo relega inspect`.
    pub notes: String,
}

impl Default for GuestSessionState {
    fn default() -> Self {
        Self {
            stage: String::from("Idle"),
            locale: Locale::En,
            active_dialog: None,
            last_command: None,
            registered_name: None,
            bookings_count: 0,
            turns: 0,
            notes: String::new(),
        }
    }
}

/// Canonical string actor key matching [`DialogApp`]'s persisted `session_key`.
#[must_use]
pub fn restaurant_session_key(update: &Update) -> Option<String> {
    by_chat_and_sender(update).map(|key| canonical_session_key(&key))
}

/// Environment-driven settings for embedding [`InspectHost`] in `relega-restaurant`.
#[derive(Clone, Debug)]
pub struct InspectSettings {
    /// Configured [`InspectConfig`] ready for [`InspectHost::new`].
    pub config: InspectConfig,
}

impl InspectSettings {
    /// Parse `INSPECT_*` environment variables.
    ///
    /// Returns `Ok(None)` when `INSPECT_ADDR` is explicitly set to `"off"`, `"none"`, or `"disabled"`.
    pub fn from_env(default_allow_mutations: bool) -> Result<Option<Self>, String> {
        let mut config = InspectConfig::default()
            .node_name(env::var("INSPECT_NODE_NAME").unwrap_or_else(|_| String::from(BOT_KEY)))
            .allow_mutations(default_allow_mutations);

        if let Ok(raw_addr) = env::var("INSPECT_ADDR") {
            let trimmed = raw_addr.trim();
            if matches!(
                trimmed.to_ascii_lowercase().as_str(),
                "off" | "none" | "disabled" | "false"
            ) {
                return Ok(None);
            }
            let addr: SocketAddr = trimmed
                .parse()
                .map_err(|err| format!("invalid INSPECT_ADDR `{trimmed}`: {err}"))?;
            config = config.bind_addr(addr);
        }

        #[cfg(unix)]
        if let Ok(uds) = env::var("INSPECT_UDS") {
            let trimmed = uds.trim();
            if !trimmed.is_empty() {
                config = config.uds_path(PathBuf::from(trimmed));
            }
        }

        if let Ok(token) = env::var("INSPECT_TOKEN") {
            let trimmed = token.trim();
            if !trimmed.is_empty() {
                config = config.bearer_token(trimmed);
            }
        }

        if let Ok(raw_mut) = env::var("INSPECT_ALLOW_MUTATIONS") {
            match raw_mut.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => config = config.allow_mutations(true),
                "0" | "false" | "no" | "off" => config = config.allow_mutations(false),
                other => {
                    return Err(format!(
                        "invalid INSPECT_ALLOW_MUTATIONS `{other}` (expected true/false or 1/0)"
                    ));
                }
            }
        }

        Ok(Some(Self { config }))
    }
}

/// Dependencies shared across the Bella Vista Telegram bot runtime.
#[derive(Clone)]
pub struct BotAppDeps {
    /// Outbound Telegram client (`relega-telegram-reqwest` in live mode, [`DemoTransport`] in `--demo`).
    pub api: DynClient,
    /// Shared restaurant domain dependencies (`RestaurantDb` + RU/EN catalog).
    pub restaurant: RestaurantDeps,
}

impl BotAppDeps {
    async fn dialog_ctx(
        &self,
        update: &Update,
        scope: TurnScope,
        session_key: &str,
    ) -> Option<RestaurantCtx> {
        let stored = self
            .restaurant
            .db
            .locale_for(BOT_KEY, session_key)
            .await
            .ok()
            .flatten()
            .map(Locale::code);
        let locale = resolve_telegram_locale(&self.restaurant.i18n, stored, update);
        DialogCtx::from_update(
            self.api.clone(),
            self.restaurant.clone(),
            update,
            scope,
            locale,
            BOT_KEY,
        )
    }
}

async fn handle_command(
    cmd: RestaurantCommand,
    ctx: RestaurantCtx,
    dialogs: RestaurantDialogs,
) -> Result<CommandOutcome, FlowError<RestaurantError>> {
    match cmd {
        RestaurantCommand::Start | RestaurantCommand::Menu => {
            dialogs.start_spec::<Menu>(&ctx).await?;
        }
        RestaurantCommand::Register => {
            dialogs.start_spec::<Registration>(&ctx).await?;
        }
        RestaurantCommand::Book => {
            dialogs.start_spec::<Booking>(&ctx).await?;
        }
        RestaurantCommand::Cancel => {
            let _ = dialogs.cancel_all(&ctx).await?;
        }
        RestaurantCommand::Bookings => {
            let loc = Locale::from_code(&ctx.locale);
            let text =
                open_bookings_list(&ctx.deps.db, &ctx.deps.i18n, BOT_KEY, &ctx.session_key, loc)
                    .await
                    .map_err(|err| FlowError::Step(RestaurantError::Db(err)))?;
            let _ = ctx
                .send_text(text)
                .await
                .map_err(|err| FlowError::Step(RestaurantError::Api(err.to_string())))?;
        }
        RestaurantCommand::Lang(requested) => {
            let target = requested.unwrap_or_else(|| Locale::from_code(&ctx.locale).toggle());
            let _ = switch_language(dialogs.registry(), &ctx, target).await?;
        }
    }
    Ok(CommandOutcome::Handled)
}

async fn handle_command_error(
    err: CommandArgsError,
    ctx: RestaurantCtx,
    _dialogs: RestaurantDialogs,
) -> Result<CommandOutcome, FlowError<RestaurantError>> {
    let _ = ctx
        .send_text(err.to_string())
        .await
        .map_err(|api_err| FlowError::Step(RestaurantError::Api(api_err.to_string())))?;
    Ok(CommandOutcome::Handled)
}

#[derive(Deserialize)]
struct StoredFlowSummary {
    flow_name: String,
    step: String,
}

struct ObservingDialogPlugin<P> {
    inner: P,
    flow_store: KvFlowStore<SqliteStore>,
}

fn route_for_update(update: &Update) -> (RouteMatch, Option<String>) {
    if let Some(Ok(cmd)) = RestaurantCommand::parse_update(update, None) {
        let (leaf, label) = match cmd {
            RestaurantCommand::Start => ("start", "/start"),
            RestaurantCommand::Menu => ("menu", "/menu"),
            RestaurantCommand::Book => ("book", "/book"),
            RestaurantCommand::Bookings => ("bookings", "/bookings"),
            RestaurantCommand::Register => ("register", "/register"),
            RestaurantCommand::Lang(_) => ("lang", "/lang"),
            RestaurantCommand::Cancel => ("cancel", "/cancel"),
        };
        return (
            RouteMatch {
                group_path: vec![String::from("restaurant")],
                leaf: Some(String::from(leaf)),
                handler: "relega_restaurant::handle_command",
            },
            Some(String::from(label)),
        );
    }

    let leaf = match update.event() {
        Ok(UpdateEvent::CallbackQuery(_)) => "dialog_callback",
        Ok(UpdateEvent::Message(_)) => "dialog_input",
        _ => "other_update",
    };
    (
        RouteMatch {
            group_path: vec![String::from("restaurant")],
            leaf: Some(String::from(leaf)),
            handler: "relega_restaurant::dialog_plugin",
        },
        None,
    )
}

/// Static route topology advertised to `relega-inspect`'s Routes tab and linter.
#[must_use]
pub fn restaurant_topology() -> ProgramTopology {
    let route = |leaf: &str, handler: &'static str, has_guard: bool| RouteDescriptor {
        group_path: vec![String::from("restaurant")],
        stage: None,
        leaf: Some(String::from(leaf)),
        handler,
        update_mask: 0,
        is_opaque: false,
        has_guard,
        has_auth: false,
        layers: 1,
        is_catch_all: false,
    };
    ProgramTopology {
        routes: vec![
            route("start", "relega_restaurant::handle_command", false),
            route("menu", "relega_restaurant::handle_command", false),
            route("register", "relega_restaurant::handle_command", false),
            route("book", "relega_restaurant::handle_command", false),
            route("bookings", "relega_restaurant::handle_command", false),
            route("lang", "relega_restaurant::handle_command", false),
            route("cancel", "relega_restaurant::handle_command", false),
            route("dialog_callback", "relega_restaurant::dialog_plugin", true),
            route("dialog_input", "relega_restaurant::dialog_plugin", true),
        ],
    }
}

impl<P> Plugin<GuestSessionState, FlowError<RestaurantError>, BotAppDeps, Update>
    for ObservingDialogPlugin<P>
where
    P: Plugin<GuestSessionState, FlowError<RestaurantError>, BotAppDeps, Update>,
{
    fn metadata(&self) -> PluginMeta {
        self.inner.metadata()
    }

    fn topology(&self) -> ProgramTopology {
        restaurant_topology()
    }

    async fn handle(
        &self,
        ctx: Context<'_, GuestSessionState, BotAppDeps, Update>,
    ) -> Result<Change<GuestSessionState>, FlowError<RestaurantError>> {
        let (route_match, cmd_label) = route_for_update(ctx.update);
        if ctx.scope_ref().tracks_routes() {
            ctx.scope_ref().set_route_match(route_match);
        }

        let session_key = restaurant_session_key(ctx.update);
        let prev_state = ctx.session.clone();
        let db = ctx.deps.restaurant.db.clone();
        let i18n = ctx.deps.restaurant.i18n.clone();
        let update_snapshot = ctx.update.clone();

        let change = self.inner.handle(ctx).await?;
        let mut next = match change {
            Change::Pass => return Ok(Change::Pass),
            Change::Set(updated) => updated,
            _ => prev_state,
        };

        next.turns = next.turns.saturating_add(1);
        if let Some(cmd) = cmd_label {
            next.last_command = Some(cmd);
        }

        if let Some(key) = session_key {
            let stored_locale = db.locale_for(BOT_KEY, &key).await.ok().flatten();
            let resolved =
                resolve_telegram_locale(&i18n, stored_locale.map(Locale::code), &update_snapshot);
            next.locale = Locale::from_code(&resolved);

            let profile = db.profile_for(BOT_KEY, &key).await.ok().flatten();
            next.registered_name = profile.map(|p| p.name);

            let bookings = db.bookings_for(BOT_KEY, &key).await.unwrap_or_default();
            next.bookings_count = bookings.len();

            let active = self
                .flow_store
                .list_for_session(BOT_KEY, &key)
                .await
                .unwrap_or_default();
            let active_dialog = active.into_iter().find_map(|(_, bytes)| {
                let summary: StoredFlowSummary = serde_json::from_slice(&bytes).ok()?;
                let name = summary
                    .flow_name
                    .strip_prefix("dialog:")
                    .unwrap_or(&summary.flow_name);
                Some(format!("{name}/{}", summary.step))
            });
            next.stage = active_dialog.clone().unwrap_or_else(|| {
                if next.bookings_count > 0 {
                    String::from("Confirmed")
                } else if next.registered_name.is_some() {
                    String::from("Registered")
                } else {
                    String::from("Idle")
                }
            });
            next.active_dialog = active_dialog;
        }

        Ok(Change::Set(next))
    }
}

/// Concrete actor runtime type returned by [`start_restaurant_actors`].
pub type RestaurantActors<P> = Actors<
    Registry<P, Fresh<fn() -> GuestSessionState>, fn(&Update) -> Option<String>, Update>,
    String,
    GuestSessionState,
    FlowError<RestaurantError>,
    BotAppDeps,
    Update,
>;

/// Build the Bella Vista [`Program`] wrapping `DialogApp` with live `GuestSessionState`
/// and route-heatmap observation.
pub fn build_restaurant_program(
    api: DynClient,
    store: SqliteStore,
    restaurant: RestaurantDeps,
) -> Result<
    impl Program<GuestSessionState, FlowError<RestaurantError>, BotAppDeps, Update, ()> + 'static,
    Box<dyn Error>,
> {
    let flow_store = KvFlowStore::new(store.clone());
    let dialogs = DialogApp::with_kv(store, SystemClock, BOT_KEY)
        .dialog(&registration_dialog())?
        .dialog(&menu_dialog())?
        .dialog(&booking_dialog())?
        .build();

    let dialog_plugin = dialogs
        .plugin::<GuestSessionState, BotAppDeps, _, _>(
            |deps: BotAppDeps, update, scope, _bot, session_key| async move {
                deps.dialog_ctx(&update, scope, &session_key).await
            },
        )
        .on_commands_with_error(handle_command, handle_command_error);

    let observing = ObservingDialogPlugin {
        inner: dialog_plugin,
        flow_store,
    };

    Ok(Bot::new(BotAppDeps { api, restaurant }).plugin(observing))
}

/// Start the Bella Vista actor registry and wrap it in an [`InspectHost`] when configured.
pub fn start_restaurant_actors<P>(
    program: P,
    inspect_config: Option<InspectConfig>,
    durable: Option<Arc<SqliteDurableHost>>,
) -> Result<(RestaurantActors<P>, Option<InspectHost>), Box<dyn Error>>
where
    P: Program<GuestSessionState, FlowError<RestaurantError>, BotAppDeps, Update, ()> + 'static,
{
    let init: fn() -> GuestSessionState = GuestSessionState::default;
    let route: fn(&Update) -> Option<String> = restaurant_session_key;
    let actors = Registry::keyed(program, init, route)
        .stage_projector(|state: &GuestSessionState| Some(state.stage.clone()))
        .slow_turn_threshold(Duration::from_millis(250))
        .restart_budget(3, Duration::from_secs(300))
        .start()?;

    let inspect = inspect_config.map(|cfg| {
        let host = InspectHost::new(
            actors.clone(),
            JsonInspectCodec::<GuestSessionState, Update>::new(),
            cfg,
        );
        match durable {
            Some(host_durable) => host.with_durable(host_durable),
            None => host,
        }
    });

    Ok((actors, inspect))
}

/// Minimal in-memory Telegram Bot API [`Transport`] used by `relega-restaurant --demo`
/// so real Bella Vista dialogs execute locally without network calls or a `BOT_TOKEN`.
#[derive(Debug, Default)]
pub struct DemoTransport {
    next_message_id: AtomicI64,
}

/// Infallible transport error for [`DemoTransport`].
#[derive(Debug)]
pub struct DemoTransportError;

impl fmt::Display for DemoTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("demo transport error")
    }
}

impl Error for DemoTransportError {}

impl Transport for DemoTransport {
    type Error = DemoTransportError;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        let payload: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
        let response = match method {
            "sendMessage"
            | "sendPhoto"
            | "editMessageText"
            | "editMessageCaption"
            | "editMessageMedia"
            | "editMessageReplyMarkup" => {
                let msg_id = payload
                    .get("message_id")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| self.next_message_id.fetch_add(1, Ordering::Relaxed) + 1);
                let chat_id = payload
                    .get("chat_id")
                    .and_then(Value::as_i64)
                    .unwrap_or(1_000);
                json!({
                    "ok": true,
                    "result": {
                        "message_id": msg_id,
                        "date": 1_700_000_000,
                        "chat": { "id": chat_id, "type": "private" },
                        "text": payload.get("text").and_then(Value::as_str).unwrap_or("ok")
                    }
                })
            }
            "getMe" => json!({
                "ok": true,
                "result": {
                    "id": 42,
                    "is_bot": true,
                    "first_name": "Bella Vista Demo",
                    "username": "bella_vista_demo_bot"
                }
            }),
            _ => json!({ "ok": true, "result": true }),
        };
        ready(Ok(serde_json::to_vec(&response).unwrap_or_else(|_| {
            b"{\"ok\":true,\"result\":true}".to_vec()
        })))
    }
}

/// Construct a local [`DynClient`] backed by [`DemoTransport`].
#[must_use]
pub fn demo_client() -> DynClient {
    Client::new(DemoTransport::default()).into_dyn()
}

/// Build a synthetic private-chat text [`Update`] for local demo & inspect tests.
#[must_use]
pub fn synthetic_text_update(update_id: i64, chat_id: i64, user_id: i64, text: &str) -> Update {
    let entities = if text.starts_with('/') {
        let cmd_len = text
            .split_whitespace()
            .next()
            .map_or(0, |tok| tok.encode_utf16().count());
        json!([{
            "type": "bot_command",
            "offset": 0,
            "length": cmd_len
        }])
    } else {
        json!([])
    };
    let raw = json!({
        "update_id": update_id,
        "message": {
            "message_id": update_id,
            "date": 1_700_000_000,
            "chat": { "id": chat_id, "type": "private" },
            "from": {
                "id": user_id,
                "is_bot": false,
                "first_name": format!("Guest{user_id}"),
                "language_code": if user_id % 2 == 0 { "ru" } else { "en" }
            },
            "text": text,
            "entities": entities
        }
    });
    serde_json::from_value(raw).expect("synthetic Telegram Update JSON must deserialize")
}

/// Seed a [`SqliteDurableHost`] with realistic Bella Vista notification outbox & lag
/// entries so the Durable tab in `cargo relega inspect` demonstrates real diagnostics.
pub fn seed_demo_durable(durable: &SqliteDurableHost) {
    let _ = durable.claim_owner("cs:1001:1001", "bella-vista-1", 1);
    let _ = durable.admit(&AdmitRequest {
        address: String::from("cs:1001:1001"),
        receipt_key: String::from("rcpt:booking:1001:1"),
        codec: String::from("json"),
        payload: b"{\"event\":\"booking_confirmed\",\"table\":\"terrace-4\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    });
    let _ = durable.complete_turn(TurnCommit {
        address: String::from("cs:1001:1001"),
        expected_seq: 1,
        expected_revision: 0,
        owner_id: String::from("bella-vista-1"),
        owner_epoch: 1,
        kind: TurnCommitKind::Commit {
            schema_version: 1,
            next_snapshot: b"{\"stage\":\"Confirmed\"}".to_vec(),
            cached_reply: None,
            operation_key: None,
            facts: vec![FactSpec {
                stream_id: String::from("bella_vista:bookings"),
                schema_version: 1,
                payload: b"booking_confirmed".to_vec(),
            }],
            effects: vec![
                OutboxSpec {
                    target: String::from("telegram_notify"),
                    payload: b"send_booking_confirmation".to_vec(),
                    idempotent: false,
                },
                OutboxSpec {
                    target: String::from("kitchen_ticket"),
                    payload: b"print_vip_note".to_vec(),
                    idempotent: true,
                },
            ],
        },
        receipt_ttl: None,
    });
    if let Ok(Some(eff)) = durable.claim_next_effect("cs:1001:1001", "bella-vista-1", 1) {
        let _ = durable.mark_effect_unknown(
            &eff.id,
            "bella-vista-1",
            1,
            "Telegram API 504 timeout after sendMessage — delivery uncertain",
        );
    }

    let _ = durable.claim_owner("cs:1005:1005", "bella-vista-1", 1);
    let _ = durable.admit(&AdmitRequest {
        address: String::from("cs:1005:1005"),
        receipt_key: String::from("rcpt:booking:1005:1"),
        codec: String::from("json"),
        payload: b"{\"event\":\"invalid_slot\"}".to_vec(),
        policy: DeliveryPolicy::EffectivelyOnce,
        source_id: None,
        source_stream: None,
        inbox_capacity: 16,
    });
    let _ = durable.record_turn_failure(&TurnFailure {
        address: "cs:1005:1005",
        expected_seq: 1,
        owner_id: "bella-vista-1",
        owner_epoch: 1,
        safe_cause: "booking slot 25:99 rejected by restaurant validator",
        backoff: Duration::from_secs(5),
        max_attempts: 1,
    });
    let _ = durable.register_subscription("dining_analytics", "bella_vista:bookings", 8);
    let _ = durable.upsert_schedule(&ScheduleSpec::one_shot(
        "reminder:cs:1001:1001",
        "cs:1001:1001",
        "table_reminder",
        b"{}".to_vec(),
        u64::MAX / 2,
    ));
}

/// Seed realistic guests across Bella Vista dialogs so `cargo relega inspect` immediately
/// shows diverse stages, routes, redacted state JSON, and Flight Recorder entries.
pub async fn seed_demo_guests<P>(actors: &RestaurantActors<P>)
where
    P: Program<GuestSessionState, FlowError<RestaurantError>, BotAppDeps, Update, ()> + 'static,
{
    let script: &[(i64, &str)] = &[
        (1001, "/register"),
        (1001, "Alice Rossi"),
        (1001, "+1-555-0101"),
        (1001, "alice@bellavista.example"),
        (1002, "/lang ru"),
        (1002, "/menu"),
        (1003, "/book"),
        (1003, "2026-06-15"),
        (1004, "/register"),
        (1004, "Marco Bellini"),
        (1005, "/start"),
        (1005, "/bookings"),
    ];
    for (idx, &(guest_id, text)) in script.iter().enumerate() {
        let update_id = i64::try_from(idx + 1).unwrap_or(1);
        let update = synthetic_text_update(update_id, guest_id, guest_id, text);
        if let Ok(ticket) = actors.try_dispatch(update) {
            let _ = ticket.await;
        }
    }
}

/// Dispatch one periodic simulated guest turn for `--demo` background traffic.
pub fn dispatch_demo_tick<P>(actors: &RestaurantActors<P>, tick: u64)
where
    P: Program<GuestSessionState, FlowError<RestaurantError>, BotAppDeps, Update, ()> + 'static,
{
    let guest_id = 1001 + i64::try_from(tick % 5).unwrap_or(0);
    let text = match tick % 6 {
        0 => "/menu",
        1 => "/bookings",
        2 => "/book",
        3 => "/lang",
        4 => "/start",
        _ => "/cancel",
    };
    let update_id = 1_000 + i64::try_from(tick).unwrap_or(0);
    let _ = actors.try_tell_with_priority(
        synthetic_text_update(update_id, guest_id, guest_id, text),
        Priority::Normal,
    );
}
