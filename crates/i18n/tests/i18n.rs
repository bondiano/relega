//! Integration tests for localization catalogs, fallback chains, pluralization,
//! turn-scope isolation, and optional Telegram command localization.

use std::fs;
use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use pretty_assertions::assert_eq;
use relega_core::bot::{Actor, Bot, Change, Context, Plugin, Program};
use relega_core::router::Routable;
use relega_core::scope::TurnScope;
use relega_i18n::{
    Catalog, I18nError, PluralCategory, current_locale, enter_scope, leave_scope, plural_category,
    t_in, tn_in,
};
use relega_testing::complete;
use tempfile::tempdir;

#[test]
fn loads_memory_json_toml_and_dir_with_collision_and_path_diagnostics() {
    let mem_entries = [
        ("greeting", "Hello, {name}!"),
        ("cart.title", "Your cart"),
        ("empty_note", ""),
    ];
    let json_doc = r#"{
        "greeting": "Hello, {name}!",
        "cart": { "title": "Your cart" },
        "empty_note": ""
    }"#;
    let toml_doc = r#"
greeting = "Hello, {name}!"
empty_note = ""

[cart]
title = "Your cart"
"#;

    let mut from_mem = Catalog::new("en");
    from_mem.add_locale("en", mem_entries).expect("mem");

    let mut from_json = Catalog::new("en");
    from_json.add_json("en", json_doc).expect("json");

    let mut from_toml = Catalog::new("en");
    from_toml.add_toml("en", toml_doc).expect("toml");

    let dir = tempdir().expect("tempdir");
    let en_path = dir.path().join("en.toml");
    let ru_path = dir.path().join("ru.json");
    fs::write(&en_path, toml_doc).expect("write en.toml");
    fs::write(
        &ru_path,
        r#"{"greeting": "Привет, {name}!", "cart": {"title": "Ваша корзина"}, "empty_note": ""}"#,
    )
    .expect("write ru.json");
    let mut from_dir = Catalog::new("en");
    from_dir.load_dir(dir.path()).expect("load dir");

    for cat in [&from_mem, &from_json, &from_toml, &from_dir] {
        assert_eq!(
            cat.translate("en", "greeting", &[("name", "Alice")]),
            "Hello, Alice!"
        );
        assert_eq!(cat.translate("en", "cart.title", &[]), "Your cart");
        // Empty translation is valid and must NOT fall back to the key!
        assert_eq!(cat.translate("en", "empty_note", &[]), "");
    }
    assert_eq!(
        from_dir.translate("ru", "greeting", &[("name", "Алиса")]),
        "Привет, Алиса!"
    );

    // Explicit `merge_locale` overrides cleanly, while `add_locale` reports collision.
    let mut coll = from_mem.clone();
    let err = coll
        .add_locale("en", [("cart.title", "Dup")])
        .expect_err("key collision");
    assert!(matches!(err, I18nError::KeyCollision { ref key, .. } if key == "cart.title"));
    assert_eq!(err.key(), Some("cart.title"));
    coll.merge_locale("en", [("cart.title", "Updated cart")]);
    assert_eq!(coll.translate("en", "cart.title", &[]), "Updated cart");

    // Key vs nested table collision inside one JSON file reports path and key.
    let bad_dir = tempdir().expect("bad_dir");
    let collide_json = bad_dir.path().join("en.json");
    fs::write(&collide_json, r#"{"a.b": "flat", "a": {"b": "nested"}}"#).expect("write");
    let mut c = Catalog::new("en");
    let err = c.add_json_file("en", &collide_json).expect_err("collide");
    assert_eq!(err.path(), Some(collide_json.as_path()));
    assert_eq!(err.key(), Some("a.b"));

    // Corrupted TOML file reports path.
    let broken_toml = bad_dir.path().join("broken.toml");
    fs::write(&broken_toml, "greeting = [unterminated").expect("write");
    let err = c.add_toml_file("en", &broken_toml).expect_err("corrupt");
    assert_eq!(err.path(), Some(broken_toml.as_path()));

    // Directory locale collision (`en.toml` + `en.json`) reports file path.
    let dup_dir = tempdir().expect("dup_dir");
    fs::write(dup_dir.path().join("en.json"), r#"{"a": "1"}"#).expect("write");
    fs::write(dup_dir.path().join("en.toml"), "a = \"2\"\n").expect("write");
    let mut dup_cat = Catalog::new("en");
    let err = dup_cat.load_dir(dup_dir.path()).expect_err("locale clash");
    assert!(matches!(err, I18nError::LocaleCollision { ref locale, .. } if locale == "en"));
    assert!(err.path().is_some());

    // Non-scalar array leaf reports file path + key.
    let arr_toml = bad_dir.path().join("arr.toml");
    fs::write(&arr_toml, "items = [\"a\", \"b\"]\n").expect("write");
    let err = c.add_toml_file("en", &arr_toml).expect_err("array");
    assert_eq!(err.path(), Some(arr_toml.as_path()));
    assert_eq!(err.key(), Some("items"));
}

#[test]
fn resolution_fallback_chain_cycles_and_zero_leakage() {
    let mut cat = Catalog::new("en");
    cat.add_locale(
        "en",
        [
            ("only_default", "Default text"),
            ("shared", "EN shared"),
            ("region", "EN base"),
        ],
    )
    .expect("en");
    cat.add_locale("en-US", [("region", "US specific")])
        .expect("en-US");
    cat.add_locale("ru", [("shared", "RU shared"), ("slavic", "Из русского")])
        .expect("ru");
    cat.add_locale("be", [("local", "Беларускі")]).expect("be");

    // Cycle in custom fallbacks (`be -> ru -> be`) must terminate deterministically!
    cat.with_fallback("be", ["ru"]);
    cat.with_fallback("ru", ["be"]);

    // Session override beats update language_code beats default.
    assert_eq!(cat.resolve_locale(Some("ru"), Some("en-US")), "ru");
    assert_eq!(cat.resolve_locale(None, Some("en-US")), "en-US");
    assert_eq!(cat.resolve_locale(Some("  "), None), "en");

    // Exact -> base (`en-US -> en`) -> configured fallbacks -> default -> raw key.
    assert_eq!(cat.translate("en-US", "region", &[]), "US specific");
    assert_eq!(cat.translate("en-US", "only_default", &[]), "Default text");
    assert_eq!(cat.translate("en-GB", "shared", &[]), "EN shared");
    assert_eq!(cat.translate("be", "local", &[]), "Беларускі");
    assert_eq!(cat.translate("be", "slavic", &[]), "Из русского");
    assert_eq!(cat.translate("be", "only_default", &[]), "Default text");
    assert_eq!(
        cat.translate("be", "totally.missing", &[]),
        "totally.missing"
    );
    assert_eq!(
        cat.fallback_chain("be"),
        vec!["be".to_owned(), "ru".to_owned(), "en".to_owned()]
    );

    // Zero leakage between two per-update `TurnScope` instances.
    let shared_cat = Arc::new(cat);
    let turn1 = TurnScope::new();
    enter_scope(&turn1, Arc::clone(&shared_cat), "ru");
    assert_eq!(current_locale(&turn1).as_deref(), Some("ru"));
    assert_eq!(t_in(&turn1, "shared", &[]), "RU shared");

    let turn2 = TurnScope::new();
    assert_eq!(current_locale(&turn2), None);
    assert_eq!(t_in(&turn2, "shared", &[]), "shared");
    enter_scope(&turn2, Arc::clone(&shared_cat), "en");
    assert_eq!(t_in(&turn2, "shared", &[]), "EN shared");
    // Turn 1 still sees its own locale; leaving clears it cleanly.
    assert_eq!(t_in(&turn1, "shared", &[]), "RU shared");
    leave_scope(&turn1);
    assert_eq!(current_locale(&turn1), None);
}

#[test]
fn east_slavic_and_english_pluralization() {
    let mut cat = Catalog::new("en");
    cat.add_locale(
        "en",
        [
            ("guests.one", "{count} guest"),
            ("guests.other", "{count} guests"),
            ("fallback_only.other", "{count} items"),
        ],
    )
    .expect("en");
    for loc in ["ru", "uk", "be"] {
        cat.add_locale(
            loc,
            [
                ("guests.one", "{count} гость"),
                ("guests.few", "{count} гостя"),
                ("guests.many", "{count} гостей"),
            ],
        )
        .expect(loc);
    }

    let expected_slavic = [
        (1, PluralCategory::One, "1 гость"),
        (2, PluralCategory::Few, "2 гостя"),
        (5, PluralCategory::Many, "5 гостей"),
        (11, PluralCategory::Many, "11 гостей"),
        (21, PluralCategory::One, "21 гость"),
        (22, PluralCategory::Few, "22 гостя"),
        (25, PluralCategory::Many, "25 гостей"),
    ];
    for loc in ["ru", "uk", "be"] {
        for (n, expected_cat, expected_text) in expected_slavic {
            assert_eq!(plural_category(loc, n), expected_cat, "{loc} {n}");
            assert_eq!(
                cat.translate_count(loc, "guests", n, &[]),
                expected_text,
                "{loc} {n}"
            );
        }
        // Missing `.many` falls back to `.other` via default locale!
        assert_eq!(cat.translate_count(loc, "fallback_only", 5, &[]), "5 items");
    }

    // English & other locales use baseline English rule (1 -> one, else -> other).
    assert_eq!(cat.translate_count("en", "guests", 1, &[]), "1 guest");
    assert_eq!(cat.translate_count("en", "guests", 2, &[]), "2 guests");
    assert_eq!(cat.translate_count("en", "guests", 0, &[]), "0 guests");
    assert_eq!(plural_category("de", 1), PluralCategory::One);
    assert_eq!(plural_category("de", 2), PluralCategory::Other);
    assert_eq!(cat.translate_count("de", "guests", 2, &[]), "2 guests");

    // Works through TurnScope too.
    let scope = TurnScope::new();
    enter_scope(&scope, Arc::new(cat), "ru");
    assert_eq!(tn_in(&scope, "guests", 22, &[]), "22 гостя");
}

#[derive(Clone, Debug)]
struct WebEvent {
    text: String,
    accept_language: Option<String>,
}

impl Routable for WebEvent {
    type Message = Self;
    fn message(&self) -> Option<&Self::Message> {
        Some(self)
    }
}

#[derive(Clone, Debug, Default)]
struct LocaleSession {
    override_lang: Option<String>,
}

struct WebDeps {
    catalog: Arc<Catalog>,
    rendered: Arc<Mutex<Vec<String>>>,
}

struct WebPlugin;
impl Plugin<LocaleSession, String, WebDeps, WebEvent> for WebPlugin {
    fn handle(
        &self,
        ctx: Context<'_, LocaleSession, WebDeps, WebEvent>,
    ) -> impl Future<Output = Result<Change<LocaleSession>, String>> {
        if let Some(new_lang) = ctx.update.text.strip_prefix("set_lang:") {
            return ready(Ok(Change::Set(LocaleSession {
                override_lang: Some(new_lang.to_owned()),
            })));
        }
        let locale = ctx.deps.catalog.resolve_locale(
            ctx.session.override_lang.as_deref(),
            ctx.update.accept_language.as_deref(),
        );
        enter_scope(&ctx.scope(), Arc::clone(&ctx.deps.catalog), locale);
        let raw = t_in(&ctx.scope(), "prompt", &[("tag", "<script>")]);
        // Browser adapter performs HTML escaping independently of Telegram formatting.
        let browser_escaped = raw.replace('<', "&lt;").replace('>', "&gt;");
        ctx.deps
            .rendered
            .lock()
            .expect("rendered")
            .push(browser_escaped);
        ready(Ok(Change::Handled))
    }
}

#[test]
fn shared_catalog_across_web_and_telegram_plugins_with_session_isolation() {
    let mut catalog = Catalog::new("en");
    catalog
        .add_locale("en", [("prompt", "Confirm {tag}")])
        .expect("en");
    catalog
        .add_locale("ru", [("prompt", "Подтвердить {tag}")])
        .expect("ru");
    let catalog = Arc::new(catalog);

    let web_rendered = Arc::new(Mutex::new(Vec::new()));
    let web_bot = Bot::new(WebDeps {
        catalog: Arc::clone(&catalog),
        rendered: Arc::clone(&web_rendered),
    })
    .plugin(WebPlugin);

    // Two independent web actors (simulating session A switching to RU while session B stays EN).
    let mut actor_a = Actor::new(LocaleSession::default());
    let mut actor_b = Actor::new(LocaleSession::default());

    complete(async {
        let _ = actor_a
            .receive(
                &web_bot,
                &WebEvent {
                    text: "set_lang:ru".into(),
                    accept_language: Some("en".into()),
                },
            )
            .await;

        let _ = actor_a
            .receive(
                &web_bot,
                &WebEvent {
                    text: "show".into(),
                    accept_language: Some("en".into()),
                },
            )
            .await;

        let _ = actor_b
            .receive(
                &web_bot,
                &WebEvent {
                    text: "show".into(),
                    accept_language: Some("en".into()),
                },
            )
            .await;
    });

    assert_eq!(
        *web_rendered.lock().expect("web"),
        vec![
            "Подтвердить &lt;script&gt;".to_owned(),
            "Confirm &lt;script&gt;".to_owned(),
        ]
    );
}

#[test]
fn plural_fallback_uses_candidate_locale_rules_and_prefers_active_other() {
    let mut cat = Catalog::new("en");
    cat.add_locale(
        "en",
        [
            ("guests.one", "{count} guest"),
            ("guests.other", "{count} guests"),
            ("items.one", "{count} item"),
            ("items.other", "{count} items"),
        ],
    )
    .expect("en");
    cat.add_locale("ru", [("hello", "Привет"), ("items.other", "{count} шт.")])
        .expect("ru");
    cat.add_locale("de", [("items.other", "{count} Artikel")])
        .expect("de");

    // `"ru"` lacks `guests.*` and falls back to `"en"`: must use English rules at 21 (`Other`).
    assert_eq!(cat.translate_count("ru", "guests", 21, &[]), "21 guests");
    assert_eq!(cat.translate_count("ru", "guests", 1, &[]), "1 guest");

    // Active locale's `<key>.other` must beat default locale's `<key>.one`.
    assert_eq!(cat.translate_count("de", "items", 1, &[]), "1 Artikel");
    assert_eq!(cat.translate_count("ru", "items", 1, &[]), "1 шт.");
    assert_eq!(cat.translate_count("ru", "items", 21, &[]), "21 шт.");

    // Caller-supplied `"count"` takes precedence over automatic `{count}` binding.
    assert_eq!(
        cat.translate_count("en", "guests", 1000, &[("count", "1,000")]),
        "1,000 guests"
    );
}

#[test]
fn interpolate_handles_nested_and_literal_open_braces() {
    let mut cat = Catalog::new("en");
    cat.add_locale(
        "en",
        [
            ("wrapped", "{{name}}"),
            ("literal_before", "Literal { before {name}"),
            ("multi_open", "a { b { c {name} d"),
            ("unknown_wrapped", "{{unknown}}"),
            ("single_pass", "{name}"),
            ("unclosed", "open { {name"),
        ],
    )
    .expect("en");

    assert_eq!(
        cat.translate("en", "wrapped", &[("name", "Alice")]),
        "{Alice}"
    );
    assert_eq!(
        cat.translate("en", "literal_before", &[("name", "Alice")]),
        "Literal { before Alice"
    );
    assert_eq!(
        cat.translate("en", "multi_open", &[("name", "Alice")]),
        "a { b { c Alice d"
    );
    assert_eq!(
        cat.translate("en", "unknown_wrapped", &[("name", "Alice")]),
        "{{unknown}}"
    );
    assert_eq!(
        cat.translate(
            "en",
            "single_pass",
            &[("name", "{other}"), ("other", "WRONG")]
        ),
        "{other}"
    );
    assert_eq!(
        cat.translate("en", "unclosed", &[("name", "Alice")]),
        "open { {name"
    );
}

#[test]
fn locale_tags_normalize_consistently_across_catalog_and_plurals() {
    let mut cat = Catalog::new("EN");
    assert_eq!(cat.default_locale(), "en");

    cat.add_locale("EN", [("base", "EN base")]).expect("en");
    cat.add_locale("en_US", [("region", "US specific")])
        .expect("en_US");
    cat.add_locale("RU_ru", [("only_ru_region", "РФ")])
        .expect("RU_ru");
    cat.with_fallback("be_BY", ["RU_ru"]);

    assert_eq!(cat.locales(), vec!["en", "en-US", "ru-RU"]);
    assert!(cat.has_locale("en-US"));
    assert!(cat.has_locale("en_US"));
    assert!(cat.has_locale("EN-us"));
    assert!(cat.has_locale("RU-RU"));
    assert!(cat.has_locale("ru_ru"));
    assert!(!cat.has_locale("fr"));

    assert_eq!(cat.resolve_locale(Some("  en_us "), None), "en-US");
    assert_eq!(cat.resolve_locale(None, Some("RU_ru")), "ru-RU");
    assert_eq!(cat.translate("EN-us", "region", &[]), "US specific");
    assert_eq!(cat.translate("en_US", "region", &[]), "US specific");
    assert_eq!(cat.translate("RU-RU", "only_ru_region", &[]), "РФ");

    assert_eq!(
        cat.fallback_chain("EN_us"),
        vec!["en-US".to_owned(), "en".to_owned()]
    );
    assert_eq!(
        cat.fallback_chain("BE-by"),
        vec![
            "be-BY".to_owned(),
            "be".to_owned(),
            "ru-RU".to_owned(),
            "ru".to_owned(),
            "en".to_owned(),
        ]
    );

    assert_eq!(plural_category("RU-RU", 21), PluralCategory::One);
    assert_eq!(plural_category("ru_ru", 22), PluralCategory::Few);
    assert_eq!(plural_category("  UK_ua ", 5), PluralCategory::Many);
    assert_eq!(plural_category("en_US", 21), PluralCategory::Other);

    let err = cat
        .add_locale("EN-us", [("region", "dup")])
        .expect_err("normalized key collision");
    assert!(matches!(
        err,
        I18nError::KeyCollision { ref locale, ref key, .. }
            if locale == "en-US" && key == "region"
    ));

    let scope = TurnScope::new();
    enter_scope(&scope, Arc::new(cat), "en_US");
    assert_eq!(current_locale(&scope).as_deref(), Some("en-US"));
    assert_eq!(t_in(&scope, "region", &[]), "US specific");
}

#[test]
fn load_dir_is_atomic_on_parse_and_collision_errors() {
    // 1. Valid `de.toml` followed by corrupt `en.toml` leaves catalog unchanged.
    let dir = tempdir().expect("tempdir");
    fs::write(dir.path().join("de.toml"), "greeting = \"Hallo\"\n").expect("write de.toml");
    let en_path = dir.path().join("en.toml");
    fs::write(&en_path, "greeting = [unterminated").expect("write corrupt en.toml");

    let mut cat = Catalog::new("en");
    cat.add_locale("en", [("keep", "original")]).expect("en");

    let err = cat.load_dir(dir.path()).expect_err("corrupt file");
    assert!(matches!(err, I18nError::Parse { .. }));
    assert_eq!(err.path(), Some(en_path.as_path()));
    assert!(!cat.has_locale("de"));
    assert_eq!(cat.locales(), vec!["en"]);
    assert_eq!(cat.translate("en", "keep", &[]), "original");

    // 2. Valid `de.toml` + `en.toml` colliding with an existing key leaves catalog unchanged.
    let collide_dir = tempdir().expect("collide_dir");
    fs::write(collide_dir.path().join("de.toml"), "greeting = \"Hallo\"\n").expect("write de.toml");
    fs::write(collide_dir.path().join("en.toml"), "keep = \"override\"\n").expect("write en.toml");

    let err = cat.load_dir(collide_dir.path()).expect_err("key collision");
    assert!(matches!(
        err,
        I18nError::KeyCollision { ref locale, ref key, .. }
            if locale == "en" && key == "keep"
    ));
    assert!(!cat.has_locale("de"));
    assert_eq!(cat.translate("en", "keep", &[]), "original");

    // 3. Normalized filename collision (`en-us.json` + `en_US.toml`) rolls back `de.toml` too.
    let norm_dir = tempdir().expect("norm_dir");
    fs::write(norm_dir.path().join("de.toml"), "greeting = \"Hallo\"\n").expect("write de.toml");
    fs::write(norm_dir.path().join("en-us.json"), r#"{"a": "1"}"#).expect("write en-us.json");
    fs::write(norm_dir.path().join("en_US.toml"), "b = \"2\"\n").expect("write en_US.toml");

    let err = cat
        .load_dir(norm_dir.path())
        .expect_err("normalized locale collision");
    assert!(matches!(err, I18nError::LocaleCollision { ref locale, .. } if locale == "en-US"));
    assert!(!cat.has_locale("de"));
    assert!(!cat.has_locale("en-US"));
}

#[cfg(unix)]
#[test]
fn load_dir_rejects_broken_and_escaping_symlinks_atomically() {
    use std::os::unix::fs::symlink;

    // 1. Broken symlink alongside valid `de.toml` fails and rolls back `de.toml`.
    let broken_dir = tempdir().expect("broken_dir");
    fs::write(broken_dir.path().join("de.toml"), "greeting = \"Hallo\"\n").expect("write de.toml");
    let broken_link = broken_dir.path().join("ru.toml");
    symlink(broken_dir.path().join("missing.toml"), &broken_link).expect("symlink broken");

    let mut cat = Catalog::new("en");
    let err = cat
        .load_dir(broken_dir.path())
        .expect_err("broken symlink must fail");
    assert!(matches!(err, I18nError::File { .. }));
    assert_eq!(err.path(), Some(broken_link.as_path()));
    assert!(!cat.has_locale("de"));

    // 2. Symlink pointing outside the locale directory fails and rolls back `de.toml`.
    let outside_dir = tempdir().expect("outside_dir");
    let secret_file = outside_dir.path().join("secret.toml");
    fs::write(&secret_file, "secret = \"nope\"\n").expect("write outside");

    let escape_dir = tempdir().expect("escape_dir");
    fs::write(escape_dir.path().join("de.toml"), "greeting = \"Hallo\"\n").expect("write de.toml");
    let escape_link = escape_dir.path().join("ru.toml");
    symlink(&secret_file, &escape_link).expect("symlink outside");

    let err = cat
        .load_dir(escape_dir.path())
        .expect_err("escaping symlink must fail");
    assert!(matches!(err, I18nError::InvalidStructure { .. }));
    assert_eq!(err.path(), Some(escape_link.as_path()));
    assert!(!cat.has_locale("de"));

    // 3. Valid in-directory symlink loads cleanly.
    let valid_dir = tempdir().expect("valid_dir");
    let en_file = valid_dir.path().join("en.toml");
    fs::write(&en_file, "greeting = \"Hello\"\n").expect("write en.toml");
    symlink(&en_file, valid_dir.path().join("en-GB.toml")).expect("symlink in-dir");

    cat.load_dir(valid_dir.path()).expect("in-dir symlink");
    assert_eq!(cat.translate("en-GB", "greeting", &[]), "Hello");
}

#[cfg(feature = "telegram")]
mod telegram_tests {
    use std::future::{Future, ready};
    use std::sync::{Arc, Mutex};

    use pretty_assertions::assert_eq;
    use relega_core::bot::{Actor, Bot, Change, Context, Plugin, Program};
    use relega_core::format::StyledText;
    use relega_i18n::telegram::{
        build_set_my_commands, build_set_my_commands_for_locale, resolve_telegram_locale,
        user_language_code,
    };
    use relega_i18n::{Catalog, enter_scope, t_in};
    use relega_telegram_types::model::Update;
    use relega_testing::complete;
    use serde_json::json;

    use super::{LocaleSession, WebDeps, WebEvent, WebPlugin};

    struct TgDeps {
        catalog: Arc<Catalog>,
        rendered: Arc<Mutex<Vec<String>>>,
    }

    struct TgPlugin;

    impl Plugin<LocaleSession, String, TgDeps, Update> for TgPlugin {
        fn handle(
            &self,
            ctx: Context<'_, LocaleSession, TgDeps, Update>,
        ) -> impl Future<Output = Result<Change<LocaleSession>, String>> {
            if let Some(new_lang) = ctx
                .update
                .message
                .as_deref()
                .and_then(|m| m.text.as_deref())
                .and_then(|t| t.strip_prefix("/lang "))
            {
                return ready(Ok(Change::Set(LocaleSession {
                    override_lang: Some(new_lang.to_owned()),
                })));
            }
            let locale = resolve_telegram_locale(
                &ctx.deps.catalog,
                ctx.session.override_lang.as_deref(),
                ctx.update,
            );
            enter_scope(&ctx.scope(), Arc::clone(&ctx.deps.catalog), locale);
            let raw = t_in(&ctx.scope(), "prompt", &[("tag", "<script>")]);
            // Telegram adapter uses StyledText HTML formatting independently of Web escaping.
            let tg_html = StyledText::new().bold(raw).to_html();
            ctx.deps.rendered.lock().expect("tg").push(tg_html);
            ready(Ok(Change::Handled))
        }
    }

    fn make_tg_update(update_id: i64, lang: &str, text: &str) -> Update {
        serde_json::from_value(json!({
            "update_id": update_id,
            "message": {
                "message_id": update_id,
                "date": 0,
                "chat": {"id": 42, "type": "private"},
                "from": {"id": 42, "is_bot": false, "first_name": "Ivan", "language_code": lang},
                "text": text
            }
        }))
        .expect("telegram update")
    }

    #[test]
    fn telegram_plugin_and_set_my_commands() {
        let mut catalog = Catalog::new("en");
        catalog
            .add_locale("en", [("prompt", "Confirm {tag}")])
            .expect("en");
        catalog
            .add_locale("ru", [("prompt", "Подтвердить {tag}")])
            .expect("ru");
        let catalog = Arc::new(catalog);

        let tg_rendered = Arc::new(Mutex::new(Vec::new()));
        let tg_bot = Bot::new(TgDeps {
            catalog,
            rendered: Arc::clone(&tg_rendered),
        })
        .plugin(TgPlugin);

        let upd = make_tg_update(10, "ru", "show");
        assert_eq!(user_language_code(&upd), Some("ru"));

        let mut tg_actor_ru = Actor::new(LocaleSession::default());
        let mut tg_actor_en = Actor::new(LocaleSession {
            override_lang: Some("en".into()),
        });
        complete(async {
            let _ = tg_actor_ru.receive(&tg_bot, &upd).await;
            let _ = tg_actor_en.receive(&tg_bot, &upd).await;
        });

        assert_eq!(
            *tg_rendered.lock().expect("tg"),
            vec![
                "<b>Подтвердить &lt;script&gt;</b>".to_owned(),
                "<b>Confirm &lt;script&gt;</b>".to_owned(),
            ]
        );

        let mut cmd_cat = Catalog::new("en");
        cmd_cat
            .add_locale("en", [("commands.book", "Book a table")])
            .expect("en");
        cmd_cat
            .add_locale("ru", [("commands.book", "Забронировать столик")])
            .expect("ru");
        let cmds = build_set_my_commands(
            &cmd_cat,
            &[("book", "Fallback book"), ("help", "Show help")],
            "commands.",
            None,
        );
        // Default (no language_code) + "en" + "ru" = 3 requests.
        assert_eq!(cmds.len(), 3);
        assert_eq!(cmds[0].language_code, None);
        assert_eq!(cmds[0].commands[0].description, "Book a table");
        assert_eq!(cmds[0].commands[1].description, "Show help");
        assert_eq!(cmds[2].language_code.as_deref(), Some("ru"));
        assert_eq!(cmds[2].commands[0].description, "Забронировать столик");
        assert_eq!(cmds[2].commands[1].description, "Show help");
    }

    #[test]
    fn combined_telegram_and_web_plugins_share_catalog_with_session_isolation() {
        let mut catalog = Catalog::new("en");
        catalog
            .add_locale("en", [("prompt", "Confirm {tag}")])
            .expect("en");
        catalog
            .add_locale("ru", [("prompt", "Подтвердить {tag}")])
            .expect("ru");
        let shared_catalog = Arc::new(catalog);

        let tg_rendered = Arc::new(Mutex::new(Vec::new()));
        let tg_bot = Bot::new(TgDeps {
            catalog: Arc::clone(&shared_catalog),
            rendered: Arc::clone(&tg_rendered),
        })
        .plugin(TgPlugin);

        let web_rendered = Arc::new(Mutex::new(Vec::new()));
        let web_bot = Bot::new(WebDeps {
            catalog: Arc::clone(&shared_catalog),
            rendered: Arc::clone(&web_rendered),
        })
        .plugin(WebPlugin);

        let mut tg_actor = Actor::new(LocaleSession::default());
        let mut web_actor = Actor::new(LocaleSession::default());

        complete(async {
            // 1. Both channels start with `"en"` and render `"prompt"`.
            let _ = tg_actor
                .receive(&tg_bot, &make_tg_update(1, "en", "show"))
                .await;
            let _ = web_actor
                .receive(
                    &web_bot,
                    &WebEvent {
                        text: "show".into(),
                        accept_language: Some("en".into()),
                    },
                )
                .await;

            // 2. Switch Telegram session to `"ru"`; Web session stays `"en"`.
            let _ = tg_actor
                .receive(&tg_bot, &make_tg_update(2, "en", "/lang ru"))
                .await;
            let _ = tg_actor
                .receive(&tg_bot, &make_tg_update(3, "en", "show"))
                .await;
            let _ = web_actor
                .receive(
                    &web_bot,
                    &WebEvent {
                        text: "show".into(),
                        accept_language: Some("en".into()),
                    },
                )
                .await;

            // 3. Switch Web to `"ru"` and Telegram to `"en"`; sessions stay isolated.
            let _ = web_actor
                .receive(
                    &web_bot,
                    &WebEvent {
                        text: "set_lang:ru".into(),
                        accept_language: Some("en".into()),
                    },
                )
                .await;
            let _ = tg_actor
                .receive(&tg_bot, &make_tg_update(4, "en", "/lang en"))
                .await;
            let _ = tg_actor
                .receive(&tg_bot, &make_tg_update(5, "en", "show"))
                .await;
            let _ = web_actor
                .receive(
                    &web_bot,
                    &WebEvent {
                        text: "show".into(),
                        accept_language: Some("en".into()),
                    },
                )
                .await;
        });

        assert_eq!(
            *tg_rendered.lock().expect("tg"),
            vec![
                "<b>Confirm &lt;script&gt;</b>".to_owned(),
                "<b>Подтвердить &lt;script&gt;</b>".to_owned(),
                "<b>Confirm &lt;script&gt;</b>".to_owned(),
            ]
        );
        assert_eq!(
            *web_rendered.lock().expect("web"),
            vec![
                "Confirm &lt;script&gt;".to_owned(),
                "Confirm &lt;script&gt;".to_owned(),
                "Подтвердить &lt;script&gt;".to_owned(),
            ]
        );
    }

    #[test]
    fn build_set_my_commands_skips_regional_tags_and_enforces_iso_639_1() {
        let mut cat = Catalog::new("en");
        cat.add_locale("en", [("commands.book", "Book a table")])
            .expect("en");
        cat.add_locale("en-US", [("commands.book", "Book a US table")])
            .expect("en-US");
        cat.add_locale("ru", [("commands.book", "Забронировать столик")])
            .expect("ru");
        cat.add_locale("RU_ru", [("commands.book", "Забронировать (РФ)")])
            .expect("RU_ru");
        cat.add_locale("zh-Hans", [("commands.book", "预订餐桌")])
            .expect("zh-Hans");
        cat.add_locale("fil", [("commands.book", "Magpareserba")])
            .expect("fil");

        let commands = [("book", "Fallback book"), ("help", "Show help")];
        let requests = build_set_my_commands(&cat, &commands, "commands.", None);

        let lang_codes: Vec<Option<&str>> = requests
            .iter()
            .map(|req| req.language_code.as_deref())
            .collect();
        assert_eq!(lang_codes, vec![None, Some("en"), Some("ru")]);
        assert_eq!(requests[0].commands[0].description, "Book a table");
        assert_eq!(requests[1].commands[0].description, "Book a table");
        assert_eq!(requests[2].commands[0].description, "Забронировать столик");

        // Direct helper uses regional translations while omitting non-ISO-639-1 `language_code`.
        let regional_req = build_set_my_commands_for_locale(
            &cat,
            "en-US",
            &commands,
            "commands.",
            None,
            Some("en-US"),
        );
        assert_eq!(regional_req.language_code, None);
        assert_eq!(regional_req.commands[0].description, "Book a US table");

        // Direct helper normalizes uppercase two-letter ISO 639-1 code to lowercase.
        let upper_req =
            build_set_my_commands_for_locale(&cat, "RU", &commands, "commands.", None, Some("RU"));
        assert_eq!(upper_req.language_code.as_deref(), Some("ru"));
        assert_eq!(upper_req.commands[0].description, "Забронировать столик");
    }

    #[test]
    fn catalog_command_localizer_integrates_with_command_sync_config() {
        use std::sync::Arc;

        use relega_core::metadata::{
            CommandCatalog, CommandScopeConfig, CommandSpec, CommandSyncConfig, CommandSyncOp,
        };
        use relega_i18n::telegram::CatalogCommandLocalizer;
        use relega_telegram_types::model::{BotCommandScope, BotCommandScopeAllGroupChats};

        let mut cat = Catalog::new("en");
        cat.add_locale(
            "en",
            [
                ("commands.start", "Start EN"),
                ("commands.help", "Help EN"),
                ("commands.unregistered", "Must never appear"),
            ],
        )
        .expect("en");
        cat.add_locale("ru", [("commands.start", "Старт RU")])
            .expect("ru");

        let catalog = CommandCatalog::from_specs([
            CommandSpec::from_raw("/Start", "Default Start"),
            CommandSpec::from_raw("help", "Default Help"),
            CommandSpec::from_raw("admin", "Admin Only"),
        ]);
        let localizer = CatalogCommandLocalizer::new(Arc::new(cat), "commands.");
        let sync = CommandSyncConfig::new()
            .locales([Some(String::from("en")), Some(String::from("ru"))])
            .scopes([
                CommandScopeConfig::default_scope(),
                CommandScopeConfig::for_scope(BotCommandScope::AllGroupChats(
                    BotCommandScopeAllGroupChats::new(),
                ))
                .exclude(["admin"]),
            ]);

        let ops = sync.plan(&catalog, Some(&localizer));
        assert_eq!(ops.len(), 4);
        // Russian default scope: `start` translated, `help` falls back via `Catalog` to `"Help EN"`,
        // `admin` has no translation key -> keeps `"Admin Only"`, and `"unregistered"` is never fabricated!
        let CommandSyncOp::Set {
            commands,
            language_code,
            ..
        } = &ops[1]
        else {
            panic!("expected Set op");
        };
        assert_eq!(language_code.as_deref(), Some("ru"));
        let pairs: Vec<(&str, &str)> = commands
            .iter()
            .map(|c| (c.command.as_str(), c.description.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("admin", "Admin Only"),
                ("help", "Help EN"),
                ("start", "Старт RU"),
            ]
        );
    }
}
