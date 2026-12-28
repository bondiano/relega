//! Live-message dialogs for the Bella Vista Restaurant example:
//! - [`registration_dialog`]: `#[derive(DialogForm)]` guest registration committing a unique profile before `Done`
//! - [`menu_dialog`]: typed `dialog!` live-DB menu categories, paged dishes, and deleted-dish recovery
//! - [`address_subdialog`]: reusable embedded `#[derive(DialogForm)]` delivery address (`city` -> `street`)
//! - [`booking_dialog`]: typed `dialog!` table reservation with scoped `Nav`, `WindowUi`,
//!   bound widgets (`counter`, `#[derive(RadioChoice)]` `radio`, `multiselect`, `paged_select`),
//!   dining-hall `photo` media transition, embedded `Address` subdialog, and idempotent commit + [`CrashHook`].

use std::fmt::Display;
use std::process::abort;

use relega_core::format::StyledText;
use relega_core::wait::{is_valid_email, parse_phone};
use relega_flow::dialog::types::{
    DialogCtx, DialogMedia, Labels, RenderCtx, RenderedWindow, ShowMode, WidgetRenderCtx,
};
use relega_flow::dialog::widget::{CalendarDate, SelectItem};
use relega_flow::dialog::{DialogEnv, FormDialogOf, Nav, TypedButton, refresh_all};
use relega_flow::{DialogForm, FlowError, FlowRegistry, FlowStore, dialog};
use relega_i18n::Catalog;
use relega_storage::Clock;
use relega_telegram_client::{ClientError, DynClient, Execute};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::db::{BookingRecord, DbError, GuestProfile, RestaurantDb, Zone};
use crate::i18n::{Locale, commands_for_locale, restaurant_catalog};
use crate::menu::{Category, CategoryId, MenuCatalog};

/// Application error returned by restaurant dialog handlers and hooks.
#[derive(Debug, Error)]
pub enum RestaurantError {
    /// Domain database failure.
    #[error("database error: {0}")]
    Db(#[from] DbError),
    /// Telegram Bot API failure.
    #[error("telegram API error: {0}")]
    Api(String),
    /// Required field was unexpectedly missing at confirmation time.
    #[error("incomplete dialog state: missing {0}")]
    Incomplete(&'static str),
}

impl<E: Display> From<ClientError<E>> for RestaurantError {
    fn from(err: ClientError<E>) -> Self {
        Self::Api(err.to_string())
    }
}

/// Optional deterministic OS `abort()` crash hook for child-process crash-recovery tests.
///
/// Arms an abrupt process termination at one of the three persistence boundaries
/// around booking confirmation so restart tests can verify zero duplicate bookings
/// and consistent form state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashHook {
    /// Crash immediately before committing the booking under its operational key.
    BeforeDomainCommit,
    /// Crash immediately after committing the booking under its operational key, before returning `Done` / deleting the form.
    AfterDomainCommitBeforeFormDelete,
    /// Crash inside `on_done` (after the active dialog instance was already deleted), before sending the user notification.
    AfterFormDeleteBeforeNotify,
}

/// Concrete [`DialogCtx`] used across all Bella Vista Restaurant dialogs and commands.
pub type RestaurantCtx = DialogCtx<DynClient, RestaurantDeps>;

/// Shared dependencies injected into every restaurant [`DialogCtx`].
#[derive(Clone)]
pub struct RestaurantDeps {
    /// Domain database (`KeyValueStore` + `OperationLedger`).
    pub db: RestaurantDb,
    /// Live mutable menu catalog read by `menu_dialog` loaders and widgets.
    pub menu: MenuCatalog,
    /// Bilingual RU/EN localization catalog loaded from `locales/*.toml` (cheap `Clone`).
    pub i18n: Catalog,
    /// Optional OS `abort()` crash hook for child-process crash-matrix tests.
    pub crash: Option<CrashHook>,
}

impl DialogEnv for RestaurantDeps {
    type Translator = Catalog;

    const BACK_KEY: &'static str = "common.back";

    fn translator(&self) -> &Catalog {
        &self.i18n
    }
}

impl RestaurantDeps {
    /// Construct restaurant dependencies with sample menu and embedded `en`/`ru` catalog.
    #[must_use]
    pub fn new(db: RestaurantDb) -> Self {
        Self {
            db,
            menu: MenuCatalog::sample(),
            i18n: restaurant_catalog(),
            crash: None,
        }
    }

