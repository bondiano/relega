//! `D4`/`D5` live-message dialogs for the Bella Vista Restaurant example:
//! - [`registration_dialog`]: validated guest registration committing `S3` unique profile before `Done`
//! - [`menu_dialog`]: `Window::with_data` live DB menu categories, paged dishes, and deleted-dish recovery
//! - [`address_subdialog`]: reusable embedded delivery address form (`city` -> `street`)
//! - [`booking_dialog`]: date, 12-slot `paged_select` (6/page), `counter` guests, `radio` zone +
//!   `multiselect` extras, hall `photo` media transition, embedded `delivery_address` subdialog,
//!   and `confirm` with `S3` commit before `Done` + OS `abort()` [`CrashHook`] boundaries.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::process::abort;
use std::sync::{Arc, Mutex};

use relega_client::Execute;
use relega_client::requests::{SendMessage, SetMyCommands};
use relega_core::format::RichText;
use relega_core::wait::is_valid_email;
use relega_flow::dialog::engine::DIALOG_FLOW_PREFIX;
use relega_flow::dialog::types::{
    ActionEvent, DialogAction, DialogApi, DialogButton, DialogCtx, DialogMedia, RenderCtx,
    RenderedWindow, ShowMode,
};
use relega_flow::dialog::widget::{
    CalendarDate, SelectItem, counter, counter_value, multiselect, multiselect_values,
    paged_select, radio, radio_value,
};
use relega_flow::dialog::{Dialog, Window};
use relega_flow::{FlowError, FlowRegistry, FlowStore};
use relega_i18n::Catalog;
use relega_storage::{Clock, KeyValueStore};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::db::{BookingRecord, DbError, GuestProfile, RestaurantDb, Zone};
use crate::i18n::{Locale, commands_for_locale, dialog_labels, restaurant_catalog};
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

/// Shared dependencies injected into every restaurant [`DialogCtx`].
#[derive(Clone)]
pub struct RestaurantDeps<B> {
    /// Domain database (`S1` KV + `S3` operational-key ledger).
    pub db: RestaurantDb<B>,
    /// Live mutable menu catalog read by `menu_dialog` `Window::with_data` loaders.
    pub menu: Arc<Mutex<MenuCatalog>>,
    /// `E3` localization catalog loaded from `locales/*.toml`.
    pub i18n: Arc<Catalog>,
    /// Optional OS `abort()` crash hook for child-process crash-matrix tests.
    pub crash: Option<CrashHook>,
}

impl<B: Clone> RestaurantDeps<B> {
    /// Construct restaurant dependencies with sample menu and embedded `en`/`ru` catalog.
    #[must_use]
    pub fn new(db: RestaurantDb<B>) -> Self {
        Self {
            db,
            menu: Arc::new(Mutex::new(MenuCatalog::sample())),
            i18n: Arc::new(restaurant_catalog()),
            crash: None,
        }
    }

