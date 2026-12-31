//! Internal Relega subsystem microbenchmarks (`I1..I9`).
//!
//! Covers hot paths across Bot API codecs, `StyledText` splitting, static routing + `TurnScope`,
//! real `relega-tokio::Registry` and `RequestQueue`, `DialogEngine`, `relega-i18n`,
//! `relega-telegram-webapp`, the SQLite durability ladder, and `relega-cluster` binary codecs + CRC32.

use std::convert::Infallible;
use std::fmt::Write as _;
use std::future::{Future, ready};
use std::hint::black_box;
use std::io;
use std::mem::{size_of, size_of_val};
use std::path::Path;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::task::{Context as TaskContext, Poll, Waker};
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit as _, Mac as _};
use relega_cluster::codec::{crc32, decode_durable, encode_durable};
use relega_cluster::{ChatKey, Command as ClusterCommand, sim::Network as SimNetwork};
use relega_core::bot::{Bot, Change, Context, Plugin, Program, Provides};
use relega_core::command::CommandArgsError;
use relega_core::domain::Aggregate;
use relega_core::format::{StyledText, TELEGRAM_MAX_TEXT_UTF16};
use relega_core::messaging::DeliveryPolicy;
use relega_core::router::{
    Callback, Command, Next, PathParams, Res, Routable, Router, State, bot_commands, command,
};
use relega_core::scope::TurnScope;
use relega_flow::dialog::render::format_callback_data;
use relega_flow::dialog::types::{
    ActionEvent, DialogAction, DialogButton, DialogCtx, RenderCtx, RenderedWindow,
};
use relega_flow::dialog::{Dialog, Window, attach_on_command};
use relega_flow::{FlowEngine, FlowRegistry, KvFlowStore, WaitInput};
use relega_i18n::Catalog;
use relega_macros::BotCommands;
use relega_sqlite::{AsyncSqliteDurableHost, GroupCommitConfig, SqliteDurableHost, SqliteStore};
use relega_storage::{
    AdmitRequest, CasExpected, DurableHost, EventSourcedReplayEngine, EventSourcingError,
    FactCodec, FactSpec, KeyValueStore, ManualClock, MemoryDurableHost, MemoryStore, OutboxSpec,
    SnapshotCodec, TurnCommit, TurnCommitKind, address_stream_id,
};
use relega_telegram_client::model::{
    CallbackQuery, ChatMember, InlineQueryResult, InlineQueryResultArticle, InputMediaPhoto,
    InputMessageContent, InputTextMessageContent, Message, PreCheckoutQuery, Update,
};
use relega_telegram_client::requests::SendMessage;
use relega_telegram_client::{Client, Execute, Multipart, Transport};
use relega_telegram_types::target::ChatTarget;
use relega_telegram_webapp::{BotSecretVerifier, VerifyPolicy};
use relega_testing::factory::Factory;
use relega_tokio::queue::{Pacing, PerChatLimits, QueueConfig, QueueRule, RequestQueue};
use relega_tokio::{
    AggregateRunner, CborDurableCodec, DurableCodec, DurableRunnerConfig, EarlyAction,
    LocalRegistry, Registry,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;
use tempfile::tempdir;
use tokio::task::JoinSet;

use crate::fixtures::{
    callback_update_json, chat_member_update_json, pre_checkout_update_json,
    rich_message_update_json, text_update_json,
};
use crate::http_bench::bench_i10_http_loopback;
use crate::stats::{InternalBenchRow, current_rss_kib};

/// Execution profile for the internal benchmark suite.
#[derive(Clone, Copy, Debug, Default)]
pub struct InternalBenchOptions {
    /// Scale factor for iteration counts (`true` = fast smoke mode for tests).
    pub quick: bool,
    /// Optional substring filter matched against `group` and `name`.
    pub filter: Option<&'static str>,
}

/// Run all (or filtered) internal benchmarks and return structured rows.
pub async fn run_internal_suite(quick: bool, filter: Option<&str>) -> Vec<InternalBenchRow> {
    let mut rows = Vec::new();
    let keep = |group: &str| match filter {
        None => true,
        Some(f) => group.to_ascii_lowercase().contains(&f.to_ascii_lowercase()),
    };

    if keep("I1") || keep("types") || keep("decode") {
        rows.extend(bench_i1_types_decode(quick));
    }
    if keep("I2") || keep("tagged") || keep("codec") {
        rows.extend(bench_i2_tagged_codecs(quick));
    }
    if keep("I3") || keep("format") || keep("richtext") {
        rows.extend(bench_i3_format_and_split(quick));
    }
    if keep("I4") || keep("router") || keep("turnscope") {
        rows.extend(bench_i4_router_and_turn_scope(quick));
    }
    if keep("I5") || keep("registry") || keep("actors") {
        rows.extend(bench_i5_registry_runtime(quick).await);
    }
    if keep("I6") || keep("queue") {
        rows.extend(bench_i6_request_queue(quick).await);
    }
    if keep("I7") || keep("dialog") || keep("i18n") || keep("webapp") {
        rows.extend(bench_i7_dialog_i18n_webapp(quick).await);
    }
    if keep("I8") || keep("storage") || keep("sqlite") || keep("durable") {
        rows.extend(bench_i8_storage_durability_ladder(quick).await);
    }
    if keep("I9") || keep("cluster") || keep("crc32") {
        rows.extend(bench_i9_cluster_codec_and_paxos(quick));
    }
    if keep("I10") || keep("http") || keep("hyper") || keep("web") {
        rows.extend(bench_i10_http_loopback(quick).await);
    }
    rows
}

fn measure_sync<F>(rounds: usize, runs: usize, mut f: F) -> f64
where
    F: FnMut(),
{
    let warmup = (runs / 10).max(1);
    for _ in 0..warmup {
        f();
    }
    let mut samples = Vec::with_capacity(rounds);
    #[expect(
        clippy::cast_precision_loss,
        reason = "iteration counts fit comfortably in f64 mantissa"
    )]
    let denom = runs as f64;
    for _ in 0..rounds {
        let start = Instant::now();
        for _ in 0..runs {
            f();
        }
        samples.push(start.elapsed().as_secs_f64() * 1e9 / denom);
    }
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

// ============================================================================
// I1. `relega-telegram-types` JSON deserialization & type sizes
// ============================================================================

fn bench_i1_types_decode(quick: bool) -> Vec<InternalBenchRow> {
    let runs = if quick { 200 } else { 10_000 };
    let rounds = if quick { 3 } else { 7 };

    let size_note = format!(
        "Update={}B, Message={}B, Callback={}B, PreCheckout={}B",
        size_of::<Update>(),
        size_of::<Message>(),
        size_of::<CallbackQuery>(),
        size_of::<PreCheckoutQuery>(),
    );

    let fixtures: [(&str, Vec<u8>); 5] = [
        (
            "decode Update (short text)",
            serde_json::to_vec(&text_update_json(1, 100, 100, "private", "/ping"))
                .expect("serialize"),
        ),
        (
            "decode Update (rich message+entities+forward)",
            serde_json::to_vec(&rich_message_update_json(2, -1001, 42)).expect("serialize"),
        ),
        (
            "decode Update (callback_query)",
            serde_json::to_vec(&callback_update_json(
                3,
                100,
                100,
                "private",
                "cb_3",
                "dlg:book:menu@1a:a:slot:19",
            ))
            .expect("serialize"),
        ),
        (
            "decode Update (pre_checkout_query)",
            serde_json::to_vec(&pre_checkout_update_json(
                4,
                100,
                "pcq_4",
                "order:sku_1:4",
                250,
            ))
            .expect("serialize"),
        ),
        (
            "decode Update (chat_member tagged union)",
            serde_json::to_vec(&chat_member_update_json(5, -1001, 42)).expect("serialize"),
        ),
    ];

    fixtures
        .into_iter()
        .enumerate()
        .map(|(idx, (name, bytes))| {
            let ns = measure_sync(rounds, runs, || {
                let u: Update =
                    serde_json::from_slice(black_box(&bytes)).expect("decode update fixture");
                black_box(u);
            });
            let detail = if idx == 0 {
                format!("{}B JSON; {size_note}", bytes.len())
            } else {
                format!("{}B JSON", bytes.len())
            };
            InternalBenchRow::new("I1-types", name, runs, ns, detail)
        })
        .collect()
}

// ============================================================================
// I2. `relega-telegram-types` tagged codecs (exposing intermediate `Value` cost)
// ============================================================================

