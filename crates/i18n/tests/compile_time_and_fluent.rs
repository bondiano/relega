//! Tests for compile-time checked `t!` / `t_plural!`, `UserLocales`, and optional `FluentCatalog`.

use std::path::Path;

use pretty_assertions::assert_eq;
use relega_core::scope::TurnScope;
use relega_i18n::{Catalog, UserLocales, enter_scope, t, t_plural};

#[test]
fn compile_time_t_and_t_plural_work_with_catalog_and_turn_scope() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/toml");
    let mut catalog = Catalog::new("en");
    catalog.load_dir(&dir).expect("load toml fixtures");
    let catalog = catalog;

    let en = t!(
        dir = "tests/fixtures/toml",
        (&catalog, "en"),
        "greeting.welcome",
        name = "Ada"
    );
    assert_eq!(en, "Hello, Ada!");

    let ru = t!(
        dir = "tests/fixtures/toml",
        (&catalog, "ru"),
        "greeting.welcome",
        name = "Ада"
    );
    assert_eq!(ru, "Привет, Ада!");

    let ru_few = t_plural!(
        dir = "tests/fixtures/toml",
        (&catalog, "ru"),
        "items",
        3,
        owner = "Ада"
    );
    assert_eq!(ru_few, "3 товара для Ада");

    let ru_many = t_plural!(
        dir = "tests/fixtures/toml",
        (&catalog, "ru"),
        "items",
        5,
        owner = "Ада"
    );
    assert_eq!(ru_many, "5 товаров для Ада");

    // Bound via TurnScope.
    let scope = TurnScope::new();
    enter_scope(&scope, &catalog, "ru");
    let scoped = t!(
        dir = "tests/fixtures/toml",
        scope,
        "greeting.welcome",
        name = "Борис"
    );
    assert_eq!(scoped, "Привет, Борис!");
    let scoped_plural = t_plural!(
        dir = "tests/fixtures/toml",
        scope,
        "items",
        1,
        owner = "Борис"
    );
    assert_eq!(scoped_plural, "1 товар для Борис");

    // Per-user locale overrides + snapshot/restore.
    let locales = UserLocales::new();
    assert!(locales.is_empty());
    locales.set(42, "ru_RU");
    assert_eq!(locales.get(42).as_deref(), Some("ru-RU"));
    let snap = locales.snapshot();
    let restored = UserLocales::new();
    restored.restore(snap);
    assert_eq!(restored.get(42).as_deref(), Some("ru-RU"));
    assert_eq!(restored.clear(42).as_deref(), Some("ru-RU"));
    assert!(restored.is_empty());
}

#[cfg(feature = "fluent")]
#[test]
fn fluent_catalog_cldr_plurals_and_compile_time_ftl_validation() {
    use std::sync::Arc;

    use relega_i18n::{FluentCatalog, enter_scope_translator};

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ftl");
    let fluent = FluentCatalog::builder("en")
        .load_dir(&dir)
        .expect("load ftl fixtures")
        .build();

    assert!(fluent.has_message("ru", "welcome-user"));
    let en = t!(
        dir = "tests/fixtures/ftl",
        (&fluent, "en"),
        "welcome-user",
        name = "Ada"
    );
    assert_eq!(en, "Hello, Ada!");

    let ru_one = t_plural!(
        dir = "tests/fixtures/ftl",
        (&fluent, "ru"),
        "apples-count",
        21,
        owner = "Иван"
    );
    assert_eq!(ru_one, "21 яблоко для Иван");

    let ru_few = t_plural!(
        dir = "tests/fixtures/ftl",
        (&fluent, "ru"),
        "apples-count",
        23,
        owner = "Иван"
    );
    assert_eq!(ru_few, "23 яблока для Иван");

    let ru_many = t_plural!(
        dir = "tests/fixtures/ftl",
        (&fluent, "ru"),
        "apples-count",
        25,
        owner = "Иван"
    );
    assert_eq!(ru_many, "25 яблок для Иван");

    let scope = TurnScope::new();
    enter_scope_translator(&scope, Arc::new(fluent), "en");
    let en_one = t_plural!(
        dir = "tests/fixtures/ftl",
        scope,
        "apples-count",
        1,
        owner = "Ada"
    );
    assert_eq!(en_one, "One apple for Ada");
}
