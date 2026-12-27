//! `D4`/`D5` live-message dialogs for the Bella Vista Restaurant example:
//! - [`registration_dialog`]: `FormDialog` guest registration committing `S3` unique profile before `Done`
//! - [`menu_dialog`]: `dialog!` live-DB menu categories, paged dishes, and deleted-dish recovery
//! - [`address_subdialog`]: reusable embedded `FormDialog` delivery address (`city` -> `street`)
//! - [`booking_dialog`]: `dialog!` table reservation with typed `FlowStep` windows, state-bound
//!   widgets (`counter_for`, `radio_for`, `multiselect_for`), `paged_select_sync`, dining-hall
//!   `photo` media transition, embedded `delivery_address` subdialog, and `S3` commit + [`CrashHook`].

use std::process::abort;

use relega_client::{DynClient, Execute};
use relega_core::format::RichText;
use relega_core::wait::{is_valid_email, parse_phone};
use relega_flow::dialog::types::{
    DialogAction, DialogButton, DialogCtx, DialogMedia, Labels, RenderCtx, RenderedWindow,
    ShowMode, WidgetRenderCtx,
};
use relega_flow::dialog::widget::{
    CalendarDate, SelectItem, counter_for, multiselect_for, paged_select_ctx, paged_select_sync,
    radio_for,
};
use relega_flow::dialog::{Dialog, FormDialog, refresh_all};
use relega_flow::{FlowError, FlowRegistry, FlowStep, FlowStore, dialog};
use relega_i18n::Catalog;
use relega_storage::Clock;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::db::{BookingRecord, DbError, GuestProfile, RestaurantDb, Zone};
use crate::i18n::{Locale, commands_for_locale, restaurant_catalog};
use crate::menu::{Category, CategoryId, Dish, MenuCatalog};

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

/// Optional deterministic OS `abort()` crash hook exercised by the `AC-D2.6` / `parity.md#restaurant` crash matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashHook {
    /// Crash immediately before committing the booking under its `S3` operational key.
    BeforeDomainCommit,
    /// Crash immediately after committing the booking under its `S3` key, before returning `Done` / deleting the form.
    AfterDomainCommitBeforeFormDelete,
    /// Crash inside `on_done` (after the active dialog instance was already deleted), before sending the user notification.
    AfterFormDeleteBeforeNotify,
}

/// Concrete [`DialogCtx`] used across all Bella Vista Restaurant dialogs and commands.
pub type RestaurantCtx = DialogCtx<DynClient, RestaurantDeps>;

/// Shared dependencies injected into every restaurant [`DialogCtx`].
#[derive(Clone)]
pub struct RestaurantDeps {
    /// Domain database (`S1` KV + `S3` operational-key ledger).
    pub db: RestaurantDb,
    /// Live mutable menu catalog read by `menu_dialog` loaders and widgets.
    pub menu: MenuCatalog,
    /// `E3` localization catalog loaded from `locales/*.toml` (cheap `Clone`).
    pub i18n: Catalog,
    /// Optional OS `abort()` crash hook for child-process crash-matrix tests.
    pub crash: Option<CrashHook>,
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

/// Deterministic `S3` operational key derived from a booking dialog's unique `booking_id`.
#[must_use]
pub fn booking_operation_key(booking_id: &str) -> String {
    format!("booking_confirm:{booking_id}")
}

/// Deterministic `S3` operational key derived from a registration dialog's unique `reg_id`.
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
/// command descriptions via `setMyCommands`, and refresh any active dialogs in place (`AC-E3.4`).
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
// 1. Guest Registration Dialog (`D4`, `FormDialog` + typed `FlowStep`)
// ---------------------------------------------------------------------------

/// Typed windows of [`registration_dialog`].
#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RegStep {
    /// Ask guest display name.
    #[step("name")]
    Name,
    /// Ask guest phone number.
    #[step("phone")]
    Phone,
    /// Ask guest email address.
    #[step("email")]
    Email,
    /// Confirm profile details and commit under `S3`.
    #[step("confirm")]
    Confirm,
}