#[expect(
    clippy::too_many_lines,
    reason = "self-contained fixture construction and paired ser/de probes for three tagged models"
)]
fn bench_i2_tagged_codecs(quick: bool) -> Vec<InternalBenchRow> {
    let runs = if quick { 200 } else { 10_000 };
    let rounds = if quick { 3 } else { 7 };

    let media_json = serde_json::to_vec(&json!({
        "type": "photo",
        "media": "AgACAgIAAxkBAAIBQ2abc123",
        "caption": "Bench caption",
        "parse_mode": "HTML"
    }))
    .expect("media json");
    let media: InputMediaPhoto =
        serde_json::from_slice(&media_json).expect("decode InputMediaPhoto");

    let member_json = serde_json::to_vec(&json!({
        "status": "administrator",
        "user": { "id": 42, "is_bot": false, "first_name": "Admin" },
        "can_be_edited": true,
        "is_anonymous": false,
        "can_manage_chat": true,
        "can_delete_messages": true,
        "can_manage_video_chats": false,
        "can_restrict_members": true,
        "can_promote_members": false,
        "can_change_info": false,
        "can_invite_users": true,
        "can_post_stories": false,
        "can_edit_stories": false,
        "can_delete_stories": false,
        "can_send_welcome_messages": false
    }))
    .expect("member json");
    let member: ChatMember = serde_json::from_slice(&member_json).expect("decode ChatMember");

    let inline_result = InlineQueryResult::Article(Box::new(InlineQueryResultArticle {
        id: String::from("item_42"),
        title: String::from("Espresso Double"),
        input_message_content: InputMessageContent::Text(Box::new(InputTextMessageContent {
            message_text: String::from("Selected Espresso Double"),
            parse_mode: None,
            entities: None,
            link_preview_options: None,
        })),
        reply_markup: None,
        url: None,
        description: Some(String::from("Strong roast, 18g")),
        thumbnail_url: None,
        thumbnail_width: None,
        thumbnail_height: None,
    }));
    let inline_json = serde_json::to_vec(&inline_result).expect("encode InlineQueryResult");

    let mut rows = Vec::new();
    let ns_media_ser = measure_sync(rounds, runs, || {
        let out = serde_json::to_vec(black_box(&media)).expect("ser media");
        black_box(out);
    });
    rows.push(InternalBenchRow::new(
        "I2-tagged",
        "serialize InputMediaPhoto",
        runs,
        ns_media_ser,
        format!("{}B JSON", media_json.len()),
    ));

    let ns_member_ser = measure_sync(rounds, runs, || {
        let out = serde_json::to_vec(black_box(&member)).expect("ser member");
        black_box(out);
    });
    rows.push(InternalBenchRow::new(
        "I2-tagged",
        "serialize ChatMember::Administrator (tagged)",
        runs,
        ns_member_ser,
        format!("{}B JSON (streaming tagged)", member_json.len()),
    ));

    let ns_member_de = measure_sync(rounds, runs, || {
        let out: ChatMember = serde_json::from_slice(black_box(&member_json)).expect("de member");
        black_box(out);
    });
    rows.push(InternalBenchRow::new(
        "I2-tagged",
        "deserialize ChatMember::Administrator",
        runs,
        ns_member_de,
        format!("{}B JSON", member_json.len()),
    ));

    let ns_inline_ser = measure_sync(rounds, runs, || {
        let out = serde_json::to_vec(black_box(&inline_result)).expect("ser inline");
        black_box(out);
    });
    rows.push(InternalBenchRow::new(
        "I2-tagged",
        "serialize InlineQueryResult::Article",
        runs,
        ns_inline_ser,
        format!("{}B JSON (streaming tagged)", inline_json.len()),
    ));

    let ns_inline_de = measure_sync(rounds, runs, || {
        let out: InlineQueryResult =
            serde_json::from_slice(black_box(&inline_json)).expect("de inline");
        black_box(out);
    });
    rows.push(InternalBenchRow::new(
        "I2-tagged",
        "deserialize InlineQueryResult::Article",
        runs,
        ns_inline_de,
        format!("{}B JSON", inline_json.len()),
    ));

    rows
}

// ============================================================================
// I3. `relega-core::format` RichText rendering & UTF-16 4096-unit splitting
// ============================================================================

fn bench_i3_format_and_split(quick: bool) -> Vec<InternalBenchRow> {
    let runs = if quick { 200 } else { 5_000 };
    let rounds = if quick { 3 } else { 7 };

    let mut doc = StyledText::new();
    for i in 0..80 {
        doc = doc
            .bold(format!("Заказ #{i}: "))
            .text("Кофе ☕️ & десерт <спец> _тест_ [ok] ")
            .code(format!("SKU-{i:04}"))
            .text(" — ")
            .link("карточка", "https://example.com/item?id=1&ref=tg")
            .line_break();
    }
    let (plain, entities) = doc.to_entities();
    let utf16_len = plain.encode_utf16().count();

    let ns_html = measure_sync(rounds, runs, || {
        let s = black_box(&doc).to_html();
        black_box(s);
    });
    let ns_md2 = measure_sync(rounds, runs, || {
        let s = black_box(&doc).to_markdown_v2();
        black_box(s);
    });
    let ns_split = measure_sync(rounds, runs, || {
        let chunks = black_box(&doc)
            .split_entities(TELEGRAM_MAX_TEXT_UTF16)
            .expect("split utf16");
        black_box(chunks);
    });
    let chunk_count = doc
        .split_entities(TELEGRAM_MAX_TEXT_UTF16)
        .expect("chunks")
        .len();

    vec![
        InternalBenchRow::new(
            "I3-format",
            "StyledText::to_html (80 rows Cyrillic+emoji)",
            runs,
            ns_html,
            format!("{utf16_len} UTF-16 units"),
        ),
        InternalBenchRow::new(
            "I3-format",
            "StyledText::to_markdown_v2 (80 rows)",
            runs,
            ns_md2,
            format!("{utf16_len} UTF-16 units"),
        ),
        InternalBenchRow::new(
            "I3-format",
            "StyledText::split_entities (4096 UTF-16)",
            runs,
            ns_split,
            format!("{chunk_count} chunks, {} entities", entities.len()),
        ),
    ]
}

// ============================================================================
// I4. `relega-core` Router scale, BotCommands, TurnScope, and Future sizes
// ============================================================================

#[derive(Clone, Default)]
struct BenchMetrics(Arc<AtomicUsize>);

#[derive(Clone, Default)]
struct BenchDeps {
    metrics: BenchMetrics,
}

impl Provides<BenchMetrics> for BenchDeps {
    fn provide(&self) -> &BenchMetrics {
        &self.metrics
    }
}

async fn bench_layer(
    Res(m): Res<BenchMetrics>,
    next: impl Next<u64, Infallible>,
) -> Result<Change<u64>, Infallible> {
    m.0.fetch_add(1, Ordering::Relaxed);
    next.run().await
}

async fn bench_cmd_handler(
    Command { args }: Command,
    State(count): State<u64>,
    Res(m): Res<BenchMetrics>,
) -> Result<Change<u64>, Infallible> {
    m.0.fetch_add(args.len(), Ordering::Relaxed);
    Ok(Change::Set(count.wrapping_add(1)))
}

#[derive(Clone, Debug, BotCommands)]
#[command(crate = relega_core)]
enum BenchCliCmd {
    #[command(description = "Start bot")]
    Start,
    #[command(description = "Show menu")]
    Menu,
    #[command(description = "Reserve table")]
    Book(String),
    #[command(description = "Cancel reservation")]
    Cancel,
    #[command(description = "Check status")]
    Status,
    #[command(description = "Show help")]
    Help,
}

async fn bench_typed_cmd(
    cmd: BenchCliCmd,
    State(count): State<u64>,
) -> Result<Change<u64>, Infallible> {
    if let BenchCliCmd::Book(ref table) = cmd {
        black_box(table.len());
    }
    black_box(cmd);
    Ok(Change::Set(count.wrapping_add(1)))
}

async fn bench_typed_cmd_err(err: CommandArgsError) -> Result<Change<u64>, Infallible> {
    black_box(err);
    Ok(Change::Handled)
}

const ROUTE_NAMES: [&str; 64] = [
    "r00", "r01", "r02", "r03", "r04", "r05", "r06", "r07", "r08", "r09", "r10", "r11", "r12",
    "r13", "r14", "r15", "r16", "r17", "r18", "r19", "r20", "r21", "r22", "r23", "r24", "r25",
    "r26", "r27", "r28", "r29", "r30", "r31", "r32", "r33", "r34", "r35", "r36", "r37", "r38",
    "r39", "r40", "r41", "r42", "r43", "r44", "r45", "r46", "r47", "r48", "r49", "r50", "r51",
    "r52", "r53", "r54", "r55", "r56", "r57", "r58", "r59", "r60", "r61", "r62", "r63",
];