    /// Construct restaurant dependencies with explicit `menu` and `i18n` catalog.
    #[must_use]
    pub fn with_catalog(
        db: RestaurantDb<B>,
        menu: Arc<Mutex<MenuCatalog>>,
        i18n: Arc<Catalog>,
    ) -> Self {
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

/// Validate a guest phone string (optional leading `+`, digits/spaces/hyphens, 7..=15 digits).
#[must_use]
pub fn validate_phone(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let valid_chars = trimmed.chars().enumerate().all(|(i, c)| {
        c.is_ascii_digit() || matches!(c, ' ' | '-' | '(' | ')') || (i == 0 && c == '+')
    });
    let digit_count = trimmed.chars().filter(char::is_ascii_digit).count();
    (valid_chars && (7..=15).contains(&digit_count)).then(|| trimmed.to_owned())
}

/// Check bookings list for `(bot_key, session_key)`; prompts unregistered guests to register first.
pub async fn open_bookings_list<B: KeyValueStore + Clone>(
    db: &RestaurantDb<B>,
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
pub async fn switch_language<A, B, Store, Clk>(
    registry: &FlowRegistry<Store, Clk, DialogCtx<A, RestaurantDeps<B>>, RestaurantError>,
    ctx: &DialogCtx<A, RestaurantDeps<B>>,
    locale: Locale,
) -> Result<usize, FlowError<RestaurantError>>
where
    A: DialogApi + Clone + Execute<SetMyCommands> + 'static,
    <A as Execute<SetMyCommands>>::Error: Display,
    B: KeyValueStore + Clone + Send + Sync + 'static,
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

    let active = registry
        .engine()
        .store()
        .list_for_session(registry.bot_key(), &ctx.session_key)
        .await?;
    let mut refreshed = 0_usize;
    for (flow_name, _) in active {
        if !flow_name.starts_with(DIALOG_FLOW_PREFIX) {
            continue;
        }
        match registry
            .refresh_flow(&refresh_ctx, &ctx.session_key, &flow_name)
            .await
        {
            Ok(true) => refreshed += 1,
            Ok(false) | Err(FlowError::UnknownFlow(_)) => {}
            Err(err) => return Err(err),
        }
    }
    Ok(refreshed)
}

// ---------------------------------------------------------------------------
// 1. Guest Registration Dialog (`D4`)
// ---------------------------------------------------------------------------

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
    /// Current validation hint translation key, if any.
    pub error_key: Option<String>,
}

impl Default for RegistrationState {
    fn default() -> Self {
        Self {
            reg_id: String::from("reg-default"),
            name: None,
            phone: None,
            email: None,
            error_key: None,
        }
    }
}

/// Build the `D4` live-message guest registration [`Dialog`] using the shared `i18n` catalog.
#[expect(
    clippy::too_many_lines,
    reason = "declarative multi-window dialog builder reads clearest inline"
)]
pub fn registration_dialog<A, B>(
    i18n: Arc<Catalog>,
) -> Dialog<RegistrationState, A, RestaurantDeps<B>, RestaurantError>
where
    A: DialogApi + 'static,
    B: KeyValueStore + Clone + Send + Sync + 'static,
{
    let cat_n = Arc::clone(&i18n);
    let cat_p = Arc::clone(&i18n);
    let cat_e = Arc::clone(&i18n);
    let cat_c = i18n;

    Dialog::<RegistrationState, A, RestaurantDeps<B>, RestaurantError>::builder("register", |ctx| {
        RegistrationState {
            reg_id: format!("{}:{}", ctx.bot_key, ctx.session_key),
            ..RegistrationState::default()
        }
    })
    .labels(|ctx| dialog_labels(&ctx.deps.i18n, &ctx.locale))
    .window(
        Window::new(
            "name",
            move |st: &RegistrationState, rctx: &RenderCtx<'_>| {
                let mut text = cat_n.translate(rctx.locale(), "reg.ask_name", &[]);
                if let Some(err) = &st.error_key {
                    text.push('\n');
                    text.push_str(&cat_n.translate(rctx.locale(), err, &[]));
                }
                RenderedWindow::new(RichText::plain(text), vec![])
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
        .on_text(|mut st: RegistrationState, text, _| {
            Box::pin(async move {
                let trimmed = text.trim();
                if trimmed.chars().count() >= 2 && !trimmed.starts_with('/') {
                    st.name = Some(trimmed.to_owned());
                    st.error_key = None;
                    Ok(DialogAction::goto("phone", st))
                } else {
                    st.error_key = Some(String::from("reg.invalid_name"));
                    Ok(DialogAction::stay(st))
                }
            })
        }),
    )
    .window(
        Window::new(
            "phone",
            move |st: &RegistrationState, rctx: &RenderCtx<'_>| {
                let mut text = cat_p.translate(rctx.locale(), "reg.ask_phone", &[]);
                if let Some(err) = &st.error_key {
                    text.push('\n');
                    text.push_str(&cat_p.translate(rctx.locale(), err, &[]));
                }
                let back = cat_p.translate(rctx.locale(), "common.back", &[]);
                RenderedWindow::new(
                    RichText::plain(text),
                    vec![vec![DialogButton::action(back, "back")]],
                )
            },
            |st, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .on_text(|mut st: RegistrationState, text, _| {
            Box::pin(async move {
                if let Some(phone) = validate_phone(&text) {
                    st.phone = Some(phone);
                    st.error_key = None;
                    Ok(DialogAction::goto("email", st))
                } else {
                    st.error_key = Some(String::from("reg.invalid_phone"));
                    Ok(DialogAction::stay(st))
                }
            })
        }),
    )
    .window(
        Window::new(
            "email",
            move |st: &RegistrationState, rctx: &RenderCtx<'_>| {
                let mut text = cat_e.translate(rctx.locale(), "reg.ask_email", &[]);
                if let Some(err) = &st.error_key {
                    text.push('\n');
                    text.push_str(&cat_e.translate(rctx.locale(), err, &[]));
                }
                let back = cat_e.translate(rctx.locale(), "common.back", &[]);
                RenderedWindow::new(
                    RichText::plain(text),
                    vec![vec![DialogButton::action(back, "back")]],
                )
            },
            |st, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .on_text(|mut st: RegistrationState, text, _| {
            Box::pin(async move {
                let trimmed = text.trim();
                if is_valid_email(trimmed) {
                    st.email = Some(trimmed.to_owned());
                    st.error_key = None;
                    Ok(DialogAction::goto("confirm", st))
                } else {
                    st.error_key = Some(String::from("reg.invalid_email"));
                    Ok(DialogAction::stay(st))
                }
            })
        }),
    )
    .window(Window::new(
        "confirm",
        move |st: &RegistrationState, rctx: &RenderCtx<'_>| {
            let title = cat_c.translate(rctx.locale(), "reg.confirm_title", &[]);
            let btn = cat_c.translate(rctx.locale(), "reg.confirm_btn", &[]);
            let back = cat_c.translate(rctx.locale(), "common.back", &[]);
            let body = format!(
                "{title}\n{} | {} | {}",
                st.name.as_deref().unwrap_or(""),
                st.phone.as_deref().unwrap_or(""),
                st.email.as_deref().unwrap_or("")
            );
            RenderedWindow::new(
                RichText::plain(body),
                vec![
                    vec![DialogButton::action(btn, "confirm")],
                    vec![DialogButton::action(back, "back")],
                ],
            )
        },
        |st: RegistrationState, ev: ActionEvent, ctx: &DialogCtx<A, RestaurantDeps<B>>| {
            Box::pin(async move {
                match ev.action_id.as_str() {
                    "confirm" => {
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
                    "back" => Ok(DialogAction::back(st)),
                    _ => Ok(DialogAction::stay(st)),
                }
            })
        },
    ))
    .on_done(|st, ctx| {
        Box::pin(async move {
            let name = st.name.as_deref().unwrap_or("");
            let msg = ctx
                .deps
                .i18n
                .translate(&ctx.locale, "reg.complete", &[("name", name)]);
            let _ = ctx
                .api
                .send_message(SendMessage::new(ctx.target.chat_id.clone(), msg))
                .await
                .map_err(|e| RestaurantError::Api(e.to_string()))?;
            Ok(())
        })
    })
    .initial("name")
    .build()
    .expect("registration dialog must build cleanly")
}

// ---------------------------------------------------------------------------
// 2. Live-DB Menu Dialog (`D4`/`D5`, `parity.md#restaurant` step 2)
// ---------------------------------------------------------------------------

/// Persistent navigation state for [`menu_dialog`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MenuState {
    /// Currently selected category ID (e.g. `"Appetizers"`).
    pub category_id: Option<String>,
    /// Currently inspected dish ID (e.g. `"salmon"`).
    pub dish_id: Option<String>,
}