/// Persistent state for [`registration_dialog`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrationState {
    /// Deterministic registration ID used for the `S3` operational key.
    pub reg_id: String,
    /// Entered guest name.
    pub name: Option<String>,
    /// Entered guest phone.
    pub phone: Option<String>,
    /// Entered guest email.
    pub email: Option<String>,
}

impl Default for RegistrationState {
    fn default() -> Self {
        Self {
            reg_id: String::from("reg-default"),
            name: None,
            phone: None,
            email: None,
        }
    }
}

fn render_registration_confirm(st: &RegistrationState, rctx: &RenderCtx<'_>) -> RenderedWindow {
    let body = format!(
        "{}\n{} | {} | {}",
        rctx.t("reg.confirm_title"),
        st.name.as_deref().unwrap_or(""),
        st.phone.as_deref().unwrap_or(""),
        st.email.as_deref().unwrap_or("")
    );
    RenderedWindow::new(
        RichText::plain(body),
        vec![
            vec![DialogButton::action(rctx.t("reg.confirm_btn"), "confirm")],
            vec![DialogButton::back(rctx.t("common.back"))],
        ],
    )
}

async fn commit_registration(
    st: RegistrationState,
    ctx: RestaurantCtx,
) -> Result<DialogAction<RegistrationState>, RestaurantError> {
    let name = st.name.clone().ok_or(RestaurantError::Incomplete("name"))?;
    let phone = st
        .phone
        .clone()
        .ok_or(RestaurantError::Incomplete("phone"))?;
    let email = st
        .email
        .clone()
        .ok_or(RestaurantError::Incomplete("email"))?;
    let profile = GuestProfile {
        bot_key: ctx.bot_key.clone(),
        session_key: ctx.session_key.clone(),
        operation_key: registration_operation_key(&st.reg_id),
        name,
        phone,
        email,
        locale: Locale::from_code(&ctx.locale),
    };
    // S3 idempotent commit BEFORE returning `Done` (`AC-D2.6`).
    let _ = ctx.deps.db.commit_profile_once(&profile).await?;
    Ok(DialogAction::done(st))
}

/// Build the `D4` live-message guest registration [`Dialog`].
#[must_use]
pub fn registration_dialog() -> Dialog<RegistrationState, DynClient, RestaurantDeps, RestaurantError>
{
    FormDialog::new("register", |ctx| RegistrationState {
        reg_id: format!("{}:{}", ctx.bot_key, ctx.session_key),
        ..RegistrationState::default()
    })
    .steps::<RegStep>()
    .i18n_from_deps(|deps: &RestaurantDeps| &deps.i18n)
    .back_key("common.back")
    .field(
        RegStep::Name,
        "reg.ask_name",
        parse_guest_name,
        "reg.invalid_name",
        |st, name| st.name = Some(name),
    )
    .field(
        RegStep::Phone,
        "reg.ask_phone",
        parse_phone,
        "reg.invalid_phone",
        |st, phone| st.phone = Some(phone),
    )
    .field(
        RegStep::Email,
        "reg.ask_email",
        parse_email,
        "reg.invalid_email",
        |st, email| st.email = Some(email),
    )
    .confirm_window(
        RegStep::Confirm,
        "confirm",
        render_registration_confirm,
        commit_registration,
    )
    .on_done_async(|st, ctx: RestaurantCtx| async move {
        let name = st.name.as_deref().unwrap_or("");
        let msg = ctx
            .deps
            .i18n
            .translate(&ctx.locale, "reg.complete", &[("name", name)]);
        let _ = ctx
            .send_text(msg)
            .await
            .map_err(|e| RestaurantError::Api(e.to_string()))?;
        Ok(())
    })
    .build()
    .expect("registration dialog must build cleanly")
}

// ---------------------------------------------------------------------------
// 2. Live-DB Menu Dialog (`D4`/`D5`, `dialog!` + typed `MenuStep`)
// ---------------------------------------------------------------------------

/// Typed windows of [`menu_dialog`].
#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuStep {
    /// Overview of all menu categories.
    #[step("categories")]
    Categories,
    /// Paged list of dishes inside a chosen category.
    #[step("items")]
    Items,
    /// Single dish detail screen with deleted-dish recovery.
    #[step("item")]
    Item,
}

