//! Bilingual RU/EN localization catalog stub for the restaurant example (`D2`, ready for `E3`).

use serde::{Deserialize, Serialize};

/// Supported UI locales for the restaurant bot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Locale {
    /// English (default).
    #[default]
    En,
    /// Russian.
    Ru,
}

/// Message keys used by registration, menu browsing, and booking confirmation flows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextKey {
    /// Prompt when an unregistered guest opens the bookings list.
    RegisterFirst,
    /// Registration: ask guest name.
    AskName,
    /// Registration: invalid guest name hint.
    InvalidName,
    /// Registration: ask guest phone.
    AskPhone,
    /// Registration: invalid phone hint.
    InvalidPhone,
    /// Registration: ask guest email.
    AskEmail,
    /// Registration: invalid email hint.
    InvalidEmail,
    /// Registration: ask confirmation.
    ConfirmRegistration,
    /// Registration completed notification.
    RegistrationComplete,
    /// Booking: ask date.
    AskDate,
    /// Booking: invalid date hint.
    InvalidDate,
    /// Booking: ask time slot.
    AskTime,
    /// Booking: invalid time hint.
    InvalidTime,
    /// Booking: ask guest count.
    AskGuests,
    /// Booking: invalid guest count hint.
    InvalidGuests,
    /// Booking: ask seating zone.
    AskZone,
    /// Booking: invalid zone hint.
    InvalidZone,
    /// Booking: ask confirmation.
    ConfirmBooking,
    /// Booking confirmed notification.
    BookingConfirmed,
    /// Booking or registration cancelled.
    Cancelled,
    /// Flow expired via timeout.
    Expired,
    /// Dish removed from menu between renders.
    DishNotFound,
}

/// Resolve a static localized message for `(locale, key)`.
#[must_use]
pub const fn t(locale: Locale, key: TextKey) -> &'static str {
    match (locale, key) {
        (Locale::En, TextKey::RegisterFirst) => {
            "Please register first with /register before viewing bookings."
        }
        (Locale::Ru, TextKey::RegisterFirst) => {
            "Сначала зарегистрируйтесь через /register, чтобы видеть бронирования."
        }
        (Locale::En, TextKey::AskName) => "Welcome! What is your name?",
        (Locale::Ru, TextKey::AskName) => "Добро пожаловать! Как вас зовут?",
        (Locale::En, TextKey::InvalidName) => "Please enter a name of at least 2 characters.",
        (Locale::Ru, TextKey::InvalidName) => "Введите имя длиной не менее 2 символов.",
        (Locale::En, TextKey::AskPhone) => "Enter your phone number (e.g. +15551234567):",
        (Locale::Ru, TextKey::AskPhone) => "Введите номер телефона (например +79991234567):",
        (Locale::En, TextKey::InvalidPhone) => "Invalid phone number. Include at least 7 digits.",
        (Locale::Ru, TextKey::InvalidPhone) => "Неверный номер телефона. Нужно не менее 7 цифр.",
        (Locale::En, TextKey::AskEmail) => "Enter your email address:",
        (Locale::Ru, TextKey::AskEmail) => "Введите ваш email:",
        (Locale::En, TextKey::InvalidEmail) => "Invalid email address. Please try again.",
        (Locale::Ru, TextKey::InvalidEmail) => "Некорректный email. Попробуйте ещё раз.",
        (Locale::En, TextKey::ConfirmRegistration) => "Confirm your registration?",
        (Locale::Ru, TextKey::ConfirmRegistration) => "Подтвердить регистрацию?",
        (Locale::En, TextKey::RegistrationComplete) => "Registration complete!",
        (Locale::Ru, TextKey::RegistrationComplete) => "Регистрация завершена!",
        (Locale::En, TextKey::AskDate) => "Enter booking date (YYYY-MM-DD):",
        (Locale::Ru, TextKey::AskDate) => "Введите дату бронирования (ГГГГ-ММ-ДД):",
        (Locale::En, TextKey::InvalidDate) => "Use format YYYY-MM-DD (e.g. 2026-12-31).",
        (Locale::Ru, TextKey::InvalidDate) => {
            "Используйте формат ГГГГ-ММ-ДД (например 2026-12-31)."
        }
        (Locale::En, TextKey::AskTime) => "Enter time slot (HH:MM):",
        (Locale::Ru, TextKey::AskTime) => "Введите время (ЧЧ:ММ):",
        (Locale::En, TextKey::InvalidTime) => "Use 24h format HH:MM (e.g. 19:30).",
        (Locale::Ru, TextKey::InvalidTime) => "Используйте формат ЧЧ:ММ (например 19:30).",
        (Locale::En, TextKey::AskGuests) => "How many guests? (1-12)",
        (Locale::Ru, TextKey::AskGuests) => "Сколько гостей? (1-12)",
        (Locale::En, TextKey::InvalidGuests) => "Please enter a number from 1 to 12.",
        (Locale::Ru, TextKey::InvalidGuests) => "Введите число от 1 до 12.",
        (Locale::En, TextKey::AskZone) => "Choose seating zone (terrace, hall, vip):",
        (Locale::Ru, TextKey::AskZone) => "Выберите зону (terrace, hall, vip):",
        (Locale::En, TextKey::InvalidZone) => "Unknown zone. Pick terrace, hall, or vip.",
        (Locale::Ru, TextKey::InvalidZone) => "Неизвестная зона. Выберите terrace, hall или vip.",
        (Locale::En, TextKey::ConfirmBooking) => "Confirm this table booking?",
        (Locale::Ru, TextKey::ConfirmBooking) => "Подтвердить бронирование столика?",
        (Locale::En, TextKey::BookingConfirmed) => "Your table is booked!",
        (Locale::Ru, TextKey::BookingConfirmed) => "Ваш столик забронирован!",
        (Locale::En, TextKey::Cancelled) => "Action cancelled.",
        (Locale::Ru, TextKey::Cancelled) => "Действие отменено.",
        (Locale::En, TextKey::Expired) => "Session expired. Start again whenever you're ready.",
        (Locale::Ru, TextKey::Expired) => {
            "Время ожидания истекло. Начните заново, когда будете готовы."
        }
        (Locale::En, TextKey::DishNotFound) => {
            "This dish is no longer on the menu. Return to the category list."
        }
        (Locale::Ru, TextKey::DishNotFound) => {
            "Это блюдо больше недоступно в меню. Вернитесь к списку категории."
        }
    }
}
