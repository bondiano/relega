//! Standalone consumer combining opt-in adapters (`dialog`, `i18n`, `webapp`, `axum`, `ureq`,
//! `relega-sqlite`, `relega-storage`) without pulling `reqwest` or `relega-testing`.

use relega::axum::webhook_router;
use relega::bot::{Bot, Change, Context, Plugin, Program};
use relega::i18n::Catalog;
use relega::runtime::{Registry, WebhookConfig, WebhookHandle};
use relega::telegram::UreqTransport;
use relega::telegram::model::Update;
use relega::telegram::webapp::{BotSecretVerifier, VerifyPolicy};
use relega_sqlite::SqliteStore;
use relega_storage::KeyValueStore;

struct NoopPlugin;

impl Plugin<(), &'static str, ()> for NoopPlugin {
    async fn handle(&self, _ctx: Context<'_, (), (), Update>) -> Result<Change<()>, &'static str> {
        Ok(Change::Handled)
    }
}

/// Build an Axum webhook router, verify i18n + Mini App verifier + SQLite KV + ureq transport
/// all compose cleanly in an external crate with zero `reqwest` dependency.
pub async fn verify_selected_adapters() -> Result<axum::Router, String> {
    // 1. i18n catalog
    let mut catalog = Catalog::new("en");
    catalog
        .add_json("en", r#"{"welcome": "Welcome, {name}!"}"#)
        .map_err(|e| e.to_string())?;
    assert_eq!(
        catalog.translate("en", "welcome", &[("name", "Anya")]),
        "Welcome, Anya!"
    );

    // 2. Mini App initData verifier rejects tampered payload
    let verifier = BotSecretVerifier::new("123456:TEST_TOKEN");
    let err = verifier
        .parse_and_verify_at(
            "auth_date=1700000000&hash=deadbeef",
            1_700_000_005,
            VerifyPolicy::default(),
        )
        .expect_err("tampered initData must fail");
    assert!(!err.to_string().is_empty());

    // 3. Blocking ureq transport constructs without pulling reqwest
    let _transport = UreqTransport::builder("123456:TEST_TOKEN")
        .build()
        .map_err(|e| e.to_string())?;

    // 4. SQLite KV store round-trips
    let kv = SqliteStore::open_in_memory().map_err(|e| e.to_string())?;
    kv.set("adapter:check", b"ok", None)
        .await
        .map_err(|e| e.to_string())?;
    assert_eq!(
        kv.get("adapter:check").await.map_err(|e| e.to_string())?,
        Some(b"ok".to_vec())
    );

    // 5. Axum webhook router mounts cleanly
    let actors = Registry::new(Bot::new(()).plugin(NoopPlugin), || ())
        .start()
        .map_err(|e| e.to_string())?;
    let handle = WebhookHandle::new(
        actors,
        WebhookConfig::new(
            "https://example.invalid/telegram/webhook",
            "/telegram/webhook",
        ),
    )
    .map_err(|e| e.to_string())?;
    Ok(webhook_router(handle))
}