fn route_group_8(offset: usize, named: bool) -> impl Plugin<u64, Infallible, BenchDeps> {
    let base = Router::new()
        .on(command(ROUTE_NAMES[offset]), bench_cmd_handler)
        .on(command(ROUTE_NAMES[offset + 1]), bench_cmd_handler)
        .on(command(ROUTE_NAMES[offset + 2]), bench_cmd_handler)
        .on(command(ROUTE_NAMES[offset + 3]), bench_cmd_handler)
        .on(command(ROUTE_NAMES[offset + 4]), bench_cmd_handler)
        .on(command(ROUTE_NAMES[offset + 5]), bench_cmd_handler)
        .on(command(ROUTE_NAMES[offset + 6]), bench_cmd_handler)
        .on(command(ROUTE_NAMES[offset + 7]), bench_cmd_handler)
        .layer(bench_layer);
    if named {
        base.named(ROUTE_NAMES[offset])
    } else {
        base.named("")
    }
}

fn build_64_route_program() -> impl Program<u64, Infallible, BenchDeps> {
    Bot::new(BenchDeps::default()).plugin((
        route_group_8(0, true),
        route_group_8(8, true),
        route_group_8(16, true),
        route_group_8(24, true),
        route_group_8(32, true),
        route_group_8(40, true),
        route_group_8(48, true),
        route_group_8(56, true),
    ))
}

fn bench_i4_router_and_turn_scope(quick: bool) -> Vec<InternalBenchRow> {
    let runs = if quick { 500 } else { 20_000 };
    let rounds = if quick { 3 } else { 7 };

    let mut task = TaskContext::from_waker(Waker::noop());
    let factory = Factory::default();
    let program64 = build_64_route_program();

    let first_upd = factory.command(1, "r00 arg1");
    let last_upd = factory.command(2, "r63 arg1");
    let miss_upd = factory.command(3, "unknown arg1");
    let fut_bytes = size_of_val(&program64.dispatch(&0, &first_upd));

    let mut rows = Vec::new();
    for (label, upd, expected) in [
        (
            "64 routes tuple-grouped (first hit)",
            &first_upd,
            Change::Set(1),
        ),
        (
            "64 routes tuple-grouped (last hit)",
            &last_upd,
            Change::Set(1),
        ),
        ("64 routes tuple-grouped (miss)", &miss_upd, Change::Pass),
    ] {
        let check = pin!(program64.dispatch(&0, upd)).poll(&mut task);
        assert_eq!(check, Poll::Ready(Ok(expected)));
        let ns = measure_sync(rounds, runs, || {
            let fut = black_box(&program64).dispatch(&0, black_box(upd));
            let _ = black_box(pin!(fut).poll(&mut task));
        });
        rows.push(InternalBenchRow::new(
            "I4-router",
            label,
            runs,
            ns,
            format!("Future={fut_bytes}B"),
        ));
    }

    let typed_prog = Bot::new(BenchDeps::default()).plugin(Router::new().on_result(
        bot_commands::<BenchCliCmd>(),
        bench_typed_cmd,
        bench_typed_cmd_err,
    ));
    let book_upd = factory.command(10, "book table4");
    let typed_bytes = size_of_val(&typed_prog.dispatch(&0, &book_upd));
    let ns_typed = measure_sync(rounds, runs, || {
        let fut = black_box(&typed_prog).dispatch(&0, black_box(&book_upd));
        let _ = black_box(pin!(fut).poll(&mut task));
    });
    rows.push(InternalBenchRow::new(
        "I4-router",
        "#[derive(BotCommands)] dispatch",
        runs,
        ns_typed,
        format!("Future={typed_bytes}B"),
    ));

    let ns_scope = measure_sync(rounds, runs * 2, || {
        let scope = TurnScope::new();
        scope.insert(42_u64);
        let got = scope.get::<u64>();
        black_box(got);
    });
    rows.push(InternalBenchRow::new(
        "I4-router",
        "TurnScope::new + insert + get",
        runs * 2,
        ns_scope,
        "lazy OnceLock + Arc<Mutex<Vec<(TypeId, Box<dyn Any>)>>>",
    ));

    // Indexed O(1) CommandTable (64 and 256 routes) + CallbackPrefixTable + PathTable
    rows.extend(bench_i4_indexed_routers(rounds, runs));

    rows
}

struct BenchHttpPath(String);

impl Routable for BenchHttpPath {
    type Message = str;
    fn message(&self) -> Option<&str> {
        Some(&self.0)
    }
}

async fn bench_path_handler(
    params: PathParams,
    State(count): State<u64>,
) -> Result<Change<u64>, Infallible> {
    black_box(params.get("oid"));
    Ok(Change::Set(count.wrapping_add(1)))
}

async fn bench_cb_handler(
    cb: Callback<String>,
    State(count): State<u64>,
) -> Result<Change<u64>, Infallible> {
    black_box(cb.data.len());
    Ok(Change::Set(count.wrapping_add(1)))
}

#[expect(
    clippy::too_many_lines,
    reason = "benchmarks 64/256 CommandTable, 64 PathTable, and 64 CallbackPrefixTable in one group"
)]
fn bench_i4_indexed_routers(rounds: usize, runs: usize) -> Vec<InternalBenchRow> {
    let mut task = TaskContext::from_waker(Waker::noop());
    let factory = Factory::default();
    let mut rows = Vec::new();

    // 1. 64-route indexed CommandTable
    let idx64 = Bot::new(BenchDeps::default()).plugin(Router::new().on_commands(|mut table| {
        for name in ROUTE_NAMES {
            table = table.on(name, bench_cmd_handler);
        }
        table
    }));
    let first_upd = factory.command(1, "r00 arg1");
    let last_upd = factory.command(2, "r63 arg1");
    let miss_upd = factory.command(3, "unknown arg1");
    let idx64_bytes = size_of_val(&idx64.dispatch(&0, &first_upd));

    for (label, upd, expected) in [
        (
            "64 routes indexed CommandTable (first hit)",
            &first_upd,
            Change::Set(1),
        ),
        (
            "64 routes indexed CommandTable (last hit)",
            &last_upd,
            Change::Set(1),
        ),
        (
            "64 routes indexed CommandTable (miss)",
            &miss_upd,
            Change::Pass,
        ),
    ] {
        let check = pin!(idx64.dispatch(&0, upd)).poll(&mut task);
        assert_eq!(check, Poll::Ready(Ok(expected)));
        let ns = measure_sync(rounds, runs, || {
            let fut = black_box(&idx64).dispatch(&0, black_box(upd));
            let _ = black_box(pin!(fut).poll(&mut task));
        });
        rows.push(InternalBenchRow::new(
            "I4-router",
            label,
            runs,
            ns,
            format!("Future={idx64_bytes}B (O(1) table)"),
        ));
    }

    // 2. 256-route indexed CommandTable
    let idx256 = Bot::new(BenchDeps::default()).plugin(Router::new().on_commands(|mut table| {
        for i in 0..256_usize {
            let name = format!("cmd{i:03}");
            table = table.on(&name, bench_cmd_handler);
        }
        table
    }));
    let hit256 = factory.command(4, "cmd255 arg1");
    let idx256_bytes = size_of_val(&idx256.dispatch(&0, &hit256));
    assert_eq!(
        pin!(idx256.dispatch(&0, &hit256)).poll(&mut task),
        Poll::Ready(Ok(Change::Set(1)))
    );
    let ns_256 = measure_sync(rounds, runs, || {
        let fut = black_box(&idx256).dispatch(&0, black_box(&hit256));
        let _ = black_box(pin!(fut).poll(&mut task));
    });
    rows.push(InternalBenchRow::new(
        "I4-router",
        "256 routes indexed CommandTable (last hit)",
        runs,
        ns_256,
        format!("Future={idx256_bytes}B (constant size)"),
    ));

    // 3. 64-route indexed PathTable with params (`/v1/users/{id}/orders/{oid}`)
    let path_prog = Bot::new(BenchDeps::default()).plugin(Router::for_event().on_paths(
        |path: &str| Some(path),
        |mut paths| {
            for i in 0..63_usize {
                paths = paths.on(format!("/v1/resource{i:02}/{{id}}"), bench_path_handler);
            }
            paths.on("/v1/users/{id}/orders/{oid}", bench_path_handler)
        },
    ));
    let req_path = BenchHttpPath(String::from("/v1/users/42/orders/98765"));
    let path_bytes = size_of_val(&path_prog.dispatch(&0, &req_path));
    assert_eq!(
        pin!(path_prog.dispatch(&0, &req_path)).poll(&mut task),
        Poll::Ready(Ok(Change::Set(1)))
    );
    let ns_path = measure_sync(rounds, runs, || {
        let fut = black_box(&path_prog).dispatch(&0, black_box(&req_path));
        let _ = black_box(pin!(fut).poll(&mut task));
    });
    rows.push(InternalBenchRow::new(
        "I4-router",
        "64 routes indexed PathTable (/v1/users/{id}/orders/{oid})",
        runs,
        ns_path,
        format!("Future={path_bytes}B (zero-unsafe radix)"),
    ));

    // 4. 64-route indexed CallbackPrefixTable
    let cb_prog = Bot::new(BenchDeps::default()).plugin(Router::new().on_callback_prefixes(
        |mut cb_table| {
            for i in 0..64_usize {
                cb_table = cb_table.on(format!("act{i:02}:"), bench_cb_handler);
            }
            cb_table
        },
    ));
    let cb_upd: Update = serde_json::from_value(callback_update_json(
        5,
        100,
        100,
        "private",
        "cb_5",
        "act63:payload",
    ))
    .expect("cb update");
    let cb_bytes = size_of_val(&cb_prog.dispatch(&0, &cb_upd));
    assert_eq!(
        pin!(cb_prog.dispatch(&0, &cb_upd)).poll(&mut task),
        Poll::Ready(Ok(Change::Set(1)))
    );
    let ns_cb = measure_sync(rounds, runs, || {
        let fut = black_box(&cb_prog).dispatch(&0, black_box(&cb_upd));
        let _ = black_box(pin!(fut).poll(&mut task));
    });
    rows.push(InternalBenchRow::new(
        "I4-router",
        "64 routes indexed CallbackPrefixTable (last hit)",
        runs,
        ns_cb,
        format!("Future={cb_bytes}B (PrefixTree)"),
    ));

    rows
}