/// Persistent navigation state for [`menu_dialog`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuState {
    /// Currently selected category ID (e.g. `"Appetizers"`).
    pub category_id: Option<String>,
    /// Currently inspected dish ID (e.g. `"salmon"`).
    pub dish_id: Option<String>,
}

fn render_menu_categories_ctx(categories: &[Category], rctx: &RenderCtx<'_>) -> RenderedWindow {
    let loc = Locale::from_code(rctx.locale());
    let mut rows: Vec<Vec<DialogButton>> = categories
        .chunks(2)
        .map(|pair| {
            pair.iter()
                .map(|cat| {
                    let count = i64::try_from(cat.advertised_count).unwrap_or(i64::MAX);
                    let count_lbl = rctx.tn("menu.category_items", count);
                    let label = format!("{} {} ({count_lbl})", cat.emoji, cat.title(loc));
                    DialogButton::action_arg(label, "cat", cat.id.0.clone())
                })
                .collect()
        })
        .collect();
    rows.push(vec![DialogButton::noop(
        rctx.t("menu.reservations_section"),
    )]);
    rows.push(vec![DialogButton::done_as(
        rctx.t("menu.make_reservation"),
        "book",
    )]);
    rows.push(vec![DialogButton::done_as(
        rctx.t("menu.my_bookings"),
        "bookings",
    )]);
    RenderedWindow::new(
        RichText::new()
            .bold(rctx.t("menu.title"))
            .text(format!("\n\n{}", rctx.t("menu.categories_header"))),
        rows,
    )
}

fn render_menu_items_ctx(category_title: &str, rctx: &RenderCtx<'_>) -> RenderedWindow {
    let title = rctx.t_args("menu.category_title", &[("category", category_title)]);
    RenderedWindow::new(
        RichText::new().bold(title),
        vec![vec![DialogButton::back(rctx.t("common.back_categories"))]],
    )
}

fn render_menu_dish_ctx(dish: Option<&Dish>, rctx: &RenderCtx<'_>) -> RenderedWindow {
    let loc = Locale::from_code(rctx.locale());
    let body = match dish {
        Some(d) => format!("{} — {}", d.name(loc), d.price_display()),
        None => rctx.t("menu.dish_not_found"),
    };
    RenderedWindow::new(
        RichText::plain(body),
        vec![vec![DialogButton::back(rctx.t("common.back"))]],
    )
}

/// Pure renderer for the Menu categories frame (snapshot-testable without Telegram, `T3`).
#[must_use]
pub fn render_menu_categories_frame(
    categories: &[Category],
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let labels = Labels::from_translator(i18n, locale);
    let rctx = RenderCtx::for_test(locale, &labels).with_translator(i18n);
    render_menu_categories_ctx(categories, &rctx)
}

/// Pure renderer for the Menu items frame (snapshot-testable without Telegram, `T3`).
#[must_use]
pub fn render_menu_items_frame(
    category_title: &str,
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let labels = Labels::from_translator(i18n, locale);
    let rctx = RenderCtx::for_test(locale, &labels).with_translator(i18n);
    render_menu_items_ctx(category_title, &rctx)
}

