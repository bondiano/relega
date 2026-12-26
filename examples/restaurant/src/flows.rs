//! Persistent `D2` flows for restaurant guest registration and table booking confirmation.

use std::mem;
use std::process::abort;
use std::sync::{Arc, Mutex};

use relega_core::wait::{is_valid_email, parse_bounded_number};
use relega_flow::{
    Flow, FlowBuilder, FlowInstance, FlowStep, StepDecision, TextStep, WaitInput, WaitKind,
    callback_step,
};
use relega_storage::KeyValueStore;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::db::{BookingRecord, DbError, GuestProfile, RestaurantDb, Zone};
use crate::i18n::{Locale, TextKey, t};

/// Application error returned by restaurant flows.
#[derive(Debug, Error)]
pub enum RestaurantError {
    /// Domain DB failure.
    #[error("database error: {0}")]
    Db(#[from] DbError),
    /// Simulated or real outbound notification failure.
    #[error("notification failed: {0}")]
    Notify(String),
    /// Required form field was unexpectedly missing at confirmation time.
    #[error("incomplete form data: missing {0}")]
    Incomplete(&'static str),
}

/// Optional deterministic OS `abort()` crash hook used by the `AC-D2.6` crash-matrix suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashHook {
    /// Crash immediately before writing the booking under its `S3` operational key.
    BeforeDomainCommit,
    /// Crash immediately after writing the booking under its `S3` key, before returning `Complete` / deleting the form.
    AfterDomainCommitBeforeFormDelete,
    /// Crash inside `on_complete` (after the form was already deleted), before sending the user notification.
    AfterFormDeleteBeforeNotify,
}

/// Outbound message sink recording every prompt, hint, and confirmation sent by the bot.
#[derive(Clone, Default)]
pub struct OutboundLog(Arc<Mutex<Vec<String>>>);

impl OutboundLog {
    /// Record an outbound message.
    pub fn send(&self, text: impl Into<String>) {
        self.0.lock().expect("outbound log").push(text.into());
    }

    /// Snapshot recorded messages.
    #[must_use]
    pub fn messages(&self) -> Vec<String> {
        self.0.lock().expect("outbound log").clone()
    }

    /// Drain recorded messages.
    #[must_use]
    pub fn take(&self) -> Vec<String> {
        mem::take(&mut *self.0.lock().expect("outbound log"))
    }
}

/// Shared services handed to restaurant flow step handlers and hooks.
#[derive(Clone)]
pub struct RestaurantServices<B> {
    /// Domain database (`S1` KV + `S3` operational-key ledger).
    pub db: RestaurantDb<B>,
    /// Outbound message recorder (replaces live Telegram HTTP in offline/crash runs).
    pub out: OutboundLog,
    /// Optional crash point armed by OS child-process crash tests.
    pub crash: Option<CrashHook>,
}

impl<B: Clone> RestaurantServices<B> {
    /// Construct restaurant services with no crash hook armed.
    pub const fn new(db: RestaurantDb<B>, out: OutboundLog) -> Self {
        Self {
            db,
            out,
            crash: None,
        }
    }

    /// Arm an OS `abort()` crash boundary for crash-matrix testing.
    #[must_use]
    pub const fn with_crash(mut self, hook: Option<CrashHook>) -> Self {
        self.crash = hook;
        self
    }