// ============================================================================
// I5. Real `relega-tokio::Registry` scale, `early_filter`, and eviction
// ============================================================================

struct CounterPlugin;

impl Plugin<u64, Infallible, (), Update> for CounterPlugin {
    fn handle(
        &self,
        ctx: Context<'_, u64, (), Update>,
    ) -> impl Future<Output = Result<Change<u64>, Infallible>> + Send {
        ready(Ok(Change::Set(ctx.session.wrapping_add(1))))
    }
}

async fn bench_i5_registry_runtime(quick: bool) -> Vec<InternalBenchRow> {
    vec![
        bench_i5_registry_dispatch(quick).await,
        bench_i5_registry_early_filter(quick).await,
        bench_i5_warm_worker_pool_vs_local(quick, false).await,
        bench_i5_warm_worker_pool_vs_local(quick, true).await,
        bench_i5_idle_actors_footprint(quick).await,
    ]
}

struct KeyedCounterPlugin;

impl Plugin<u64, Infallible, (), (u64, u64), u64> for KeyedCounterPlugin {
    fn handle(
        &self,
        ctx: Context<'_, u64, (), (u64, u64)>,
    ) -> impl Future<Output = Result<Change<u64, u64>, Infallible>> + Send {
        let next = ctx.session.wrapping_add(ctx.update.1);
        ready(Ok(Change::SetAndReply(next, next)))
    }
}

async fn bench_i5_warm_worker_pool_vs_local(quick: bool, use_local: bool) -> InternalBenchRow {
    let keys = 512_u64;
    let total_turns = if quick { 4_000 } else { 50_000 };
    let workers = if quick { 4 } else { 8 };
    let per_worker = total_turns / workers;

    if use_local {
        let actors = LocalRegistry::from_program(
            Bot::new(()).plugin(KeyedCounterPlugin),
            |_k: &u64| 0_u64,
            |ev: &(u64, u64)| Some(ev.0),
        )
        .cores(4)
        .start()
        .expect("start local");
        for k in 0..keys {
            let _ = actors.ask((k, 1)).await.expect("warm");
        }
        let started = Instant::now();
        let mut set = JoinSet::new();
        for w in 0..workers {
            let actors = actors.clone();
            set.spawn(async move {
                let mut tickets = Vec::with_capacity(64);
                for i in 0..per_worker {
                    let k = u64::try_from(w * per_worker + i).unwrap_or(0) % keys;
                    tickets.push(actors.try_dispatch((k, 1)).expect("admit"));
                    if tickets.len() >= 64 {
                        for t in tickets.drain(..) {
                            let _ = t.await.expect("ok");
                        }
                    }
                }
                for t in tickets {
                    let _ = t.await.expect("ok");
                }
            });
        }
        while let Some(res) = set.join_next().await {
            res.expect("worker ok");
        }
        let elapsed = started.elapsed();
        let _ = actors.shutdown(Duration::from_secs(5)).await;
        InternalBenchRow::new(
            "I5-registry",
            format!("LocalRegistry warm multi-core ({workers} callers x {keys} keys)"),
            total_turns,
            to_ns_per_op(elapsed, total_turns),
            "4 thread-per-core LocalSet threads",
        )
    } else {
        let actors = Registry::keyed(
            Bot::new(()).plugin(KeyedCounterPlugin),
            || 0_u64,
            |ev: &(u64, u64)| Some(ev.0),
        )
        .max_actors(2_048)
        .max_in_flight(4_096)
        .start()
        .expect("start registry");
        for k in 0..keys {
            let _ = actors.ask((k, 1)).await.expect("warm");
        }
        let started = Instant::now();
        let mut set = JoinSet::new();
        for w in 0..workers {
            let actors = actors.clone();
            set.spawn(async move {
                let mut tickets = Vec::with_capacity(64);
                for i in 0..per_worker {
                    let k = u64::try_from(w * per_worker + i).unwrap_or(0) % keys;
                    tickets.push(actors.try_dispatch((k, 1)).expect("admit"));
                    if tickets.len() >= 64 {
                        for t in tickets.drain(..) {
                            let _ = t.await.expect("ok");
                        }
                    }
                }
                for t in tickets {
                    let _ = t.await.expect("ok");
                }
            });
        }
        while let Some(res) = set.join_next().await {
            res.expect("worker ok");
        }
        let elapsed = started.elapsed();
        let _ = actors.shutdown(Duration::from_secs(5)).await;
        InternalBenchRow::new(
            "I5-registry",
            format!("Registry Worker-Pool warm multi-core ({workers} callers x {keys} keys)"),
            total_turns,
            to_ns_per_op(elapsed, total_turns),
            "sharded RwLock + InFlightBudget + scheduled worker pool",
        )
    }
}

async fn bench_i5_idle_actors_footprint(quick: bool) -> InternalBenchRow {
    let count: usize = if quick { 5_000 } else { 100_000 };
    let rss_before = current_rss_kib();
    let actors = Registry::keyed(
        Bot::new(()).plugin(KeyedCounterPlugin),
        || 0_u64,
        |ev: &(u64, u64)| Some(ev.0),
    )
    .max_actors(count + 128)
    .max_in_flight(2_048)
    .idle_timeout(None)
    .start()
    .expect("start 100k registry");

    let started = Instant::now();
    let mut tickets = Vec::with_capacity(512);
    for k in 0..count {
        let key = u64::try_from(k).expect("u64");
        tickets.push(actors.try_dispatch((key, 1)).expect("admit"));
        if tickets.len() >= 512 {
            for t in tickets.drain(..) {
                let _ = t.await.expect("ok");
            }
        }
    }
    for t in tickets {
        let _ = t.await.expect("ok");
    }
    let elapsed = started.elapsed();
    let rss_after = current_rss_kib();
    let delta_mib = rss_after.saturating_sub(rss_before) / 1024;
    let pool_workers = actors.worker_tasks();
    let _ = actors.shutdown(Duration::from_secs(10)).await;

    InternalBenchRow::new(
        "I5-registry",
        format!("Registry scale ({count} live idle actors, 0 idle tasks)"),
        count,
        to_ns_per_op(elapsed, count),
        format!(
            "+{delta_mib} MiB RSS (peak {} MiB, pool_workers={pool_workers})",
            rss_after / 1024
        ),
    )
}