/// Build the `D4`/`D5` live-DB Menu [`Dialog`] using `dialog!`, typed [`MenuStep`],
/// live `load_sync` loaders, and context-aware `paged_select_ctx`.
#[must_use]
pub fn menu_dialog() -> Dialog<MenuState, DynClient, RestaurantDeps, RestaurantError> {
    dialog! {
        id: "menu",
        steps: MenuStep,
        initial: MenuStep::Categories,
        state: |_| MenuState::default(),
        i18n_from_deps: |deps: &RestaurantDeps| &deps.i18n,

        window MenuStep::Categories => {
            load_sync: |_, ctx: &RestaurantCtx| Ok(ctx.deps.menu.categories()),
            render: |_, categories: &Vec<Category>, rctx| render_menu_categories_ctx(categories, rctx),
            on_click_sync "cat" => |mut st: MenuState, arg| {
                st.category_id = arg;
                DialogAction::goto(MenuStep::Items, st)
            },
        }

        window MenuStep::Items => {
            load_sync: |st: &MenuState, ctx: &RestaurantCtx| {
                let loc = Locale::from_code(&ctx.locale);
                let cat_id = st.category_id.as_deref().unwrap_or("Appetizers");
                Ok(ctx.deps.menu.category_title(cat_id, loc))
            },
            render: |_, cat_title: &String, rctx| render_menu_items_ctx(cat_title, rctx),
            widgets: [
                paged_select_ctx(
                    "list",
                    |st: &MenuState, ctx: &RestaurantCtx, wctx| {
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
                    },
                    4,
                    1,
                    |mut st: MenuState, dish_id| {
                        st.dish_id = Some(dish_id);
                        DialogAction::goto(MenuStep::Item, st)
                    },
                ),
            ],
        }

        window MenuStep::Item => {
            // Live DB lookup on every render/refresh — detects dishes removed mid-session.
            load_sync: |st: &MenuState, ctx: &RestaurantCtx| {
                Ok(ctx.deps.menu.dish(st.dish_id.as_deref().unwrap_or("")))
            },
            render: |_, dish: &Option<Dish>, rctx| render_menu_dish_ctx(dish.as_ref(), rctx),
        }
    }
    .expect("menu dialog must build cleanly")
}

// ---------------------------------------------------------------------------
// 3. Reusable Embedded Delivery Address Subdialog (`D5`, `FormDialog`)
// ---------------------------------------------------------------------------

/// Typed windows of [`address_subdialog`].
#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AddressStep {
    /// Ask delivery city.
    #[step("city")]
    City,
    /// Ask street and house number.
    #[step("street")]
    Street,
}

/// Persistent state for [`address_subdialog`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressState {
    /// Entered delivery city.
    pub city: String,
    /// Entered street and house number.
    pub street: String,
}

fn render_address_street_ctx(state: &AddressState, rctx: &RenderCtx<'_>) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(rctx.prompt_text_args("address.ask_street", &[("city", &state.city)])),
        vec![vec![DialogButton::back(rctx.t("common.back"))]],
    )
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
    render_address_street_ctx(state, &rctx)
}

/// Build the reusable embedded `delivery_address` subdialog (`city` -> `street`, `D5`).
#[must_use]
pub fn address_subdialog() -> Dialog<AddressState, DynClient, RestaurantDeps, RestaurantError> {
    FormDialog::new("delivery_address", |_| AddressState::default())
        .steps::<AddressStep>()
        .i18n_from_deps(|deps: &RestaurantDeps| &deps.i18n)
        .back_key("common.back")
        .with_back_on_first()
        .field(
            AddressStep::City,
            "address.ask_city",
            parse_non_empty,
            "address.invalid_city",
            |st, city| st.city = city,
        )
        .field_with(
            AddressStep::Street,
            |st, rctx| rctx.prompt_text_args("address.ask_street", &[("city", &st.city)]),
            parse_non_empty,
            "address.invalid_street",
            |st, street| st.street = street,
        )
        .build()
        .expect("address subdialog must build cleanly")
}

// ---------------------------------------------------------------------------
// 4. Table Booking Dialog (`D4` + `D5` + `dialog!` + state-bound widgets)
// ---------------------------------------------------------------------------

/// Typed windows of [`booking_dialog`].
#[derive(FlowStep, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BookStep {
    /// Enter validated booking date (`YYYY-MM-DD`).
    #[step("date")]
    Date,
    /// Pick evening time slot from paged 2-column grid.
    #[step("time")]
    Time,
    /// Step guest count (`1..=12`).
    #[step("guests")]
    Guests,
    /// Pick seating zone (`radio_for`) and optional extras (`multiselect_for`).
    #[step("prefs")]
    Prefs,
    /// Preview dining hall photo (`text <-> media` transition).
    #[step("photo")]
    Photo,
    /// Review and confirm booking under unique `S3` operational key.
    #[step("confirm")]
    Confirm,
}

/// The 12 restaurant evening time slots (`17:00`..`22:30`) paged 6 per page (`D5`).
pub const TIME_SLOTS: &[&str] = &[
    "17:00", "17:30", "18:00", "18:30", "19:00", "19:30", "20:00", "20:30", "21:00", "21:30",
    "22:00", "22:30",
];