/// Pure renderer for the Menu categories frame (snapshot-testable without Telegram, `T3`).
#[must_use]
pub fn render_menu_categories_frame(
    categories: &[Category],
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let loc = Locale::from_code(locale);
    let title = i18n.translate(locale, "menu.title", &[]);
    let header = i18n.translate(locale, "menu.categories_header", &[]);
    let mut rows: Vec<Vec<DialogButton>> = categories
        .chunks(2)
        .map(|pair| {
            pair.iter()
                .map(|cat| {
                    let count = i64::try_from(cat.advertised_count).unwrap_or(i64::MAX);
                    let count_lbl = i18n.translate_count(locale, "menu.category_items", count, &[]);
                    let label = format!("{} {} ({count_lbl})", cat.emoji, cat.title(loc));
                    DialogButton::action_arg(label, "cat", cat.id.0.clone())
                })
                .collect()
        })
        .collect();
    rows.push(vec![DialogButton::noop(i18n.translate(
        locale,
        "menu.reservations_section",
        &[],
    ))]);
    rows.push(vec![DialogButton::action(
        i18n.translate(locale, "menu.make_reservation", &[]),
        "book",
    )]);
    rows.push(vec![DialogButton::action(
        i18n.translate(locale, "menu.my_bookings", &[]),
        "bookings",
    )]);
    RenderedWindow::new(
        RichText::new().bold(title).text(format!("\n\n{header}")),
        rows,
    )
}