async fn bench_i5_registry_dispatch(quick: bool) -> InternalBenchRow {
    let key_count: i64 = if quick { 200 } else { 5_000 };
    let rounds_per_key: i64 = if quick { 2 } else { 4 };
    let total_turns = usize::try_from(key_count * rounds_per_key).expect("turns fit");

    let actors = Registry::new(Bot::new(()).plugin(CounterPlugin), || 0_u64)
        .max_actors(usize::try_from(key_count + 64).expect("actors"))
        .max_in_flight(1_024)
        .mailbox_capacity(32)
        .idle_timeout(Some(Duration::from_secs(60)))
        .start()
        .expect("start registry");

    let updates: Vec<Update> = (0..total_turns)
        .map(|i| {
            let i_i64 = i64::try_from(i).expect("i64");
            let chat = (i_i64 % key_count) + 1;
            let raw = text_update_json(i_i64 + 1, chat, chat, "private", "hi");
            serde_json::from_value(raw).expect("update")
        })
        .collect();

    let start = Instant::now();
    let mut tickets = Vec::with_capacity(512);
    for update in updates {
        let ticket = actors.try_dispatch(update).expect("admit into registry");
        tickets.push(ticket);
        if tickets.len() >= 512 {
            for t in tickets.drain(..) {
                let _ = t.await.expect("turn ok");
            }
        }
    }
    for ticket in tickets {
        let _ = ticket.await.expect("turn ok");
    }
    let elapsed = start.elapsed();
    let rss_peak = current_rss_kib();
    let _ = actors.shutdown(Duration::from_secs(5)).await;

    InternalBenchRow::new(
        "I5-registry",
        format!("Registry real dispatch ({key_count} keys x {rounds_per_key} turns)"),
        total_turns,
        to_ns_per_op(elapsed, total_turns),
        format!("RSS={} MiB", rss_peak / 1024),
    )
}

async fn bench_i5_registry_early_filter(quick: bool) -> InternalBenchRow {
    let filter_runs = if quick { 500 } else { 10_000 };
    let filtered_actors = Registry::new(Bot::new(()).plugin(CounterPlugin), || 0_u64)
        .max_actors(2_048)
        .max_in_flight(1_024)
        .early_filter(|update, _program, _scope| {
            if update.update_id % 10 == 0 {
                EarlyAction::Continue
            } else {
                EarlyAction::Stop
            }
        })
        .start()
        .expect("start filtered registry");

    let filter_updates: Vec<Update> = (1..=i64::try_from(filter_runs).expect("i64"))
        .map(|uid| {
            let chat = (uid % 500) + 1;
            let raw = text_update_json(uid, chat, chat, "private", "spam");
            serde_json::from_value(raw).expect("update")
        })
        .collect();

    let f_start = Instant::now();
    let mut f_tickets = Vec::with_capacity(512);
    for update in filter_updates {
        let ticket = filtered_actors
            .try_dispatch(update)
            .expect("admit filtered");
        f_tickets.push(ticket);
        if f_tickets.len() >= 512 {
            for t in f_tickets.drain(..) {
                let _ = t.await.expect("filtered ok");
            }
        }
    }
    for ticket in f_tickets {
        let _ = ticket.await.expect("filtered ok");
    }
    let f_elapsed = f_start.elapsed();
    let _ = filtered_actors.shutdown(Duration::from_secs(5)).await;

    InternalBenchRow::new(
        "I5-registry",
        "Registry with early_filter (90% drop)",
        filter_runs,
        to_ns_per_op(f_elapsed, filter_runs),
        "drops before actor spawn/lookup",
    )
}

// ============================================================================
// I6. `relega-tokio::RequestQueue` throughput & per-chat scaling
// ============================================================================

#[derive(Clone)]
struct ZeroIoTransport;

impl Transport for ZeroIoTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        _method: &'static str,
        _body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> + Send {
        ready(Ok(
            br#"{"ok":true,"result":{"message_id":1,"date":1,"chat":{"id":1,"type":"private"}}}"#
                .to_vec(),
        ))
    }

    fn post_multipart(
        &self,
        _method: &'static str,
        _form: Multipart,
    ) -> Option<impl Future<Output = io::Result<Vec<u8>>> + Send> {
        Some(ready(Ok(
            br#"{"ok":true,"result":{"message_id":1,"date":1,"chat":{"id":1,"type":"private"}}}"#
                .to_vec(),
        )))
    }
}

async fn bench_i6_request_queue(quick: bool) -> Vec<InternalBenchRow> {
    let total = if quick { 200 } else { 3_000 };
    let mut rows = Vec::new();

    for (label, pacing) in [
        ("RequestQueue Burst (per-chat map)", Pacing::Burst),
        ("RequestQueue Smooth (per-chat map)", Pacing::Smooth),
    ] {
        let cfg = QueueConfig::default()
            .overall_rate(Some(1_000_000))
            .overall_window(Duration::from_secs(1))
            .max_concurrent(Some(256))
            .per_chat(Some(PerChatLimits {
                private_rate: 1_000,
                private_window: Duration::from_secs(1),
                group_rate: 1_000,
                group_window: Duration::from_secs(1),
                idle_ttl: Duration::from_secs(60),
            }))
            .rules([
                QueueRule::new("priority", 1_000_000, Duration::from_secs(1), 0),
                QueueRule::new("default", 1_000_000, Duration::from_secs(1), 5),
            ])
            .pacing(pacing);
        let queue = RequestQueue::new(cfg);
        let client = Client::new(ZeroIoTransport).with_transformer(queue.clone());

        let start = Instant::now();
        for i in 0..total {
            let chat_id = i64::try_from((i % 1_000) + 1).expect("chat_id");
            let _ = client
                .execute(SendMessage::new(chat_id, "ping"))
                .await
                .expect("send via queue");
        }
        let elapsed = start.elapsed();
        queue.shutdown();

        #[expect(clippy::cast_precision_loss, reason = "benchmark ratio")]
        let ns = elapsed.as_secs_f64() * 1e9 / (total as f64);
        rows.push(InternalBenchRow::new(
            "I6-queue",
            label,
            total,
            ns,
            "1,000 dynamic per-chat buckets + ZeroIoTransport",
        ));
    }

    rows
}

// ============================================================================
// I7. `relega-flow` DialogEngine, `relega-i18n`, and `relega-telegram-webapp`
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BenchDialogState {
    clicks: u64,
    selected: String,
}

#[derive(Clone)]
struct DialogMockTransport {
    next_id: Arc<AtomicI64>,
}

impl Transport for DialogMockTransport {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        _body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> + Send {
        let payload = if method == "answerCallbackQuery" {
            br#"{"ok":true,"result":true}"#.to_vec()
        } else {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            format!(
                r#"{{"ok":true,"result":{{"message_id":{id},"date":1,"chat":{{"id":1,"type":"private"}}}}}}"#
            )
            .into_bytes()
        };
        ready(Ok(payload))
    }