    /// Construct restaurant dependencies with explicit `menu` and `i18n` catalog.
    #[must_use]
    pub const fn with_catalog(db: RestaurantDb, menu: MenuCatalog, i18n: Catalog) -> Self {
        Self {
            db,
            menu,
            i18n,
            crash: None,
        }
    }

    /// Arm an OS `abort()` crash boundary for child-process crash-matrix testing.
    #[must_use]
    pub const fn with_crash(mut self, hook: Option<CrashHook>) -> Self {
        self.crash = hook;
        self
    }

    /// Mint a unique `booking_id` for a new booking dialog instance via [`RestaurantDb::next_booking_id`].
    #[must_use]
    pub fn next_booking_id(&self, bot_key: &str, session_key: &str) -> String {
        self.db.next_booking_id(bot_key, session_key)
    }

    fn maybe_abort(&self, point: CrashHook) {
        if self.crash == Some(point) {
            abort();
        }
    }
}

/// Deterministic operational key derived from a booking dialog's unique `booking_id`.
#[must_use]
pub fn booking_operation_key(booking_id: &str) -> String {
    format!("booking_confirm:{booking_id}")
}

/// Deterministic operational key derived from a registration dialog's unique `reg_id`.
#[must_use]
pub fn registration_operation_key(reg_id: &str) -> String {
    format!("guest_register:{reg_id}")
}

/// Validate a guest phone string via [`relega_core::wait::parse_phone`].
#[must_use]
pub fn validate_phone(raw: &str) -> Option<String> {
    parse_phone(raw)
}

fn parse_guest_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (trimmed.chars().count() >= 2 && !trimmed.starts_with('/')).then(|| trimmed.to_owned())
}

fn parse_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    is_valid_email(trimmed).then(|| trimmed.to_owned())
}