/// Pure renderer for the Menu items frame (snapshot-testable without Telegram, `T3`).
#[must_use]
pub fn render_menu_items_frame(
    category_title: &str,
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let title = i18n.translate(
        locale,
        "menu.category_title",
        &[("category", category_title)],
    );
    let back = i18n.translate(locale, "common.back_categories", &[]);
    RenderedWindow::new(
        RichText::new().bold(title),
        vec![vec![DialogButton::action(back, "back")]],
    )
}

/// Build the `D4`/`D5` live-DB Menu [`Dialog`] using `Window::with_data`, `paged_select`,
/// and the shared live `i18n` and `menu` handles.
#[expect(
    clippy::too_many_lines,
    reason = "declarative multi-window dialog builder reads clearest inline"
)]
pub fn menu_dialog<A, B>(
    i18n: Arc<Catalog>,
    menu: Arc<Mutex<MenuCatalog>>,
) -> Dialog<MenuState, A, RestaurantDeps<B>, RestaurantError>
where
    A: DialogApi + 'static,
    B: KeyValueStore + Clone + Send + Sync + 'static,
{
    let cat_cats = Arc::clone(&i18n);
    let cat_items = Arc::clone(&i18n);
    let cat_item = i18n;

    Dialog::<MenuState, A, RestaurantDeps<B>, RestaurantError>::builder("menu", |_| {
        MenuState::default()
    })
    .labels(|ctx| dialog_labels(&ctx.deps.i18n, &ctx.locale))
    .window(Window::with_data(
        "categories",
        |_st: &MenuState, ctx: &DialogCtx<A, RestaurantDeps<B>>| {
            let categories = ctx.deps.menu.lock().expect("menu lock").categories();
            Box::pin(async move { Ok(categories) })
        },
        move |_st: &MenuState, categories: &Vec<Category>, rctx: &RenderCtx<'_>| {
            render_menu_categories_frame(categories, rctx.locale(), &cat_cats)
        },
        |mut st: MenuState, ev: ActionEvent, _| {
            Box::pin(async move {
                match ev.action_id.as_str() {
                    "cat" => {
                        st.category_id = ev.arg;
                        Ok(DialogAction::goto("items", st))
                    }
                    "book" | "bookings" => Ok(DialogAction::done(st)),
                    _ => Ok(DialogAction::stay(st)),
                }
            })
        },
    ))
    .window(
        Window::with_data(
            "items",
            |st: &MenuState, ctx: &DialogCtx<A, RestaurantDeps<B>>| {
                let loc = Locale::from_code(&ctx.locale);
                let cat_id = st
                    .category_id
                    .clone()
                    .unwrap_or_else(|| String::from("Appetizers"));
                let title = ctx
                    .deps
                    .menu
                    .lock()
                    .expect("menu lock")
                    .category(&cat_id)
                    .map_or_else(|| cat_id.clone(), |c| c.title(loc).to_owned());
                Box::pin(async move { Ok(title) })
            },
            move |_st: &MenuState, cat_title: &String, rctx: &RenderCtx<'_>| {
                render_menu_items_frame(cat_title, rctx.locale(), &cat_items)
            },
            |st: MenuState, ev: ActionEvent, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .widget(paged_select(
            "list",
            move |st: &MenuState, locale: &str| {
                let loc = Locale::from_code(locale);
                let cat_id = CategoryId(
                    st.category_id
                        .clone()
                        .unwrap_or_else(|| String::from("Appetizers")),
                );
                let dishes = menu.lock().expect("menu lock").dishes_in(&cat_id);
                dishes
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
            |mut st: MenuState, dish_id, _| {
                Box::pin(async move {
                    st.dish_id = Some(dish_id);
                    Ok(DialogAction::goto("item", st))
                })
            },
        )),
    )
    .window(Window::with_data(
        "item",
        |st: &MenuState, ctx: &DialogCtx<A, RestaurantDeps<B>>| {
            let dish_id = st.dish_id.clone().unwrap_or_default();
            // Live DB lookup on every render/refresh — detects dishes removed mid-session (`parity.md#restaurant` step 2)!
            let dish: Option<Dish> = ctx.deps.menu.lock().expect("menu lock").dish(&dish_id);
            Box::pin(async move { Ok(dish) })
        },
        move |_st: &MenuState, dish: &Option<Dish>, rctx: &RenderCtx<'_>| {
            let loc = Locale::from_code(rctx.locale());
            let body = match dish {
                Some(d) => format!("{} — {}", d.name(loc), d.price_display()),
                None => cat_item.translate(rctx.locale(), "menu.dish_not_found", &[]),
            };
            let back = cat_item.translate(rctx.locale(), "common.back", &[]);
            RenderedWindow::new(
                RichText::plain(body),
                vec![vec![DialogButton::action(back, "back")]],
            )
        },
        |st: MenuState, ev: ActionEvent, _| {
            Box::pin(async move {
                if ev.action_id == "back" {
                    Ok(DialogAction::back(st))
                } else {
                    Ok(DialogAction::stay(st))
                }
            })
        },
    ))
    .initial("categories")
    .build()
    .expect("menu dialog must build cleanly")
}