    fn post_multipart(
        &self,
        _method: &'static str,
        _form: Multipart,
    ) -> Option<impl Future<Output = io::Result<Vec<u8>>> + Send> {
        Some(ready(Ok(br#"{"ok":true,"result":true}"#.to_vec())))
    }
}

async fn bench_i7_dialog_i18n_webapp(quick: bool) -> Vec<InternalBenchRow> {
    vec![
        bench_i7_dialog_roundtrip(quick).await,
        bench_i7_i18n_plural(quick),
        bench_i7_webapp_hmac(quick),
    ]
}

fn make_dialog_ctx(
    api: Client<DialogMockTransport>,
    callback_query_id: Option<String>,
    pressed_message_id: Option<i64>,
    incoming_is_user_message: bool,
) -> DialogCtx<Client<DialogMockTransport>, ()> {
    DialogCtx {
        api,
        deps: (),
        scope: TurnScope::new(),
        target: ChatTarget::new(100),
        user_id: Some(100),
        callback_query_id,
        pressed_message_id,
        incoming_is_user_message,
        locale: String::from("ru"),
        bot_key: String::from("bot1"),
        session_key: String::from("cs:100:100"),
    }
}

async fn bench_i7_dialog_roundtrip(quick: bool) -> InternalBenchRow {
    let clicks = if quick { 50 } else { 1_000 };
    let transport = DialogMockTransport {
        next_id: Arc::new(AtomicI64::new(1)),
    };
    let api = Client::new(transport);
    let clock = ManualClock::new(1_000);
    let engine = Arc::new(FlowEngine::new(
        KvFlowStore::new(MemoryStore::new(clock.clone())),
        clock,
    ));
    let dialog = Dialog::<BenchDialogState, Client<DialogMockTransport>, (), String>::builder(
        "booking",
        |_| BenchDialogState::default(),
    )
    .window(Window::new(
        "menu",
        |state: &BenchDialogState, _rctx: &RenderCtx<'_>| {
            RenderedWindow::new(
                StyledText::new()
                    .bold("Booking Menu")
                    .text(format!("\nclicks={} slot={}", state.clicks, state.selected)),
                vec![
                    vec![
                        DialogButton::action_arg("18:00", "slot", "18:00"),
                        DialogButton::action_arg("19:30", "slot", "19:30"),
                        DialogButton::action_arg("21:00", "slot", "21:00"),
                    ],
                    vec![DialogButton::action("Done", "done")],
                ],
            )
        },
        |mut state: BenchDialogState, ev: ActionEvent, _ctx| {
            Box::pin(async move {
                state.clicks += 1;
                if let Some(arg) = ev.arg {
                    state.selected = arg;
                }
                Ok(DialogAction::stay(state))
            })
        },
    ))
    .initial("menu")
    .build()
    .expect("build bench dialog");

    let mut reg = FlowRegistry::new(Arc::clone(&engine), "bot1");
    attach_on_command(&mut reg, "book", &dialog).expect("attach dialog");

    let start_ctx = make_dialog_ctx(api.clone(), None, None, true);
    let _ = reg
        .dispatch_input(
            &start_ctx,
            &start_ctx.session_key,
            "u0",
            WaitInput::Command {
                name: String::from("book"),
                args: String::new(),
            },
        )
        .await
        .expect("start dialog");

    let d_start = Instant::now();
    for rev in 1..=u64::try_from(clicks).expect("u64") {
        let cb_id = format!("cb_{rev}");
        let ctx = make_dialog_ctx(api.clone(), Some(cb_id.clone()), Some(1), false);
        let data = format_callback_data("booking", "menu", rev, "slot", Some("19:30"));
        let _ = reg
            .dispatch_input(
                &ctx,
                &ctx.session_key,
                &cb_id,
                WaitInput::Callback {
                    id: cb_id.clone(),
                    data,
                },
            )
            .await
            .expect("dialog click");
    }
    InternalBenchRow::new(
        "I7-ecosys",
        "DialogEngine click round-trip (MemoryStore)",
        clicks,
        to_ns_per_op(d_start.elapsed(), clicks),
        "callback @rev + load + render + editMessageText + save",
    )
}

fn bench_i7_i18n_plural(quick: bool) -> InternalBenchRow {
    let i18n_runs = if quick { 500 } else { 20_000 };
    let rounds = if quick { 3 } else { 7 };
    let mut catalog = Catalog::new("en");
    catalog
        .add_locale(
            "en",
            [
                ("items.one", "{user} ordered {count} item"),
                ("items.other", "{user} ordered {count} items"),
            ],
        )
        .expect("en");
    catalog
        .add_locale(
            "ru",
            [
                ("items.one", "{user} заказал {count} блюдо"),
                ("items.few", "{user} заказал {count} блюда"),
                ("items.many", "{user} заказал {count} блюд"),
                ("items.other", "{user} заказал {count} блюд"),
            ],
        )
        .expect("ru");

    let ns_i18n = measure_sync(rounds, i18n_runs, || {
        let s = black_box(&catalog).translate_count("ru-RU", "items", 23, &[("user", "Аня")]);
        black_box(s);
    });
    InternalBenchRow::new(
        "I7-ecosys",
        "relega-i18n translate_count (ru-RU -> ru plural)",
        i18n_runs,
        ns_i18n,
        "BCP-47 fallback + East Slavic plural + interpolation",
    )
}

fn bench_i7_webapp_hmac(quick: bool) -> InternalBenchRow {
    let webapp_runs = if quick { 200 } else { 5_000 };
    let rounds = if quick { 3 } else { 7 };
    let token = "123456:bench_webapp_secret";
    let raw_init = build_signed_init_data(token, 1_766_900_000);
    let checker = BotSecretVerifier::new(token);
    let policy = VerifyPolicy::default();
    let ns_webapp = measure_sync(rounds, webapp_runs, || {
        let proof = black_box(&checker)
            .parse_and_verify_at(black_box(&raw_init), 1_766_900_050, policy)
            .expect("verify initData");
        black_box(proof);
    });
    InternalBenchRow::new(
        "I7-ecosys",
        "relega-telegram-webapp parse + HMAC-SHA256 verify",
        webapp_runs,
        ns_webapp,
        format!("{}B query string", raw_init.len()),
    )
}

fn build_signed_init_data(bot_token: &str, auth_date: i64) -> String {
    type HmacSha256 = Hmac<Sha256>;
    let auth_str = auth_date.to_string();
    let user_json = r#"{"id":42,"first_name":"Anya","username":"anya_tg","language_code":"ru"}"#;
    let pairs = [
        ("auth_date", auth_str.as_str()),
        ("query_id", "AAHdF6IQAAAAAN0XohDhrOrc"),
        ("user", user_json),
    ];
    let check_string = pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut secret_mac = HmacSha256::new_from_slice(b"WebAppData").expect("hmac");
    secret_mac.update(bot_token.as_bytes());
    let secret = secret_mac.finalize().into_bytes();

    let mut data_mac = HmacSha256::new_from_slice(&secret).expect("hmac");
    data_mac.update(check_string.as_bytes());
    let hash_bytes = data_mac.finalize().into_bytes();
    let mut hash = String::with_capacity(64);
    for b in hash_bytes {
        let _ = write!(hash, "{b:02x}");
    }

    let mut parts: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
        .collect();
    parts.push(format!("hash={hash}"));
    parts.join("&")
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

// ============================================================================
// I8. Storage & Durability Ladder (Memory -> SQLite KV -> DurableHost -> Replay)
// ============================================================================

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BenchAgg {
    total: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BenchFact(i64);

impl Aggregate for BenchAgg {
    type Command = i64;
    type Event = BenchFact;
    type Rejection = &'static str;

    fn decide(&self, cmd: &Self::Command) -> Result<Self::Event, Self::Rejection> {
        if *cmd > 0 {
            Ok(BenchFact(*cmd))
        } else {
            Err("non_positive")
        }
    }

    fn evolve(&self, event: &Self::Event) -> Self {
        Self {
            total: self.total + event.0,
        }
    }
}

struct BenchFactCodec;
impl FactCodec<BenchFact> for BenchFactCodec {
    const CURRENT_VERSION: u32 = 1;
    fn encode(&self, event: &BenchFact) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(event).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }
    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<BenchFact, EventSourcingError> {
        if version != 1 {
            return Err(EventSourcingError::Decode(format!(
                "unsupported fact version {version}"
            )));
        }
        serde_json::from_slice(raw).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }
}

struct BenchSnapCodec;
impl SnapshotCodec<BenchAgg> for BenchSnapCodec {
    const CURRENT_VERSION: u32 = 1;
    fn encode(&self, state: &BenchAgg) -> Result<Vec<u8>, EventSourcingError> {
        serde_json::to_vec(state).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }
    fn decode_version(&self, version: u32, raw: &[u8]) -> Result<BenchAgg, EventSourcingError> {
        if version != 1 {
            return Err(EventSourcingError::Decode(format!(
                "unsupported snapshot version {version}"
            )));
        }
        serde_json::from_slice(raw).map_err(|e| EventSourcingError::Decode(e.to_string()))
    }
}

async fn bench_i8_storage_durability_ladder(quick: bool) -> Vec<InternalBenchRow> {
    let dir = tempdir().expect("tempdir");
    vec![
        bench_i8_memory_kv(quick).await,
        bench_i8_sqlite_kv(dir.path(), quick).await,
        bench_i8_memory_durable(quick),
        bench_i8_sqlite_durable(dir.path(), quick),
        bench_i8_async_sqlite_group_commit(dir.path(), quick).await,
        bench_i8_runner_json_vs_cbor(quick, false).await,
        bench_i8_runner_json_vs_cbor(quick, true).await,
        bench_i8_event_sourced_replay(quick).await,
    ]
}

async fn bench_i8_async_sqlite_group_commit(dir: &Path, quick: bool) -> InternalBenchRow {
    let actors_n = if quick { 16_usize } else { 64_usize };
    let turns_per_actor = if quick { 4_u64 } else { 10_u64 };
    let total_turns = actors_n * usize::try_from(turns_per_actor).expect("usize");
    let payload = br#"{"step":"confirm","name":"Anya","guests":4}"#;

    let host = Arc::new(
        AsyncSqliteDurableHost::open_with_config(
            dir.join("async_group_commit.db"),
            GroupCommitConfig::new()
                .with_max_batch(64)
                .with_linger(Duration::from_micros(200))
                .with_read_pool_size(4),
        )
        .expect("open async sqlite"),
    );

    let started = Instant::now();
    let mut set = JoinSet::new();
    for idx in 0..actors_n {
        let host = Arc::clone(&host);
        set.spawn(async move {
            let addr = format!("chat:{idx}");
            let _ = host.claim_owner(&addr, "worker-1", 1).await.expect("claim");
            for seq in 1..=turns_per_actor {
                let _ = host
                    .admit(&AdmitRequest {
                        address: addr.clone(),
                        receipt_key: format!("gc:{idx}:{seq}"),
                        codec: String::from("cbor"),
                        payload: payload.to_vec(),
                        policy: DeliveryPolicy::EffectivelyOnce,
                        source_id: i64::try_from(seq).ok(),
                        source_stream: Some(String::from("bench")),
                        inbox_capacity: 64,
                    })
                    .await
                    .expect("admit");
                let _ = host
                    .complete_turn(TurnCommit {
                        address: addr.clone(),
                        expected_seq: seq,
                        expected_revision: seq - 1,
                        owner_id: String::from("worker-1"),
                        owner_epoch: 1,
                        kind: TurnCommitKind::Commit {
                            schema_version: 1,
                            next_snapshot: payload.to_vec(),
                            cached_reply: None,
                            operation_key: None,
                            facts: Vec::new(),
                            effects: vec![OutboxSpec {
                                target: String::from("telegram:sendMessage"),
                                payload: b"ok".to_vec(),
                                idempotent: false,
                            }],
                        },
                        receipt_ttl: None,
                    })
                    .await
                    .expect("complete");
                if let Some(effect) = host
                    .claim_next_effect(&addr, "worker-1", 1)
                    .await
                    .expect("claim effect")
                {
                    host.mark_effect_delivered(&effect.id, "worker-1", 1)
                        .await
                        .expect("ack effect");
                }
            }
        });
    }
    while let Some(res) = set.join_next().await {
        res.expect("actor task ok");
    }
    let elapsed = started.elapsed();
    let batches = host.committed_batches();
    let ops = host.committed_ops();
    #[expect(clippy::cast_precision_loss, reason = "average batch size display")]
    let avg_batch = if batches == 0 {
        0.0
    } else {
        ops as f64 / batches as f64
    };
    drop(host);

    InternalBenchRow::new(
        "I8-storage",
        format!("AsyncSqliteDurableHost group commit ({actors_n} actors, WAL+FULL)"),
        total_turns,
        to_ns_per_op(elapsed, total_turns),
        format!("{batches} fsync batches for {ops} write ops (avg {avg_batch:.1} ops/fsync)"),
    )
}

async fn bench_i8_runner_json_vs_cbor(quick: bool, cbor_cached: bool) -> InternalBenchRow {
    let runs = if quick { 200_u64 } else { 3_000_u64 };
    let host = Arc::new(MemoryDurableHost::new(ManualClock::new(1_000)));
    let _ = host
        .claim_owner("agg:hot", "worker-1", 1)
        .expect("claim agg");

    let cfg = DurableRunnerConfig {
        state_cache_capacity: if cbor_cached { 4_096 } else { 0 },
        ..DurableRunnerConfig::default()
    };

    if cbor_cached {
        let runner = AggregateRunner::<_, BenchAgg, _>::cbor(Arc::clone(&host)).with_config(cfg);
        let cmd_bytes = DurableCodec::<i64, i64, ()>::encode_state(&CborDurableCodec, &1_i64)
            .expect("cbor cmd");
        let started = Instant::now();
        for seq in 1..=runs {
            let _ = host
                .admit(&AdmitRequest {
                    address: String::from("agg:hot"),
                    receipt_key: format!("cbor:{seq}"),
                    codec: String::from("cbor"),
                    payload: cmd_bytes.clone(),
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: i64::try_from(seq).ok(),
                    source_stream: Some(String::from("bench")),
                    inbox_capacity: 64,
                })
                .expect("admit");
            let _ = runner
                .step_address("agg:hot", "worker-1", 1)
                .await
                .expect("step");
        }
        let elapsed = started.elapsed();
        let n = usize::try_from(runs).expect("usize");
        InternalBenchRow::new(
            "I8-storage",
            "AggregateRunner (CBOR + hot state cache)",
            n,
            to_ns_per_op(elapsed, n),
            "skips actor decode on cache hit + compact CBOR snapshot",
        )
    } else {
        let runner = AggregateRunner::<_, BenchAgg>::json(Arc::clone(&host)).with_config(cfg);
        let cmd_bytes = serde_json::to_vec(&1_i64).expect("json cmd");
        let started = Instant::now();
        for seq in 1..=runs {
            let _ = host
                .admit(&AdmitRequest {
                    address: String::from("agg:hot"),
                    receipt_key: format!("json:{seq}"),
                    codec: String::from("json"),
                    payload: cmd_bytes.clone(),
                    policy: DeliveryPolicy::EffectivelyOnce,
                    source_id: i64::try_from(seq).ok(),
                    source_stream: Some(String::from("bench")),
                    inbox_capacity: 64,
                })
                .expect("admit");
            let _ = runner
                .step_address("agg:hot", "worker-1", 1)
                .await
                .expect("step");
        }
        let elapsed = started.elapsed();
        let n = usize::try_from(runs).expect("usize");
        InternalBenchRow::new(
            "I8-storage",
            "AggregateRunner (JSON, uncached baseline)",
            n,
            to_ns_per_op(elapsed, n),
            "full host load + JSON state decode every turn",
        )
    }
}

async fn bench_i8_memory_kv(quick: bool) -> InternalBenchRow {
    let payload = br#"{"step":"confirm","name":"Anya","guests":4}"#;
    let mem_runs = if quick { 200 } else { 5_000 };
    let mem = MemoryStore::new(ManualClock::new(1_000));
    let started = Instant::now();
    for i in 0..mem_runs {
        let key = format!("sess:{i}");
        let _ = mem
            .compare_and_set(&key, CasExpected::Absent, payload, None)
            .await
            .expect("mem cas");
    }
    InternalBenchRow::new(
        "I8-storage",
        "MemoryStore::compare_and_set",
        mem_runs,
        to_ns_per_op(started.elapsed(), mem_runs),
        "in-memory baseline (0 fsync)",
    )
}

async fn bench_i8_sqlite_kv(dir: &Path, quick: bool) -> InternalBenchRow {
    let payload = br#"{"step":"confirm","name":"Anya","guests":4}"#;
    let sql_kv_runs = if quick { 20 } else { 100 };
    let sqlite_kv = SqliteStore::open(dir.join("kv.db")).expect("open sqlite kv");
    let started = Instant::now();
    for i in 0..sql_kv_runs {
        let key = format!("sess:{i}");
        let _ = sqlite_kv
            .compare_and_set(&key, CasExpected::Absent, payload, None)
            .await
            .expect("sqlite cas");
    }
    InternalBenchRow::new(
        "I8-storage",
        "SqliteStore::compare_and_set (WAL+FULL)",
        sql_kv_runs,
        to_ns_per_op(started.elapsed(), sql_kv_runs),
        "1 fsync transaction per CAS",
    )
}

fn bench_i8_memory_durable(quick: bool) -> InternalBenchRow {
    let payload = br#"{"step":"confirm","name":"Anya","guests":4}"#;
    let runs = if quick { 200 } else { 3_000 };
    let host = MemoryDurableHost::new(ManualClock::new(1_000));
    let _ = host
        .claim_owner("chat:1", "worker-1", 1)
        .expect("claim mem");
    let started = Instant::now();
    for seq in 1..=u64::try_from(runs).expect("u64") {
        let _ = host
            .admit(&AdmitRequest {
                address: String::from("chat:1"),
                receipt_key: format!("bot1:{seq}"),
                codec: String::from("json"),
                payload: payload.to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: i64::try_from(seq).ok(),
                source_stream: Some(String::from("bench")),
                inbox_capacity: 64,
            })
            .expect("admit mem");
        let _ = host
            .complete_turn(TurnCommit {
                address: String::from("chat:1"),
                expected_seq: seq,
                expected_revision: seq - 1,
                owner_id: String::from("worker-1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: payload.to_vec(),
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: vec![OutboxSpec {
                        target: String::from("telegram:sendMessage"),
                        payload: b"ok".to_vec(),
                        idempotent: false,
                    }],
                },
                receipt_ttl: None,
            })
            .expect("complete mem");
    }
    InternalBenchRow::new(
        "I8-storage",
        "MemoryDurableHost Tx1+Tx2+outbox",
        runs,
        to_ns_per_op(started.elapsed(), runs),
        "full durable state machine in RAM",
    )
}

fn bench_i8_sqlite_durable(dir: &Path, quick: bool) -> InternalBenchRow {
    let payload = br#"{"step":"confirm","name":"Anya","guests":4}"#;
    let runs = if quick { 15 } else { 60 };
    let host = SqliteDurableHost::open(dir.join("durable.db")).expect("open durable");
    let _ = host
        .claim_owner("chat:1", "worker-1", 1)
        .expect("claim sql");
    let started = Instant::now();
    for seq in 1..=u64::try_from(runs).expect("u64") {
        let _ = host
            .admit(&AdmitRequest {
                address: String::from("chat:1"),
                receipt_key: format!("bot1:{seq}"),
                codec: String::from("json"),
                payload: payload.to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: i64::try_from(seq).ok(),
                source_stream: Some(String::from("bench")),
                inbox_capacity: 64,
            })
            .expect("admit sql");
        let _ = host
            .complete_turn(TurnCommit {
                address: String::from("chat:1"),
                expected_seq: seq,
                expected_revision: seq - 1,
                owner_id: String::from("worker-1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: payload.to_vec(),
                    cached_reply: None,
                    operation_key: None,
                    facts: Vec::new(),
                    effects: vec![OutboxSpec {
                        target: String::from("telegram:sendMessage"),
                        payload: b"ok".to_vec(),
                        idempotent: false,
                    }],
                },
                receipt_ttl: None,
            })
            .expect("complete sql");
        if let Some(effect) = host
            .claim_next_effect("chat:1", "worker-1", 1)
            .expect("claim effect")
        {
            host.mark_effect_delivered(&effect.id, "worker-1", 1)
                .expect("ack effect");
        }
    }
    InternalBenchRow::new(
        "I8-storage",
        "SqliteDurableHost Tx1+Tx2+outbox (WAL+FULL)",
        runs,
        to_ns_per_op(started.elapsed(), runs),
        "4 synchronous=FULL commits (admit+complete+claim+ack)",
    )
}

async fn bench_i8_event_sourced_replay(quick: bool) -> InternalBenchRow {
    let replay_facts = 200_u64;
    let replay_host = MemoryDurableHost::new(ManualClock::new(1_000));
    let _ = replay_host
        .claim_owner("agg:1", "worker-1", 1)
        .expect("claim agg");
    let stream_id = address_stream_id("agg:1");
    for seq in 1..=replay_facts {
        let _ = replay_host
            .admit(&AdmitRequest {
                address: String::from("agg:1"),
                receipt_key: format!("agg:{seq}"),
                codec: String::from("json"),
                payload: b"1".to_vec(),
                policy: DeliveryPolicy::EffectivelyOnce,
                source_id: i64::try_from(seq).ok(),
                source_stream: Some(String::from("bench")),
                inbox_capacity: 64,
            })
            .expect("admit agg");
        let _ = replay_host
            .complete_turn(TurnCommit {
                address: String::from("agg:1"),
                expected_seq: seq,
                expected_revision: seq - 1,
                owner_id: String::from("worker-1"),
                owner_epoch: 1,
                kind: TurnCommitKind::Commit {
                    schema_version: 1,
                    next_snapshot: Vec::new(),
                    cached_reply: None,
                    operation_key: None,
                    facts: vec![FactSpec {
                        stream_id: stream_id.clone(),
                        schema_version: 1,
                        payload: serde_json::to_vec(&BenchFact(1)).expect("fact json"),
                    }],
                    effects: Vec::new(),
                },
                receipt_ttl: None,
            })
            .expect("complete agg");
    }
    let replay_runs = if quick { 50 } else { 1_000 };
    let started = Instant::now();
    for _ in 0..replay_runs {
        let snap = EventSourcedReplayEngine::replay(
            &replay_host,
            &stream_id,
            BenchAgg::default(),
            &BenchFactCodec,
            &BenchSnapCodec,
        )
        .await
        .expect("replay");
        assert_eq!(snap.state.total, i64::try_from(replay_facts).expect("i64"));
        black_box(snap);
    }
    InternalBenchRow::new(
        "I8-storage",
        format!("EventSourcedReplayEngine ({replay_facts} facts)"),
        replay_runs,
        to_ns_per_op(started.elapsed(), replay_runs),
        "load + JSON decode + pure Aggregate::evolve",
    )
}

// ============================================================================
// I9. `relega-cluster` Sans-I/O binary codec, CRC32, and Paxos `Replica::step`
// ============================================================================

fn bench_i9_cluster_codec_and_paxos(quick: bool) -> Vec<InternalBenchRow> {
    let mut rows = Vec::new();
    let rounds = if quick { 3 } else { 5 };

    // 1. Bit-by-bit CRC32 throughput across payload sizes
    for (label, bytes_len, runs) in [
        (
            "cluster::codec::crc32 (4 KiB)",
            4 * 1024,
            if quick { 100 } else { 2_000 },
        ),
        (
            "cluster::codec::crc32 (64 KiB)",
            64 * 1024,
            if quick { 20 } else { 250 },
        ),
        (
            "cluster::codec::crc32 (1 MiB)",
            1024 * 1024,
            if quick { 3 } else { 25 },
        ),
    ] {
        let buf = vec![0xA5_u8; bytes_len];
        let ns = measure_sync(rounds, runs, || {
            let sum = crc32(black_box(&buf));
            black_box(sum);
        });
        #[expect(clippy::cast_precision_loss, reason = "throughput MB/s calculation")]
        let mb_s = (bytes_len as f64) / (ns * 1e-9) / (1024.0 * 1024.0);
        rows.push(InternalBenchRow::new(
            "I9-cluster",
            label,
            runs,
            ns,
            format!("{mb_s:.1} MiB/s (slice-by-8)"),
        ));
    }

    // 2. Sans-I/O 3-voter Paxos `sim::Network` slot commit throughput + `Durable` codec
    let slot_count: i64 = if quick { 50 } else { 250 };
    let mut net = SimNetwork::new([1, 2, 3], 64, 5);
    let p_start = Instant::now();
    for id in 1..=slot_count {
        net.propose(
            0,
            1,
            ClusterCommand::enqueue(ChatKey::entity(1, (id % 32) + 1), id, vec![0x42_u8; 128]),
        );
        let _ = net.run(2_000);
    }
    let p_elapsed = p_start.elapsed();
    let slot_runs = usize::try_from(slot_count).expect("slots");
    rows.push(InternalBenchRow::new(
        "I9-cluster",
        format!("Sans-I/O 3-voter Paxos commit ({slot_count} slots)"),
        slot_runs,
        to_ns_per_op(p_elapsed, slot_runs),
        "sim::Network full quorum Prepare+Accept+Learn",
    ));

    let durable = net.disk(0, 1).clone();
    let encoded = encode_durable(&durable);
    let codec_runs = if quick { 20 } else { 200 };
    let ns_enc = measure_sync(rounds, codec_runs, || {
        let bytes = encode_durable(black_box(&durable));
        black_box(bytes);
    });
    let ns_dec = measure_sync(rounds, codec_runs, || {
        let decoded = decode_durable(black_box(&encoded), 4 * 1024 * 1024).expect("decode durable");
        black_box(decoded);
    });
    rows.push(InternalBenchRow::new(
        "I9-cluster",
        format!("encode_durable ({slot_count} log entries)"),
        codec_runs,
        ns_enc,
        format!("{} bytes image", encoded.len()),
    ));
    rows.push(InternalBenchRow::new(
        "I9-cluster",
        format!("decode_durable ({slot_count} log entries)"),
        codec_runs,
        ns_dec,
        format!("{} bytes image + CRC32 verify", encoded.len()),
    ));

    rows
}

#[expect(clippy::cast_precision_loss, reason = "benchmark ns/op calculation")]
fn to_ns_per_op(elapsed: Duration, ops: usize) -> f64 {
    if ops == 0 {
        return 0.0;
    }
    elapsed.as_secs_f64() * 1e9 / (ops as f64)
}