fn parse_non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Check bookings list for `(bot_key, session_key)`; prompts unregistered guests to register first.
pub async fn open_bookings_list(
    db: &RestaurantDb,
    i18n: &Catalog,
    bot_key: &str,
    session_key: &str,
    locale: Locale,
) -> Result<String, DbError> {
    if db.profile_for(bot_key, session_key).await?.is_none() {
        return Ok(i18n.translate(locale.code(), "common.register_first", &[]));
    }
    let bookings = db.bookings_for(bot_key, session_key).await?;
    if bookings.is_empty() {
        return Ok(i18n.translate(locale.code(), "common.no_bookings", &[]));
    }
    let lines: Vec<String> = bookings
        .iter()
        .map(|b| {
            let guests_str = b.guests.to_string();
            let guests_lbl = i18n.translate_count(
                locale.code(),
                "guests_plural",
                i64::from(b.guests),
                &[("count", &guests_str)],
            );
            let zone_lbl = i18n.translate(locale.code(), b.zone.i18n_key(), &[]);
            format!(
                "{} {} ({zone_lbl}, {guests_lbl}) [{}]",
                b.date, b.time_slot, b.status
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

/// Persist a user's locale override (`/lang <code>`), update localized Telegram bot
/// command descriptions via `setMyCommands`, and refresh active dialogs in place
/// (re-translating open prompts, validation banners, widget labels, and stale toasts
/// without altering persisted domain selections).
pub async fn switch_language<Store, Clk>(
    registry: &FlowRegistry<Store, Clk, RestaurantCtx, RestaurantError>,
    ctx: &RestaurantCtx,
    locale: Locale,
) -> Result<usize, FlowError<RestaurantError>>
where
    Store: FlowStore + 'static,
    Clk: Clock + 'static,
{
    ctx.deps
        .db
        .set_locale(&ctx.bot_key, &ctx.session_key, locale)
        .await
        .map_err(|err| FlowError::Step(RestaurantError::Db(err)))?;

    let req = commands_for_locale(&ctx.deps.i18n, locale.code());
    let _ = ctx
        .api
        .execute(req)
        .await
        .map_err(|err| FlowError::Step(RestaurantError::Api(err.to_string())))?;

    let mut refresh_ctx = ctx.clone();
    locale.code().clone_into(&mut refresh_ctx.locale);
    refresh_ctx.incoming_is_user_message = false;

    refresh_all(registry, &refresh_ctx).await
}

// ---------------------------------------------------------------------------
// 1. Guest Registration Dialog (`#[derive(DialogForm)]`)
// ---------------------------------------------------------------------------

/// Completed guest registration form compiled into a linear dialog with confirm step.
#[derive(DialogForm, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[form(
    id = "register",
    env = RestaurantDeps,
    step_enum = RegStep,
    draft = RegistrationState,
    confirm(step = "confirm", btn = "reg.confirm_btn")
)]
pub struct Registration {
    /// Deterministic registration ID used to derive the idempotent profile operational key.
    #[form(init = |ctx| format!("{}:{}", ctx.bot_key, ctx.session_key))]
    pub reg_id: String,
    /// Entered guest name.
    #[step("name", ask = "reg.ask_name", err = "reg.invalid_name", parse = parse_guest_name)]
    pub name: String,
    /// Entered guest phone.
    #[step("phone", ask = "reg.ask_phone", err = "reg.invalid_phone", parse = parse_phone)]
    pub phone: String,
    /// Entered guest email.
    #[step("email", ask = "reg.ask_email", err = "reg.invalid_email", parse = parse_email)]
    pub email: String,
}

async fn commit_registration(reg: Registration, ctx: RestaurantCtx) -> Result<(), RestaurantError> {
    let profile = GuestProfile {
        bot_key: ctx.bot_key.clone(),
        session_key: ctx.session_key.clone(),
        operation_key: registration_operation_key(&reg.reg_id),
        name: reg.name,
        phone: reg.phone,
        email: reg.email,
        locale: Locale::from_code(&ctx.locale),
    };
    // Idempotent ledger commit MUST run before returning `Done` so single-profile
    // guarantees never depend on `on_done`.
    let _ = ctx.deps.db.commit_profile_once(&profile).await?;
    Ok(())
}

/// Build the live-message guest registration [`Dialog`](relega_flow::dialog::Dialog).
#[must_use]
pub fn registration_dialog()
-> FormDialogOf<Registration, DynClient, RestaurantDeps, RestaurantError> {
    Registration::dialog()
        .summary(|r, t| {
            format!(
                "{}\n{} | {} | {}",
                t.t("reg.confirm_title"),
                r.name,
                r.phone,
                r.email
            )
        })
        .on_confirm(commit_registration)
        .on_done(|r, ctx| async move {
            let _ = ctx
                .send_text(ctx.t_args("reg.complete", &[("name", &r.name)]))
                .await?;
            Ok(())
        })
        .finish()
}

// ---------------------------------------------------------------------------
// 2. Live-DB Menu Dialog (typed `dialog!` v2)
// ---------------------------------------------------------------------------

/// Persistent navigation state for [`menu_dialog`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuState {
    /// Currently selected category ID (e.g. `"Appetizers"`).
    pub category_id: Option<String>,
    /// Currently inspected dish ID (e.g. `"salmon"`).
    pub dish_id: Option<String>,
}

fn render_menu_categories_ui(categories: &[Category], ui: &mut menu::CategoriesUi<'_>) {
    let loc = Locale::from_code(ui.locale());
    for pair in categories.chunks(2) {
        let buttons: Vec<_> = pair
            .iter()
            .map(|cat| {
                let count = i64::try_from(cat.advertised_count).unwrap_or(i64::MAX);
                let count_lbl = ui.tn("menu.category_items", count);
                let label = format!("{} {} ({count_lbl})", cat.emoji, cat.title(loc));
                TypedButton::action(label, menu::CategoriesAct::Cat(cat.id.clone()))
            })
            .collect();
        ui.row(buttons);
    }
    ui.btn_noop(ui.t("menu.reservations_section"));
    ui.btn_done_as(ui.t("menu.make_reservation"), "book");
    ui.btn_done_as(ui.t("menu.my_bookings"), "bookings");
    ui.rich_text(
        StyledText::new()
            .bold(ui.t("menu.title"))
            .text(format!("\n\n{}", ui.t("menu.categories_header"))),
    );
}

fn menu_dishes_items(
    st: &MenuState,
    ctx: &RestaurantCtx,
    wctx: &WidgetRenderCtx<'_, MenuState>,
) -> Vec<SelectItem> {
    let loc = Locale::from_code(wctx.locale);
    let cat_id = CategoryId(
        st.category_id
            .clone()
            .unwrap_or_else(|| String::from("Appetizers")),
    );
    ctx.deps
        .menu
        .dishes_in(&cat_id)
        .into_iter()
        .map(|d| {
            SelectItem::new(
                d.id.clone(),
                format!("{} ({})", d.name(loc), d.price_display()),
            )
        })
        .collect()
}

/// Pure renderer for the Menu categories frame (snapshot-testable without Telegram).
#[must_use]
pub fn render_menu_categories_frame(
    categories: &[Category],
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let labels = Labels::from_translator(i18n, locale);
    let rctx = RenderCtx::for_test(locale, &labels).with_translator(i18n);
    let mut ui = menu::CategoriesUi::new(&rctx, RestaurantDeps::BACK_KEY);
    render_menu_categories_ui(categories, &mut ui);
    ui.finish()
}

/// Pure renderer for the Menu items frame (snapshot-testable without Telegram).
#[must_use]
pub fn render_menu_items_frame(
    category_title: &str,
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let labels = Labels::from_translator(i18n, locale);
    let rctx = RenderCtx::for_test(locale, &labels).with_translator(i18n);
    let mut ui = menu::ItemsUi::new(&rctx, RestaurantDeps::BACK_KEY);
    ui.rich_text(
        StyledText::new().bold(rctx.t_args("menu.category_title", &[("category", category_title)])),
    );
    ui.btn_back_key("common.back_categories");
    ui.finish()
}

dialog! {
    /// Build the live-DB Menu [`Dialog`](relega_flow::dialog::Dialog).
    #[must_use]
    pub fn menu_dialog(env: RestaurantDeps, api: DynClient, err: RestaurantError) -> MenuState (
        id = "menu",
        spec = Menu,
        step = pub enum MenuStep,
        initial = Categories,
    ) {
        window Categories("categories") {
            load: |_, ctx| Ok(ctx.deps.menu.categories());
            view: |_, categories, ui| render_menu_categories_ui(categories, ui);
            on sync cat(id: CategoryId) => |st, id| {
                st.category_id = Some(id.0);
                Nav::goto(MenuStep::Items)
            };
        }

        window Items("items") {
            back: "common.back_categories";
            load: |st, ctx| {
                let loc = Locale::from_code(&ctx.locale);
                let cat_id = st.category_id.as_deref().unwrap_or("Appetizers");
                Ok(ctx.deps.menu.category_title(cat_id, loc))
            };
            text_fn: |_, cat_title, rctx| {
                StyledText::new().bold(rctx.t_args("menu.category_title", &[("category", cat_title)]))
            };
            widget paged_select("list", page = 4, cols = 1) {
                items_ctx: menu_dishes_items,
                bind: state.dish_id,
                next: Item,
            };
        }

        window Item("item") {
            back;
            load: |st, ctx| Ok(ctx.deps.menu.dish(st.dish_id.as_deref().unwrap_or("")));
            text_fn: |_, dish, rctx| {
                let loc = Locale::from_code(rctx.locale());
                match dish {
                    Some(d) => format!("{} — {}", d.name(loc), d.price_display()),
                    None => rctx.t("menu.dish_not_found"),
                }
            };
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Reusable Embedded Delivery Address Subdialog (`#[derive(DialogForm)]`)
// ---------------------------------------------------------------------------

/// Reusable delivery address form (`city` -> `street`) embedded into [`booking_dialog`].
#[derive(DialogForm, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[form(
    id = "delivery_address",
    env = RestaurantDeps,
    step_enum = AddressStep,
    draft = AddressState,
    back_on_first
)]
pub struct Address {
    /// Entered delivery city.
    #[step("city", ask = "address.ask_city", err = "address.invalid_city", parse = parse_non_empty)]
    pub city: String,
    /// Entered street and house number.
    #[step("street", ask = "address.ask_street", args(city), err = "address.invalid_street", parse = parse_non_empty)]
    pub street: String,
}

/// Pure renderer for the address `street` screen (matches Telega's `booking_address_street_frame_{en,ru}`).
#[must_use]
pub fn render_address_street_frame(
    state: &AddressState,
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let labels = Labels::from_translator(i18n, locale);
    let rctx = RenderCtx::for_test(locale, &labels).with_translator(i18n);
    Address::render_step(AddressStep::Street, state, &rctx)
}

/// Build the reusable embedded `delivery_address` subdialog (`city` -> `street`).
#[must_use]
pub fn address_subdialog() -> FormDialogOf<Address, DynClient, RestaurantDeps, RestaurantError> {
    Address::dialog().finish()
}

// ---------------------------------------------------------------------------
// 4. Table Booking Dialog (typed `dialog!` v2 + bound widgets + `Address` subdialog)
// ---------------------------------------------------------------------------

/// The 12 restaurant evening time slots (`17:00`..`22:30`), paged 6 per page in [`booking_dialog`].
pub const TIME_SLOTS: &[&str] = &[
    "17:00", "17:30", "18:00", "18:30", "19:00", "19:30", "20:00", "20:30", "21:00", "21:30",
    "22:00", "22:30",
];

/// Persistent state for [`booking_dialog`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookingState {
    /// Stable booking ID used to derive the operational key (`booking_confirm:<id>`).
    pub booking_id: String,
    /// Guest name copied from profile or default.
    pub guest_name: String,
    /// Validated booking date (`YYYY-MM-DD`).
    pub date: String,
    /// Picked time slot (`HH:MM`).
    pub time_slot: String,
    /// Guest count (`1..=12`).
    pub guests: u8,
    /// Chosen seating zone stored as a locale-independent domain enum.
    pub zone: Zone,
    /// Stable, locale-independent extra option IDs persisted in the database.
    pub extras: Vec<String>,
    /// Optional cake delivery address returned from `delivery_address` subdialog.
    pub delivery_address: Option<String>,
}

impl Default for BookingState {
    fn default() -> Self {
        Self {
            booking_id: String::from("book-default"),
            guest_name: String::from("Guest"),
            date: String::new(),
            time_slot: String::new(),
            guests: 2,
            zone: Zone::Terrace,
            extras: Vec::new(),
            delivery_address: None,
        }
    }
}

fn render_booking_confirm_ui(state: &BookingState, ui: &mut booking::ConfirmUi<'_>) {
    let guests_s = state.guests.to_string();
    let zone_str = ui.t(state.zone.i18n_key());
    let mut lines = vec![
        ui.t("booking.confirm_header"),
        String::new(),
        ui.t_args("booking.field_date", &[("date", &state.date)]),
        ui.t_args("booking.field_time", &[("time", &state.time_slot)]),
        ui.t_args("booking.field_guests", &[("guests", &guests_s)]),
        ui.t_args("booking.field_zone", &[("zone", &zone_str)]),
    ];
    if !state.extras.is_empty() {
        let extras_str = state
            .extras
            .iter()
            .map(|id| ui.t(&format!("extra.{id}")))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(ui.t_args("booking.field_extras", &[("extras", &extras_str)]));
    }
    if let Some(addr) = &state.delivery_address {
        lines.push(ui.t_args("booking.field_delivery", &[("address", addr)]));
    }
    lines.push(ui.t("booking.field_restaurant"));
    lines.push(String::new());
    lines.push(ui.t("booking.confirm_footer"));

    ui.text(lines.join("\n"));
    ui.btn_action(ui.t("booking.btn_confirm"), booking::ConfirmAct::Book);
    ui.btn_sub_as(
        ui.t("booking.btn_address"),
        "address",
        booking::Sub::Address,
    );
    ui.btn_goto(ui.t("booking.btn_photo"), BookStep::Photo);
    ui.btn_back();
}

/// Pure renderer for the Booking `confirm` screen (matches Telega's `booking_confirm_frame_{en,ru}`).
#[must_use]
pub fn render_booking_confirm_frame(
    state: &BookingState,
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let labels = Labels::from_translator(i18n, locale);
    let rctx = RenderCtx::for_test(locale, &labels).with_translator(i18n);
    let mut ui = booking::ConfirmUi::new(&rctx, RestaurantDeps::BACK_KEY);
    render_booking_confirm_ui(state, &mut ui);
    ui.finish()
}

fn extra_select_items(wctx: &WidgetRenderCtx<'_, BookingState>) -> Vec<SelectItem> {
    [
        ("birthday_cake", "extra.birthday_cake"),
        ("flowers", "extra.flowers"),
        ("window_seat", "extra.window_seat"),
    ]
    .into_iter()
    .map(|(id, key)| SelectItem::new(id, wctx.t(key)))
    .collect()
}

async fn confirm_booking(
    st: &mut BookingState,
    ctx: RestaurantCtx,
) -> Result<booking::Nav, RestaurantError> {
    if st.date.is_empty() {
        return Err(RestaurantError::Incomplete("date"));
    }
    if st.time_slot.is_empty() {
        return Err(RestaurantError::Incomplete("time_slot"));
    }
    let guest_name = match ctx
        .deps
        .db
        .profile_for(&ctx.bot_key, &ctx.session_key)
        .await?
    {
        Some(profile) => profile.name,
        None => st.guest_name.clone(),
    };

    ctx.deps.maybe_abort(CrashHook::BeforeDomainCommit);

    let record = BookingRecord {
        booking_id: st.booking_id.clone(),
        operation_key: booking_operation_key(&st.booking_id),
        bot_key: ctx.bot_key.clone(),
        session_key: ctx.session_key.clone(),
        guest_name,
        date: st.date.clone(),
        time_slot: st.time_slot.clone(),
        guests: st.guests,
        zone: st.zone,
        extras: st.extras.clone(),
        delivery_address: st.delivery_address.clone(),
        status: String::from("confirmed"),
    };
    // Commit under the unique operational key BEFORE returning `Done` so a crash
    // before dialog deletion or notification never creates duplicate bookings.
    let _ = ctx.deps.db.commit_booking_once(&record).await?;

    ctx.deps
        .maybe_abort(CrashHook::AfterDomainCommitBeforeFormDelete);

    Ok(Nav::done())
}

async fn notify_booking_confirmed(
    st: BookingState,
    ctx: RestaurantCtx,
) -> Result<(), RestaurantError> {
    ctx.deps.maybe_abort(CrashHook::AfterFormDeleteBeforeNotify);
    let msg = ctx.t_args(
        "booking.confirmed",
        &[("date", &st.date), ("time", &st.time_slot)],
    );
    let _ = ctx.send_text(msg).await?;
    Ok(())
}

dialog! {
    /// Build the Table Booking [`Dialog`](relega_flow::dialog::Dialog) with paged
    /// time slots, guest counter, radio zone, multiselect extras, hall photo,
    /// nested delivery address subdialog, and idempotent confirmation commit.
    #[must_use]
    pub fn booking_dialog(env: RestaurantDeps, api: DynClient, err: RestaurantError) -> BookingState (
        id = "booking",
        spec = Booking,
        step = pub enum BookStep,
        initial = Date,
        ttl = 600s,
        show_mode = ShowMode::EditLive,
        init = |ctx| BookingState {
            booking_id: ctx.deps.next_booking_id(&ctx.bot_key, &ctx.session_key),
            ..BookingState::default()
        },
        subs = {
            Address => address_subdialog(),
        },
        on_done = notify_booking_confirmed,
    ) {
        prompt Date("date") {
            ask: "booking.ask_date",
            err: "booking.invalid_date",
            parse: |raw| CalendarDate::parse_iso(raw.trim()).map(CalendarDate::to_iso),
            bind: state.date,
            next: Time,
        }

        window Time("time") {
            back;
            text: "booking.ask_time", args(date);
            widget paged_select("slot", page = 6, cols = 2) {
                items: |_| TIME_SLOTS.iter().map(|&s| SelectItem::new(s, s)).collect(),
                bind: state.time_slot,
                next: Guests,
            };
        }

        window Guests("guests") {
            text: "booking.ask_guests";
            buttons: [
                goto("booking.guests_continue" as "next" => Prefs),
                back,
            ];
            widget counter("n", 1..=12, step = 1, bind = state.guests);
        }

        window Prefs("prefs") {
            back;
            text: "booking.ask_prefs";
            widget radio("zone", bind = state.zone);
            widget multiselect("extras", 0..=3, items = extra_select_items, bind = state.extras, next = Confirm);
        }

        window Photo("photo") {
            back;
            text: "booking.photo_caption";
            media: DialogMedia::photo("bella_vista_hall_photo");
        }

        window Confirm("confirm") {
            view: render_booking_confirm_ui;
            on book => confirm_booking;
            on_sub sync Address => |st, addr| {
                st.delivery_address = Some(format!("{}, {}", addr.city, addr.street));
                Nav::stay()
            };
        }
    }
}