/// Persistent state for [`booking_dialog`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookingState {
    /// Stable booking ID used for the `S3` operational key (`booking_confirm:<id>`).
    pub booking_id: String,
    /// Guest name copied from profile or default.
    pub guest_name: String,
    /// Validated booking date (`YYYY-MM-DD`).
    pub date: String,
    /// Picked time slot (`HH:MM`).
    pub time_slot: String,
    /// Guest count (`1..=12`).
    pub guests: u8,
    /// Chosen seating zone (stored as stable domain enum, `AC-E3.4`).
    pub zone: Zone,
    /// Stable extra option IDs (language-independent in DB, `AC-E3.4`).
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

fn render_booking_confirm_ctx(state: &BookingState, rctx: &RenderCtx<'_>) -> RenderedWindow {
    let guests_s = state.guests.to_string();
    let zone_str = rctx.t(state.zone.i18n_key());
    let mut lines = vec![
        rctx.t("booking.confirm_header"),
        String::new(),
        rctx.t_args("booking.field_date", &[("date", &state.date)]),
        rctx.t_args("booking.field_time", &[("time", &state.time_slot)]),
        rctx.t_args("booking.field_guests", &[("guests", &guests_s)]),
        rctx.t_args("booking.field_zone", &[("zone", &zone_str)]),
    ];
    if !state.extras.is_empty() {
        let extras_str = state
            .extras
            .iter()
            .map(|id| rctx.t(&format!("extra.{id}")))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(rctx.t_args("booking.field_extras", &[("extras", &extras_str)]));
    }
    if let Some(addr) = &state.delivery_address {
        lines.push(rctx.t_args("booking.field_delivery", &[("address", addr)]));
    }
    lines.push(rctx.t("booking.field_restaurant"));
    lines.push(String::new());
    lines.push(rctx.t("booking.confirm_footer"));

    RenderedWindow::new(
        RichText::plain(lines.join("\n")),
        vec![
            vec![DialogButton::action(rctx.t("booking.btn_confirm"), "book")],
            vec![DialogButton::start_sub_as(
                rctx.t("booking.btn_address"),
                "address",
                "delivery_address",
            )],
            vec![DialogButton::goto(
                rctx.t("booking.btn_photo"),
                BookStep::Photo,
            )],
            vec![DialogButton::back(rctx.t("common.back"))],
        ],
    )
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
    render_booking_confirm_ctx(state, &rctx)
}

fn zone_select_items(wctx: &WidgetRenderCtx<'_, BookingState>) -> Vec<SelectItem> {
    [Zone::Terrace, Zone::Hall, Zone::Vip]
        .into_iter()
        .map(|z| SelectItem::new(z.id(), wctx.t(z.i18n_key())))
        .collect()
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
    st: BookingState,
    ctx: RestaurantCtx,
) -> Result<DialogAction<BookingState>, RestaurantError> {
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
    // `AC-D2.6`: commit under unique `S3` operational key BEFORE returning `Done`!
    let _ = ctx.deps.db.commit_booking_once(&record).await?;

    ctx.deps
        .maybe_abort(CrashHook::AfterDomainCommitBeforeFormDelete);

    Ok(DialogAction::done(st))
}

async fn notify_booking_confirmed(
    st: BookingState,
    ctx: RestaurantCtx,
) -> Result<(), RestaurantError> {
    ctx.deps.maybe_abort(CrashHook::AfterFormDeleteBeforeNotify);
    let msg = ctx.deps.i18n.translate(
        &ctx.locale,
        "booking.confirmed",
        &[("date", &st.date), ("time", &st.time_slot)],
    );
    let _ = ctx
        .send_text(msg)
        .await
        .map_err(|e| RestaurantError::Api(e.to_string()))?;
    Ok(())
}

fn render_booking_time(st: &BookingState, rctx: &RenderCtx<'_>) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(rctx.t_args("booking.ask_time", &[("date", &st.date)])),
        vec![vec![DialogButton::back(rctx.t("common.back"))]],
    )
}