// ---------------------------------------------------------------------------
// 3. Reusable Embedded Delivery Address Subdialog (`D5`)
// ---------------------------------------------------------------------------

/// Persistent state for [`address_subdialog`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressState {
    /// Entered delivery city.
    pub city: String,
    /// Entered street and house number.
    pub street: String,
    /// Validation error key, if any.
    pub error_key: Option<String>,
}

/// Pure renderer for the address `street` screen (matches Telega's `booking_address_street_frame_{en,ru}`).
#[must_use]
pub fn render_address_street_frame(
    state: &AddressState,
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let mut text = i18n.translate(locale, "address.ask_street", &[("city", &state.city)]);
    if let Some(err) = &state.error_key {
        text.push('\n');
        text.push_str(&i18n.translate(locale, err, &[]));
    }
    let back = i18n.translate(locale, "common.back", &[]);
    RenderedWindow::new(
        RichText::plain(text),
        vec![vec![DialogButton::action(back, "back")]],
    )
}

/// Build the reusable embedded `delivery_address` subdialog (`city` -> `street`, `D5`)
/// using the shared `i18n` catalog.
pub fn address_subdialog<A, B>(
    i18n: Arc<Catalog>,
) -> Dialog<AddressState, A, RestaurantDeps<B>, RestaurantError>
where
    A: DialogApi + 'static,
    B: KeyValueStore + Clone + Send + Sync + 'static,
{
    let cat_c = Arc::clone(&i18n);
    let cat_s = i18n;

    Dialog::<AddressState, A, RestaurantDeps<B>, RestaurantError>::builder(
        "delivery_address",
        |_| AddressState::default(),
    )
    .labels(|ctx| dialog_labels(&ctx.deps.i18n, &ctx.locale))
    .window(
        Window::new(
            "city",
            move |st: &AddressState, rctx: &RenderCtx<'_>| {
                let mut text = cat_c.translate(rctx.locale(), "address.ask_city", &[]);
                if let Some(err) = &st.error_key {
                    text.push('\n');
                    text.push_str(&cat_c.translate(rctx.locale(), err, &[]));
                }
                let back = cat_c.translate(rctx.locale(), "common.back", &[]);
                RenderedWindow::new(
                    RichText::plain(text),
                    vec![vec![DialogButton::action(back, "back")]],
                )
            },
            |st, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .on_text(|mut st: AddressState, text, _| {
            Box::pin(async move {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    st.error_key = Some(String::from("address.invalid_city"));
                    Ok(DialogAction::stay(st))
                } else {
                    trimmed.clone_into(&mut st.city);
                    st.error_key = None;
                    Ok(DialogAction::goto("street", st))
                }
            })
        }),
    )
    .window(
        Window::new(
            "street",
            move |st: &AddressState, rctx: &RenderCtx<'_>| {
                render_address_street_frame(st, rctx.locale(), &cat_s)
            },
            |st, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .on_text(|mut st: AddressState, text, _| {
            Box::pin(async move {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    st.error_key = Some(String::from("address.invalid_street"));
                    Ok(DialogAction::stay(st))
                } else {
                    trimmed.clone_into(&mut st.street);
                    st.error_key = None;
                    Ok(DialogAction::done(st))
                }
            })
        }),
    )
    .initial("city")
    .build()
    .expect("address subdialog must build cleanly")
}