    fn maybe_abort(&self, point: CrashHook) {
        if self.crash == Some(point) {
            abort();
        }
    }
}

/// Check bookings list for `(bot_key, session_key)`; prompts unregistered guests to register first.
pub async fn open_bookings_list<B: KeyValueStore + Clone>(
    db: &RestaurantDb<B>,
    bot_key: &str,
    session_key: &str,
    locale: Locale,
) -> Result<String, DbError> {
    if db.profile_for(bot_key, session_key).await?.is_none() {
        return Ok(t(locale, TextKey::RegisterFirst).to_owned());
    }
    let bookings = db.bookings_for(bot_key, session_key).await?;
    if bookings.is_empty() {
        return Ok(match locale {
            Locale::En => "You have no bookings yet.".into(),
            Locale::Ru => "У вас пока нет бронирований.".into(),
        });
    }
    let lines: Vec<String> = bookings
        .iter()
        .map(|b| {
            format!(
                "{} {} ({:?}, {} guests) [{}]",
                b.date, b.time_slot, b.zone, b.guests, b.status
            )
        })
        .collect();
    Ok(lines.join("\n"))
}

// ---------------------------------------------------------------------------
// 1. Guest Registration Flow (`D2` first example)
// ---------------------------------------------------------------------------

/// Refactor-safe wire steps for guest registration.
#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RegistrationStep {
    /// Ask guest name.
    #[step("reg_name")]
    Name,
    /// Ask guest phone number.
    #[step("reg_phone")]
    Phone,
    /// Ask guest email address.
    #[step("reg_email")]
    Email,
    /// Confirm profile creation under an `S3` operational key.
    #[step("reg_confirm")]
    Confirm,
}

/// Persistent form data for guest registration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistrationData {
    /// Selected UI locale.
    pub locale: Locale,
    /// Validated guest name.
    pub name: Option<String>,
    /// Validated guest phone.
    pub phone: Option<String>,
    /// Validated guest email.
    pub email: Option<String>,
}

/// Validate a guest phone string (optional leading `+`, digits/spaces/hyphens, at least 7 digits).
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

fn add_registration_text_steps<B>(
    builder: FlowBuilder<
        RegistrationStep,
        RegistrationData,
        RestaurantServices<B>,
        RestaurantError,
        GuestProfile,
    >,
) -> FlowBuilder<
    RegistrationStep,
    RegistrationData,
    RestaurantServices<B>,
    RestaurantError,
    GuestProfile,