fn render_booking_guests(_: &BookingState, rctx: &RenderCtx<'_>) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(rctx.t("booking.ask_guests")),
        vec![
            vec![DialogButton::goto_as(
                rctx.t("booking.guests_continue"),
                "next",
                BookStep::Prefs,
            )],
            vec![DialogButton::back(rctx.t("common.back"))],
        ],
    )
}

fn render_booking_prefs(_: &BookingState, rctx: &RenderCtx<'_>) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(rctx.t("booking.ask_prefs")),
        vec![vec![DialogButton::back(rctx.t("common.back"))]],
    )
}

fn render_booking_photo(_: &BookingState, rctx: &RenderCtx<'_>) -> RenderedWindow {
    RenderedWindow::new(
        RichText::plain(rctx.t("booking.photo_caption")),
        vec![vec![DialogButton::back(rctx.t("common.back"))]],
    )
    .with_media(DialogMedia::photo("bella_vista_hall_photo"))
}

/// Build the `D4`/`D5` Table Booking [`Dialog`] using `dialog!`, typed [`BookStep`],
/// state-bound widgets (`counter_for`, `radio_for`, `multiselect_for`), `paged_select_sync`,
/// built-in navigation buttons, embedded `delivery_address` subdialog, and `S3` commit + [`CrashHook`].
#[must_use]
pub fn booking_dialog() -> Dialog<BookingState, DynClient, RestaurantDeps, RestaurantError> {
    let address_sub = address_subdialog();

    dialog! {
        id: "booking",
        steps: BookStep,
        initial: BookStep::Date,
        state: |ctx: &RestaurantCtx| BookingState {
            booking_id: ctx.deps.next_booking_id(&ctx.bot_key, &ctx.session_key),
            ..BookingState::default()
        },
        ttl_ms: 600_000,
        show_mode: ShowMode::EditLive,
        i18n_from_deps: |deps: &RestaurantDeps| &deps.i18n,

        prompt BookStep::Date => {
            key: "booking.ask_date",
            validate: |raw| CalendarDate::parse_iso(raw.trim()).map(CalendarDate::to_iso),
            error: "booking.invalid_date",
            apply: |st: &mut BookingState, date| st.date = date,
            next: BookStep::Time,
        }

        window BookStep::Time => {
            render: render_booking_time,
            widgets: [
                paged_select_sync(
                    "slot",
                    |_| TIME_SLOTS.iter().map(|&s| SelectItem::new(s, s)).collect(),
                    6,
                    2,
                    |mut st: BookingState, slot| {
                        st.time_slot = slot;
                        DialogAction::goto(BookStep::Guests, st)
                    },
                ),
            ],
        }

        window BookStep::Guests => {
            render: render_booking_guests,
            widgets: [
                counter_for(
                    "n", 1, 12, 1,
                    |st: &BookingState| i64::from(st.guests),
                    |st: &mut BookingState, n| st.guests = u8::try_from(n.clamp(1, 12)).unwrap_or(2),
                ),
            ],
        }

        window BookStep::Prefs => {
            render: render_booking_prefs,
            widgets: [
                radio_for(
                    "zone",
                    zone_select_items,
                    |st: &BookingState| Some(st.zone.id().to_owned()),
                    |st: &mut BookingState, picked| {
                        if let Some(zone) = Zone::parse(picked) {
                            st.zone = zone;
                        }
                    },
                ),
                multiselect_for(
                    "extras",
                    extra_select_items,
                    0, 3,
                    BookStep::Confirm,
                    |st: &BookingState| st.extras.as_slice(),
                    |st: &mut BookingState, values| st.extras = values,
                ),
            ],
        }

        window BookStep::Photo => {
            render: render_booking_photo,
        }

        window BookStep::Confirm => {
            render: render_booking_confirm_ctx,
            on_click "book" => confirm_booking,
        }

        subdialog &address_sub => |_, _| AddressState::default(),
        on_sub_result BookStep::Confirm, &address_sub => sync |mut st: BookingState, addr| {
            st.delivery_address = Some(format!("{}, {}", addr.city, addr.street));
            DialogAction::stay(st)
        },
        on_done: notify_booking_confirmed,
    }
    .expect("booking dialog must build cleanly")
}