// ---------------------------------------------------------------------------
// 4. Table Booking Dialog (`D4` + `D5` + `S3` commit + OS `CrashHook`)
// ---------------------------------------------------------------------------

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
    /// Current validation error key, if any.
    pub error_key: Option<String>,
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
            error_key: None,
        }
    }
}

/// Pure renderer for the Booking `confirm` screen (matches Telega's `booking_confirm_frame_{en,ru}`).
#[must_use]
pub fn render_booking_confirm_frame(
    state: &BookingState,
    locale: &str,
    i18n: &Catalog,
) -> RenderedWindow {
    let header = i18n.translate(locale, "booking.confirm_header", &[]);
    let f_date = i18n.translate(locale, "booking.field_date", &[("date", &state.date)]);
    let f_time = i18n.translate(locale, "booking.field_time", &[("time", &state.time_slot)]);
    let guests_s = state.guests.to_string();
    let f_guests = i18n.translate(locale, "booking.field_guests", &[("guests", &guests_s)]);
    let zone_str = i18n.translate(locale, state.zone.i18n_key(), &[]);
    let f_zone = i18n.translate(locale, "booking.field_zone", &[("zone", &zone_str)]);
    let f_rest = i18n.translate(locale, "booking.field_restaurant", &[]);
    let footer = i18n.translate(locale, "booking.confirm_footer", &[]);

    let mut lines = vec![header, String::new(), f_date, f_time, f_guests, f_zone];
    if !state.extras.is_empty() {
        let extras_str = state
            .extras
            .iter()
            .map(|id| i18n.translate(locale, &format!("extra.{id}"), &[]))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(i18n.translate(locale, "booking.field_extras", &[("extras", &extras_str)]));
    }
    if let Some(addr) = &state.delivery_address {
        lines.push(i18n.translate(locale, "booking.field_delivery", &[("address", addr)]));
    }
    lines.push(f_rest);
    lines.push(String::new());
    lines.push(footer);

    let btn_confirm = i18n.translate(locale, "booking.btn_confirm", &[]);
    let btn_address = i18n.translate(locale, "booking.btn_address", &[]);
    let btn_photo = i18n.translate(locale, "booking.btn_photo", &[]);
    let btn_back = i18n.translate(locale, "common.back", &[]);

    RenderedWindow::new(
        RichText::plain(lines.join("\n")),
        vec![
            vec![DialogButton::action(btn_confirm, "book")],
            vec![DialogButton::action(btn_address, "address")],
            vec![DialogButton::action(btn_photo, "photo")],
            vec![DialogButton::action(btn_back, "back")],
        ],
    )
}