>
where
    B: KeyValueStore + Clone + 'static,
{
    let name_step = TextStep::validated(
        |svc: &RestaurantServices<B>, inst: &FlowInstance<RegistrationData>| {
            let msg = t(inst.data.locale, TextKey::AskName);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |raw| {
            let trimmed = raw.trim();
            if trimmed.chars().count() >= 2 && !trimmed.starts_with('/') {
                Ok(trimmed.to_owned())
            } else {
                Err("invalid_name".into())
            }
        },
        |data: &mut RegistrationData, name| data.name = Some(name),
        RegistrationStep::Phone,
    )
    .on_hint(|svc: &RestaurantServices<B>, inst, _, _| {
        let hint = t(inst.data.locale, TextKey::InvalidName);
        Box::pin(async move {
            svc.out.send(hint);
            Ok(())
        })
    })
    .build::<GuestProfile>();

    let phone_step = TextStep::validated(
        |svc: &RestaurantServices<B>, inst: &FlowInstance<RegistrationData>| {
            let msg = t(inst.data.locale, TextKey::AskPhone);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |raw| validate_phone(raw).ok_or_else(|| "invalid_phone".into()),
        |data: &mut RegistrationData, phone| data.phone = Some(phone),
        RegistrationStep::Email,
    )
    .on_hint(|svc: &RestaurantServices<B>, inst, _, _| {
        let hint = t(inst.data.locale, TextKey::InvalidPhone);
        Box::pin(async move {
            svc.out.send(hint);
            Ok(())
        })
    })
    .build::<GuestProfile>();

    let email_step = TextStep::validated(
        |svc: &RestaurantServices<B>, inst: &FlowInstance<RegistrationData>| {
            let msg = t(inst.data.locale, TextKey::AskEmail);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |raw| {
            let trimmed = raw.trim();
            if is_valid_email(trimmed) {
                Ok(trimmed.to_owned())
            } else {
                Err("invalid_email".into())
            }
        },
        |data: &mut RegistrationData, email| data.email = Some(email),
        RegistrationStep::Confirm,
    )
    .on_hint(|svc: &RestaurantServices<B>, inst, _, _| {
        let hint = t(inst.data.locale, TextKey::InvalidEmail);
        Box::pin(async move {
            svc.out.send(hint);
            Ok(())
        })
    })
    .build::<GuestProfile>();

    builder
        .step(RegistrationStep::Name, name_step)
        .step(RegistrationStep::Phone, phone_step)
        .step(RegistrationStep::Email, email_step)
}

/// Build the persistent restaurant guest registration [`Flow`].
pub fn registration_flow<B>()
-> Flow<RegistrationStep, RegistrationData, RestaurantServices<B>, RestaurantError, GuestProfile>
where
    B: KeyValueStore + Clone + 'static,
{
    let confirm_step = callback_step(
        Some("reg:".into()),
        Some(300_000),
        |svc: &RestaurantServices<B>, inst: &FlowInstance<RegistrationData>| {
            let msg = t(inst.data.locale, TextKey::ConfirmRegistration);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |svc: &RestaurantServices<B>, inst: FlowInstance<RegistrationData>, _cb_id, payload| {
            Box::pin(async move {
                if payload == "reg:cancel" {
                    return Ok(StepDecision::cancel_with_message(
                        inst,
                        t(Locale::En, TextKey::Cancelled),
                    ));
                }
                if payload != "reg:confirm" {
                    return Ok(StepDecision::wait(inst, WaitKind::callback_prefix("reg:")));
                }
                let profile = GuestProfile {
                    bot_key: inst.bot_key.clone(),
                    session_key: inst.session_key.clone(),
                    operation_key: format!("profile:{}:{}", inst.bot_key, inst.session_key),
                    name: inst
                        .data
                        .name
                        .clone()
                        .ok_or(RestaurantError::Incomplete("name"))?,
                    phone: inst
                        .data
                        .phone
                        .clone()
                        .ok_or(RestaurantError::Incomplete("phone"))?,
                    email: inst
                        .data
                        .email
                        .clone()
                        .ok_or(RestaurantError::Incomplete("email"))?,
                    locale: inst.data.locale,
                };
                // Commit profile under unique `S3` operational key BEFORE returning `Complete` (`AC-D2.6`).
                let (committed, _existed) = svc.db.commit_profile_once(&profile).await?;
                Ok(StepDecision::complete(inst, committed))
            })
        },
    );

    add_registration_text_steps(
        Flow::builder("restaurant_register", RegistrationStep::Name).ttl_ms(1_800_000),
    )
    .step(RegistrationStep::Confirm, confirm_step)
    .on_complete(|svc: &RestaurantServices<B>, inst, _| {
        let msg = t(inst.data.locale, TextKey::RegistrationComplete);
        Box::pin(async move {
            svc.out.send(msg);
            Ok(())
        })
    })
    .on_cancel(|svc: &RestaurantServices<B>, inst, _| {
        let msg = t(inst.data.locale, TextKey::Cancelled);
        Box::pin(async move {
            svc.out.send(msg);
            Ok(())
        })
    })
    .on_timeout(|svc: &RestaurantServices<B>, inst| {
        let msg = t(inst.data.locale, TextKey::Expired);
        Box::pin(async move {
            svc.out.send(msg);
            Ok(())
        })
    })
    .build()
    .expect("static registration flow definition is valid")
}

// ---------------------------------------------------------------------------
// 2. Table Booking Flow (`AC-D2.6` crash boundaries + `S3` commit before complete)
// ---------------------------------------------------------------------------

/// Refactor-safe wire steps for table booking.
#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BookingStep {
    /// Ask date (`YYYY-MM-DD`).
    #[step("book_date")]
    Date,
    /// Ask time slot (`HH:MM`).
    #[step("book_time")]
    Time,
    /// Ask guest count (`1..=12`).
    #[step("book_guests")]
    Guests,
    /// Ask seating zone.
    #[step("book_zone")]
    Zone,
    /// Confirm booking (writes under unique `S3` key BEFORE returning `Complete`).
    #[step("book_confirm")]
    Confirm,
}

/// Persistent form data for table booking.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookingData {
    /// Selected UI locale.
    pub locale: Locale,
    /// Guest name from registered profile.
    pub guest_name: String,
    /// Validated booking date (`YYYY-MM-DD`).
    pub date: Option<String>,
    /// Validated booking time (`HH:MM`).
    pub time_slot: Option<String>,
    /// Validated guest count (`1..=12`).
    pub guests: Option<u8>,
    /// Validated seating zone.
    pub zone: Option<Zone>,
}

/// Validate `YYYY-MM-DD` date string.
#[must_use]
pub fn validate_date(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 3 || parts[0].len() != 4 || parts[1].len() != 2 || parts[2].len() != 2 {
        return None;
    }
    let _year: u16 = parts[0].parse().ok()?;
    let month: u8 = parts[1].parse().ok()?;
    let day: u8 = parts[2].parse().ok()?;
    ((1..=12).contains(&month) && (1..=31).contains(&day)).then(|| trimmed.to_owned())
}

/// Validate 24h `HH:MM` time string.
#[must_use]
pub fn validate_time(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let (h, m) = trimmed.split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let hour: u8 = h.parse().ok()?;
    let minute: u8 = m.parse().ok()?;
    (hour < 24 && minute < 60).then(|| trimmed.to_owned())
}

/// Deterministic `S3` operational key for one booking flow instance.
#[must_use]
pub fn booking_operation_key(instance_id: &str) -> String {
    format!("booking_op:{instance_id}")
}

async fn booking_confirm_step<B: KeyValueStore + Clone + 'static>(
    svc: &RestaurantServices<B>,
    inst: FlowInstance<BookingData>,
) -> Result<StepDecision<BookingStep, BookingData, BookingRecord>, RestaurantError> {
    match inst.input().clone() {
        WaitInput::Pending => {
            svc.out.send(t(inst.data.locale, TextKey::ConfirmBooking));
            Ok(StepDecision::wait_with_timeout(
                inst,
                WaitKind::callback_prefix("book:"),
                120_000,
            ))
        }
        WaitInput::Callback { data, .. } if data == "book:cancel" => Ok(
            StepDecision::cancel_with_message(inst, t(Locale::En, TextKey::Cancelled)),
        ),
        WaitInput::Callback { data, .. } if data == "book:confirm" => {
            let op_key = booking_operation_key(&inst.instance_id);
            let record = BookingRecord {
                booking_id: inst.instance_id.clone(),
                operation_key: op_key,
                bot_key: inst.bot_key.clone(),
                session_key: inst.session_key.clone(),
                guest_name: inst.data.guest_name.clone(),
                date: inst
                    .data
                    .date
                    .clone()
                    .ok_or(RestaurantError::Incomplete("date"))?,
                time_slot: inst
                    .data
                    .time_slot
                    .clone()
                    .ok_or(RestaurantError::Incomplete("time_slot"))?,
                guests: inst
                    .data
                    .guests
                    .ok_or(RestaurantError::Incomplete("guests"))?,
                zone: inst.data.zone.ok_or(RestaurantError::Incomplete("zone"))?,
                status: "confirmed".into(),
            };

            // Crash boundary 1: before S3 domain commit.
            svc.maybe_abort(CrashHook::BeforeDomainCommit);

            // Persist booking under unique S3 operation key BEFORE returning Complete (`AC-D2.6`).
            let (committed, _existed) = svc.db.commit_booking_once(&record).await?;

            // Crash boundary 2: after S3 domain commit, before deleting the flow form.
            svc.maybe_abort(CrashHook::AfterDomainCommitBeforeFormDelete);

            Ok(StepDecision::complete(inst, committed))
        }
        _ => Ok(StepDecision::wait_with_timeout(
            inst,
            WaitKind::callback_prefix("book:"),
            120_000,
        )),
    }
}

fn add_booking_text_steps<B>(
    builder: FlowBuilder<
        BookingStep,
        BookingData,
        RestaurantServices<B>,
        RestaurantError,
        BookingRecord,
    >,
) -> FlowBuilder<BookingStep, BookingData, RestaurantServices<B>, RestaurantError, BookingRecord>
where
    B: KeyValueStore + Clone + 'static,
{
    let date_step = TextStep::validated(
        |svc: &RestaurantServices<B>, inst: &FlowInstance<BookingData>| {
            let msg = t(inst.data.locale, TextKey::AskDate);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |raw| validate_date(raw).ok_or_else(|| "invalid_date".into()),
        |data: &mut BookingData, d| data.date = Some(d),
        BookingStep::Time,
    )
    .on_hint(|svc: &RestaurantServices<B>, inst, _, _| {
        let hint = t(inst.data.locale, TextKey::InvalidDate);
        Box::pin(async move {
            svc.out.send(hint);
            Ok(())
        })
    })
    .build::<BookingRecord>();

    let time_step = TextStep::validated(
        |svc: &RestaurantServices<B>, inst: &FlowInstance<BookingData>| {
            let msg = t(inst.data.locale, TextKey::AskTime);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |raw| validate_time(raw).ok_or_else(|| "invalid_time".into()),
        |data: &mut BookingData, slot| data.time_slot = Some(slot),
        BookingStep::Guests,
    )
    .on_hint(|svc: &RestaurantServices<B>, inst, _, _| {
        let hint = t(inst.data.locale, TextKey::InvalidTime);
        Box::pin(async move {
            svc.out.send(hint);
            Ok(())
        })
    })
    .build::<BookingRecord>();

    let guests_step = TextStep::validated(
        |svc: &RestaurantServices<B>, inst: &FlowInstance<BookingData>| {
            let msg = t(inst.data.locale, TextKey::AskGuests);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |raw| {
            parse_bounded_number::<u8>(raw, Some(&1), Some(&12))
                .ok_or_else(|| "invalid_guests".into())
        },
        |data: &mut BookingData, count| data.guests = Some(count),
        BookingStep::Zone,
    )
    .on_hint(|svc: &RestaurantServices<B>, inst, _, _| {
        let hint = t(inst.data.locale, TextKey::InvalidGuests);
        Box::pin(async move {
            svc.out.send(hint);
            Ok(())
        })
    })
    .build::<BookingRecord>();

    let zone_step = TextStep::validated(
        |svc: &RestaurantServices<B>, inst: &FlowInstance<BookingData>| {
            let msg = t(inst.data.locale, TextKey::AskZone);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        },
        |raw| Zone::parse(raw).ok_or_else(|| "invalid_zone".into()),
        |data: &mut BookingData, z| data.zone = Some(z),
        BookingStep::Confirm,
    )
    .on_hint(|svc: &RestaurantServices<B>, inst, _, _| {
        let hint = t(inst.data.locale, TextKey::InvalidZone);
        Box::pin(async move {
            svc.out.send(hint);
            Ok(())
        })
    })
    .build::<BookingRecord>();

    builder
        .step(BookingStep::Date, date_step)
        .step(BookingStep::Time, time_step)
        .step(BookingStep::Guests, guests_step)
        .step(BookingStep::Zone, zone_step)
}

/// Build the persistent restaurant table booking [`Flow`] with `S3` domain commit before completion.
pub fn booking_flow<B>()
-> Flow<BookingStep, BookingData, RestaurantServices<B>, RestaurantError, BookingRecord>
where
    B: KeyValueStore + Clone + 'static,
{
    add_booking_text_steps(Flow::builder("restaurant_booking", BookingStep::Date).ttl_ms(1_800_000))
        .step(BookingStep::Confirm, |svc: &RestaurantServices<B>, inst| {
            Box::pin(booking_confirm_step(svc, inst))
        })
        .on_complete(|svc: &RestaurantServices<B>, inst, _| {
            let msg = t(inst.data.locale, TextKey::BookingConfirmed);
            Box::pin(async move {
                // Crash boundary 3: form is already deleted; crash before sending notification.
                svc.maybe_abort(CrashHook::AfterFormDeleteBeforeNotify);
                svc.out.send(msg);
                Ok(())
            })
        })
        .on_cancel(|svc: &RestaurantServices<B>, inst, _| {
            let msg = t(inst.data.locale, TextKey::Cancelled);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        })
        .on_timeout(|svc: &RestaurantServices<B>, inst| {
            let msg = t(inst.data.locale, TextKey::Expired);
            Box::pin(async move {
                svc.out.send(msg);
                Ok(())
            })
        })
        .build()
        .expect("static booking flow definition is valid")
}