/// Build the `D4`/`D5` Table Booking [`Dialog`] with `paged_select` (12 slots, 6/page),
/// `counter` guests, `radio` zone, `multiselect` extras, `photo` media screen,
/// embedded `delivery_address` subdialog, and `S3` commit + [`CrashHook`] in `confirm`.
#[expect(
    clippy::too_many_lines,
    reason = "declarative multi-window dialog builder reads clearest inline"
)]
pub fn booking_dialog<A, B>(
    i18n: Arc<Catalog>,
) -> Dialog<BookingState, A, RestaurantDeps<B>, RestaurantError>
where
    A: DialogApi + 'static,
    B: KeyValueStore + Clone + Send + Sync + 'static,
{
    let address_sub = address_subdialog::<A, B>(Arc::clone(&i18n));
    let cat_date = Arc::clone(&i18n);
    let cat_time = Arc::clone(&i18n);
    let cat_guests = Arc::clone(&i18n);
    let cat_prefs = Arc::clone(&i18n);
    let cat_zone = Arc::clone(&i18n);
    let cat_extras = Arc::clone(&i18n);
    let cat_photo = Arc::clone(&i18n);
    let cat_confirm = i18n;

    Dialog::<BookingState, A, RestaurantDeps<B>, RestaurantError>::builder("booking", |ctx| {
        BookingState {
            booking_id: ctx.deps.next_booking_id(&ctx.bot_key, &ctx.session_key),
            ..BookingState::default()
        }
    })
    .ttl_ms(600_000)
    .show_mode(ShowMode::EditLive)
    .labels(|ctx| dialog_labels(&ctx.deps.i18n, &ctx.locale))
    .window(
        Window::new(
            "date",
            move |st: &BookingState, rctx: &RenderCtx<'_>| {
                let mut text = cat_date.translate(rctx.locale(), "booking.ask_date", &[]);
                if let Some(err) = &st.error_key {
                    text.push('\n');
                    text.push_str(&cat_date.translate(rctx.locale(), err, &[]));
                }
                RenderedWindow::new(RichText::plain(text), vec![])
            },
            |st, _, _| Box::pin(async move { Ok(DialogAction::stay(st)) }),
        )
        .on_text(|mut st: BookingState, text, _| {
            Box::pin(async move {
                if let Some(date) = CalendarDate::parse_iso(text.trim()) {
                    st.date = date.to_iso();
                    st.error_key = None;
                    Ok(DialogAction::goto("time", st))
                } else {
                    st.error_key = Some(String::from("booking.invalid_date"));
                    Ok(DialogAction::stay(st))
                }
            })
        }),
    )
    .window(
        Window::new(
            "time",
            move |st: &BookingState, rctx: &RenderCtx<'_>| {
                let text =
                    cat_time.translate(rctx.locale(), "booking.ask_time", &[("date", &st.date)]);
                let back = cat_time.translate(rctx.locale(), "common.back", &[]);
                RenderedWindow::new(
                    RichText::plain(text),
                    vec![vec![DialogButton::action(back, "back")]],
                )
            },
            |st, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .widget(paged_select(
            "slot",
            |_: &BookingState, _| TIME_SLOTS.iter().map(|&s| SelectItem::new(s, s)).collect(),
            6,
            2,
            |mut st: BookingState, slot, _| {
                Box::pin(async move {
                    st.time_slot = slot;
                    Ok(DialogAction::goto("guests", st))
                })
            },
        )),
    )
    .window(
        Window::new(
            "guests",
            move |_st: &BookingState, rctx: &RenderCtx<'_>| {
                let text = cat_guests.translate(rctx.locale(), "booking.ask_guests", &[]);
                let next = cat_guests.translate(rctx.locale(), "booking.guests_continue", &[]);
                let back = cat_guests.translate(rctx.locale(), "common.back", &[]);
                RenderedWindow::new(
                    RichText::plain(text),
                    vec![
                        vec![DialogButton::action(next, "next")],
                        vec![DialogButton::action(back, "back")],
                    ],
                )
            },
            |mut st: BookingState, ev, ctx| {
                Box::pin(async move {
                    match ev.action_id.as_str() {
                        "next" => {
                            let store = ctx.widget_store("guests", "n");
                            let count = counter_value(&store, i64::from(st.guests));
                            st.guests = u8::try_from(count.clamp(1, 12)).unwrap_or(2);
                            Ok(DialogAction::goto("prefs", st))
                        }
                        "back" => Ok(DialogAction::back(st)),
                        _ => Ok(DialogAction::stay(st)),
                    }
                })
            },
        )
        .widget(counter("n", 1, 12, 1, 2)),
    )
    .window(
        Window::new(
            "prefs",
            move |_st: &BookingState, rctx: &RenderCtx<'_>| {
                let text = cat_prefs.translate(rctx.locale(), "booking.ask_prefs", &[]);
                let back = cat_prefs.translate(rctx.locale(), "common.back", &[]);
                RenderedWindow::new(
                    RichText::plain(text),
                    vec![vec![DialogButton::action(back, "back")]],
                )
            },
            |st: BookingState, ev, _| {
                Box::pin(async move {
                    if ev.action_id == "back" {
                        Ok(DialogAction::back(st))
                    } else {
                        Ok(DialogAction::stay(st))
                    }
                })
            },
        )
        .widget(radio(
            "zone",
            move |_: &BookingState, locale: &str| {
                vec![
                    SelectItem::new(
                        Zone::Terrace.id(),
                        cat_zone.translate(locale, Zone::Terrace.i18n_key(), &[]),
                    ),
                    SelectItem::new(
                        Zone::Hall.id(),
                        cat_zone.translate(locale, Zone::Hall.i18n_key(), &[]),
                    ),
                    SelectItem::new(
                        Zone::Vip.id(),
                        cat_zone.translate(locale, Zone::Vip.i18n_key(), &[]),
                    ),
                ]
            },
            Some(String::from("terrace")),
        ))
        .widget(multiselect(
            "extras",
            move |_: &BookingState, locale: &str| {
                vec![
                    SelectItem::new(
                        "birthday_cake",
                        cat_extras.translate(locale, "extra.birthday_cake", &[]),
                    ),
                    SelectItem::new(
                        "flowers",
                        cat_extras.translate(locale, "extra.flowers", &[]),
                    ),
                    SelectItem::new(
                        "window_seat",
                        cat_extras.translate(locale, "extra.window_seat", &[]),
                    ),
                ]
            },
            0,
            3,
            "confirm",
        )),
    )
    .window(Window::new(
        "photo",
        move |_st: &BookingState, rctx: &RenderCtx<'_>| {
            let cap = cat_photo.translate(rctx.locale(), "booking.photo_caption", &[]);
            let back = cat_photo.translate(rctx.locale(), "common.back", &[]);
            RenderedWindow::new(
                RichText::plain(cap),
                vec![vec![DialogButton::action(back, "back")]],
            )
            .with_media(DialogMedia::photo("bella_vista_hall_photo"))
        },
        |st, ev, _| {
            Box::pin(async move {
                if ev.action_id == "back" {
                    Ok(DialogAction::back(st))
                } else {
                    Ok(DialogAction::stay(st))
                }
            })
        },
    ))
    .window(Window::new(
        "confirm",
        move |st: &BookingState, rctx: &RenderCtx<'_>| {
            let mut view_state = st.clone();
            let zone_store = rctx.widget_store("prefs", "zone");
            if let Some(picked) = radio_value(&zone_store).and_then(Zone::parse) {
                view_state.zone = picked;
            }
            // The `prefs:extras` widget store is authoritative, including empty when all
            // checkboxes are unchecked (since `multiselect` removes `"values"` when empty).
            let extras_store = rctx.widget_store("prefs", "extras");
            view_state.extras = multiselect_values(&extras_store);
            render_booking_confirm_frame(&view_state, rctx.locale(), &cat_confirm)
        },
        |mut st: BookingState, ev: ActionEvent, ctx: &DialogCtx<A, RestaurantDeps<B>>| {
            Box::pin(async move {
                // Capture latest radio/multiselect selections from `prefs` widget stores.
                let zone_store = ctx.widget_store("prefs", "zone");
                if let Some(picked) = radio_value(&zone_store).and_then(Zone::parse) {
                    st.zone = picked;
                }
                let extras_store = ctx.widget_store("prefs", "extras");
                st.extras = multiselect_values(&extras_store);

                match ev.action_id.as_str() {
                    "book" => {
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
                    "address" => Ok(DialogAction::start_sub(
                        "delivery_address",
                        BTreeMap::new(),
                        st,
                    )),
                    "photo" => Ok(DialogAction::goto("photo", st)),
                    "back" => Ok(DialogAction::back(st)),
                    _ => Ok(DialogAction::stay(st)),
                }
            })
        },
    ))
    .subdialog(&address_sub, |_, _| AddressState::default())
    .on_sub_result("confirm", &address_sub, |mut st, addr, _| {
        Box::pin(async move {
            st.delivery_address = Some(format!("{}, {}", addr.city, addr.street));
            Ok(DialogAction::stay(st))
        })
    })
    .on_done(|st, ctx| {
        Box::pin(async move {
            ctx.deps.maybe_abort(CrashHook::AfterFormDeleteBeforeNotify);
            let msg = ctx.deps.i18n.translate(
                &ctx.locale,
                "booking.confirmed",
                &[("date", &st.date), ("time", &st.time_slot)],
            );
            let _ = ctx
                .api
                .send_message(SendMessage::new(ctx.target.chat_id.clone(), msg))
                .await
                .map_err(|e| RestaurantError::Api(e.to_string()))?;
            Ok(())
        })
    })
    .initial("date")
    .build()
    .expect("booking dialog must build cleanly")
}
