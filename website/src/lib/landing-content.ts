import type { LayerTrack, Locale } from './site';

export interface ChannelTab {
  id: string;
  label: string;
  file: string;
  badge: string;
  summary: string;
  code: string;
  focusLines: number[];
  docSlug: string;
  docLabel: string;
}

export interface GuaranteeItem {
  symbol: string;
  check: string;
}

export interface CompareEntry {
  framework: string;
  lang: 'rust' | 'python';
  file: string;
  code: string;
  focusLines: number[];
  note: string;
}

export interface ScaleTier {
  stage: string;
  layer: LayerTrack;
  crate: string;
  detail: string;
  docSlug: string;
  atlasLayer: string;
}

export interface LandingCopy {
  metaTitle: string;
  metaDescription: string;
  heroTitleStart: string;
  heroTitleAccent: string;
  heroLead: string;
  heroPrimaryCta: string;
  heroSecondaryCta: string;
  installCmd: string;
  copyLabel: string;
  copiedLabel: string;
  stops: {
    channels: {
      title: string;
      lead: string;
      tabs: ChannelTab[];
    };
    compileTime: {
      title: string;
      lead: string;
      codeTitle: string;
      codeBadge: string;
      code: string;
      focusLines: number[];
      plateTitle: string;
      plateLead: string;
      guarantees: GuaranteeItem[];
      docLabel: string;
    };
    compare: {
      title: string;
      lead: string;
      items: CompareEntry[];
      migrationPrefix: string;
    };
    dialogsAndTests: {
      title: string;
      lead: string;
      dialogTitle: string;
      dialogBadge: string;
      dialogCode: string;
      dialogFocus: number[];
      dialogNote: string;
      dialogLinkLabel: string;
      testTitle: string;
      testBadge: string;
      testCode: string;
      testFocus: number[];
      testNote: string;
      testLinkLabel: string;
    };
    scale: {
      title: string;
      lead: string;
      tiers: ScaleTier[];
      atlasTitle: string;
      atlasLead: string;
      atlasCta: string;
      tlaNote: string;
    };
    terminal: {
      title: string;
      lead: string;
      cards: Array<{
        title: string;
        desc: string;
        href: string;
        layer: LayerTrack;
        external?: boolean;
      }>;
    };
  };
}

const TELEGRAM_SNIPPET = `use relega::telegram::prelude::*;

#[derive(BotCommands, Debug)]
enum Cmd {
    /// Start the bot
    Start,
}

async fn start(_: Cmd, ctx: Ctx) -> BotResult {
    ctx.answer(text!["Welcome! Send any text and I'll ", bold("echo"), " it back."]).await?;
    Ok(Change::Handled)
}

#[tokio::main]
async fn main() -> Result<(), BotError> {
    let router = Router::new()
        .on(bot_commands::<Cmd>(), start)
        .on(text, |Text(body): Text, ctx: Ctx| async move {
            ctx.answer(body).await?;
            Ok(Change::Handled)
        });

    polling_from_env(router)?.sync_commands().run().await
}`;

const DISCORD_SNIPPET = `use std::time::Duration;
use relega::discord::prelude::*;

#[derive(SlashCommands)]
enum OpsCmd {
    #[command(description = "Deploy a release", permissions = Permissions::MANAGE_GUILD)]
    Deploy {
        #[arg(description = "Release tag", autocomplete)]
        tag: String,
    },
}

let router = DiscordRouter::new()
    .auto_defer(Some(Duration::from_millis(2_200)), true)
    .slash::<OpsCmd, _, _>(|ctx, OpsCmd::Deploy { tag }| async move {
        let _grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
        let panel = ui! {
            container(accent = 0x58_65F2) {
                text(format!("### Deploy \`{tag}\`?")),
                row {
                    button(primary, "ops:ship", "Ship"),
                    button(danger, "ops:cancel", "Cancel"),
                }
            }
        };
        ctx.reply_v2(panel, true).await
    });`;

const OMNI_SNIPPET = `use relega::omni::prelude::*;

#[derive(OmniCommands)]
enum DeskCmd {
    /// Open a ticket shared across Telegram, Discord & Web
    Open { subject: String },
}

if let Some(Ok(DeskCmd::Open { subject })) = ev.parse_command::<DeskCmd>() {
    state.subject = Some(subject.clone());
    ctx.screen(
        OmniScreen::new("Support Ticket", OmniRichText::plain(subject))
            .row(vec![OmniButton::primary("esc", "Escalate P1")])
            .with_options(
                ChannelOptions::new()
                    .with_telegram(|t| t.disable_notification = true)
                    .with_discord(|d| d.ephemeral = true)
                    .with_web(|w| w.event_tag = Some("ticket.opened".into())),
            ),
    );
}`;

const COMPILE_SNIPPET = `#[derive(Clone, Copy, CallbackData)]
#[callback(prefix = "ord")]
enum OrderAction {
    Approve { order_id: u64 },
    Refund(u64),
}

async fn approve(
    OrderAction::Approve { order_id }: OrderAction,
    _admin: Grant<IsAdmin>,       // !Sync + !Clone: cannot leak into session state
    db: Res<OrderRepo>,           // checked at compile time against AppDeps
    ctx: Ctx,
) -> BotResult {
    db.approve(order_id).await?;
    ctx.answer(t!(ctx.locale(), "order.approved", id = order_id)).await?;
    Ok(Change::Handled)
}`;

const TELOXIDE_SNIPPET = `// teloxide — dynamic TypeMap DI & manual per-chat locking
let handler = Update::filter_message()
    .branch(dptree::entry().filter_command::<Cmd>().endpoint(handle_cmd));

Dispatcher::builder(bot, handler)
    .dependencies(dptree::deps![db_pool, storage]) // missing dep panics at runtime
    .enable_ctrlc_handler()
    .build()
    .dispatch()
    .await;`;

const AIOGRAM_SNIPPET = `# aiogram v3 — runtime string callbacks & dynamic FSM states
@router.callback_query(F.data.startswith("ord:approve:"))
async def approve(call: CallbackQuery, state: FSMContext, db: OrderRepo):
    order_id = int(call.data.split(":")[2])  # unchecked payload format
    if not await is_admin(call.from_user.id):
        return await call.answer("Forbidden", show_alert=True)
    await db.approve(order_id)
    await call.answer("Approved")`;

const RELEGA_COMPARE_SNIPPET = `// Relega — per-key FIFO actors, static DI, const-checked callbacks & Grant<T>
let router = Router::new()
    .on(callback_data::<OrderAction>(), approve)
    .authorize(check_admin, deny_with_toast);

polling_from_env(router)?
    .with_deps(AppDeps { db })    // missing Res<T> fails at cargo build
    .sync_commands()              // derives allowed_updates statically
    .run()
    .await?;`;

const DIALOG_SNIPPET = `#[derive(DialogForm, Clone, Serialize, Deserialize)]
#[form(id = "register", env = AppDeps, confirm(step = "confirm", btn = "reg.ok"))]
pub struct Registration {
    #[step("name",  ask = "reg.ask_name",  err = "reg.bad_name",  parse = parse_name)]
    pub name: String,
    #[step("email", ask = "reg.ask_email", err = "reg.bad_email", parse = parse_email)]
    pub email: String,
}`;

const TEST_SNIPPET = `use relega_testing::conversation;

#[test]
fn counter_flow() {
    conversation()
        .as_user(1)
        .send("/start")
        .click("+1")
        .expect_reply_containing("Clicks: 1")
        .expect_state(|s| s.clicks == 1)
        .run(counter_bot, Session::default);
}`;

export const LANDING_COPY: Record<Locale, LandingCopy> = {
  en: {
    metaTitle: 'Relega — Stateful bots and multi-channel actors in Rust',
    metaDescription:
      'Typed Rust framework for per-key stateful actors, Telegram Bot API 10.5, native Discord API v10, Omni-Channel bots, ESP32 no_std devices, and replicated Paxos clusters.',
    heroTitleStart: 'One actor core.',
    heroTitleAccent: 'Every channel and scale.',
    heroLead:
      'A typed Rust framework for Telegram Bot API 10.5, native Discord API v10, and shared Omni-Channel actors. One FIFO actor per key, compile-time DSLs, and a #![no_std] core that scales from an ESP32 board to a replicated Paxos cluster.',
    heroPrimaryCta: 'Start building',
    heroSecondaryCta: 'Open Interactive Atlas',
    installCmd: 'cargo add relega',
    copyLabel: 'Copy',
    copiedLabel: 'Copied',
    stops: {
      channels: {
        title: 'One core, three native channel stacks',
        lead: 'Compile only the channels you enable. Run Telegram Bot API 10.5, 100% native Discord API v10 (zero twilight), or one shared Omni-Channel actor that syncs live state across Telegram, Discord, and Web.',
        tabs: [
          {
            id: 'telegram',
            label: 'Telegram 10.5',
            file: 'src/main.rs',
            badge: 'Bot API 10.5',
            summary:
              'Derives allowed_updates, syncs /commands automatically, streams LLM drafts natively via sendMessageDraft, isolates per-user actors, and drains cleanly on Ctrl+C.',
            code: TELEGRAM_SNIPPET,
            focusLines: [3, 10, 16, 23],
            docSlug: 'bot-api-10.5',
            docLabel: 'Read Telegram 10.5 guide',
          },
          {
            id: 'discord',
            label: 'Native Discord v10',
            file: 'src/discord.rs',
            badge: 'Zero twilight',
            summary:
              '552 OpenAPI 3.1 models, Components V2, Modals V2, Gateway v10 sharding, Voice DAVE E2EE + pure-Rust Lavalink v4, and a 3-second auto-defer watchdog.',
            code: DISCORD_SNIPPET,
            focusLines: [4, 14, 16, 17],
            docSlug: 'discord-guide',
            docLabel: 'Read Discord v10 guide',
          },
          {
            id: 'omni',
            label: 'Omni-Channel',
            file: 'src/desk.rs',
            badge: 'Telegram + Discord + Web',
            summary:
              'Write one actor and one screen definition. Users link accounts once with /link <code> and continue the exact same persisted session across platforms.',
            code: OMNI_SNIPPET,
            focusLines: [3, 11, 14, 16],
            docSlug: 'omni-channel',
            docLabel: 'Read Omni-Channel guide',
          },
        ],
      },
      compileTime: {
        title: 'Bugs fail at cargo build, not in production',
        lead: 'Relega shifts dependency wiring, permission proofs, callback wire budgets, dialog transitions, and i18n keys into Rust types and zero-dependency proc macros.',
        codeTitle: 'handlers/orders.rs',
        codeBadge: 'relega-macros',
        code: COMPILE_SNIPPET,
        focusLines: [1, 10, 11, 15],
        plateTitle: 'Verified before the binary links',
        plateLead: 'Every check runs at compile time with zero runtime reflection or dynamic TypeMap panics.',
        guarantees: [
          { symbol: 'CallbackData / CustomId', check: 'Enforces 64-byte Telegram and 100-byte Discord limits with const assertions.' },
          { symbol: 'Grant<T> (!Sync !Clone)', check: 'Capability proofs verify authorization in the type system and cannot leak into session state.' },
          { symbol: 'Provides<T> + Res<T>', check: 'Missing services fail to compile instead of panicking on the first update.' },
          { symbol: 'dialog! / DialogForm', check: 'Catches broken step targets and fences stale button clicks with @<rev>.' },
          { symbol: 't! / t_plural!', check: 'Validates every translation key and parameter against your catalog at build time.' },
        ],
        docLabel: 'Explore all compile-time DSLs',
      },
      compare: {
        title: 'One stateful handler, three frameworks',
        lead: 'Compare how dependency injection, callback decoding, and authorization behave when a handler grows past a demo.',
        items: [
          {
            framework: 'teloxide',
            lang: 'rust',
            file: 'teloxide.rs',
            code: TELOXIDE_SNIPPET,
            focusLines: [6],
            note: 'Flexible dptree pipelines, but dependencies live in a runtime TypeMap — a missing dependency compiles fine and panics when the branch executes.',
          },
          {
            framework: 'aiogram v3',
            lang: 'python',
            file: 'aiogram_bot.py',
            code: AIOGRAM_SNIPPET,
            focusLines: [4, 5],
            note: 'Ergonomic Python routers, but callback payloads, FSM state shapes, and permission checks are only discovered when a user clicks them at runtime.',
          },
          {
            framework: 'Relega',
            lang: 'rust',
            file: 'relega_bot.rs',
            code: RELEGA_COMPARE_SNIPPET,
            focusLines: [2, 3, 6],
            note: 'Per-key FIFO mailboxes stop double-click races; missing dependencies, invalid callbacks, and unchecked admin handlers fail at cargo build.',
          },
        ],
        migrationPrefix: 'Migrating from',
      },
      dialogsAndTests: {
        title: 'Live single-message UIs and millisecond offline tests',
        lead: 'Build persisted multi-step wizards with nine managed widgets, then test the real router and state machine offline without tokens, sockets, or Tokio.',
        dialogTitle: 'forms/register.rs',
        dialogBadge: 'DialogForm + @rev',
        dialogCode: DIALOG_SNIPPET,
        dialogFocus: [1, 2, 4, 6],
        dialogNote:
          'Compiles a plain Rust struct into a single-message interactive wizard with Back navigation, stale-click @<rev> fencing, and const-checked callbacks.',
        dialogLinkLabel: 'Live-message dialogs guide',
        testTitle: 'tests/counter.rs',
        testBadge: 'Zero HTTP · Zero Tokio',
        testCode: TEST_SNIPPET,
        testFocus: [5, 7, 8, 9],
        testNote:
          'Drives your actual Bot and Router deterministically in memory. Ships with discord_conversation(), omni_conversation(), and insta UI snapshots.',
        testLinkLabel: 'Testing pyramid guide',
      },
      scale: {
        title: 'From an ESP32 board to a TLA+-verified Paxos cluster',
        lead: 'Keep the same domain aggregate and handler code while swapping the host underneath: RAM, SQLite WAL, PostgreSQL 17, Redis/Valkey, bare-metal flash, or a replicated TCP+mTLS cluster.',
        tiers: [
          {
            stage: 'Local actors',
            layer: 'runtime',
            crate: 'relega-tokio',
            detail: 'Per-key bounded FIFO mailboxes, semaphore admission, panic supervision, and graceful drain.',
            docSlug: 'architecture',
            atlasLayer: 'runtime',
          },
          {
            stage: 'Durable host',
            layer: 'storage',
            crate: 'relega-sqlite · postgres · redis',
            detail: 'Two-transaction intake + commit, outbox Unknown reconciliation, schedules, and compaction.',
            docSlug: 'storage',
            atlasLayer: 'storage',
          },
          {
            stage: 'Embedded & Web',
            layer: 'core',
            crate: 'relega-core · relega-device',
            detail: '#![no_std] + alloc core, 2-slot CRC32 FlashStore, canonical CBOR, MQTT 5, and Axum WebSockets.',
            docSlug: 'esp32',
            atlasLayer: 'core',
          },
          {
            stage: 'Replicated cluster',
            layer: 'cluster',
            crate: 'relega-cluster · cluster-net',
            detail: 'Sans-I/O Paxos, TCP+mTLS voters, fsync-before-reply, SWIM/HRW live handoff, Joint Consensus.',
            docSlug: 'cluster',
            atlasLayer: 'cluster',
          },
        ],
        atlasTitle: 'Inspect every boundary in the Interactive Atlas',
        atlasLead:
          'Walk through the 5 isometric architecture layers, step-by-step message flows, crash recovery paths, and exact Cargo test suites.',
        atlasCta: 'Launch Architecture Atlas',
        tlaNote: 'Consensus and ownership handoff protocols are model-checked in TLC across >105M reachable states with 0 invariant violations.',
      },
      terminal: {
        title: 'Ready to wire your first relay?',
        lead: 'Pick a path into the documentation, inspect the architecture blueprint, or browse the generated Rust API.',
        cards: [
          {
            title: 'Documentation Hub',
            desc: 'Reading paths across Telegram 10.5, Discord v10, Omni-Channel, dialogs, storage, and operations.',
            href: '/docs/',
            layer: 'core',
          },
          {
            title: 'Interactive Atlas',
            desc: 'Exploded 5-layer PCB architecture map, animated message scenarios, and verification index.',
            href: '/atlas/',
            layer: 'channels',
          },
          {
            title: 'Rustdoc API Reference',
            desc: 'Complete generated documentation across all workspace crates, traits, and macros.',
            href: '/api/relega/index.html',
            layer: 'runtime',
          },
          {
            title: 'Runnable Examples',
            desc: '13 self-contained examples covering Telegram, Discord, Omni-Channel, WebRooms, ESP32, and Paxos.',
            href: 'https://github.com/bondiano/relega/blob/main/examples/README.md',
            layer: 'cluster',
            external: true,
          },
        ],
      },
    },
  },
  ru: {
    metaTitle: 'Relega: stateful-боты и омниканальные акторы на Rust',
    metaDescription:
      'Типизированный Rust-фреймворк для акторов по ключам, Telegram Bot API 10.5, нативного Discord API v10, омниканальных систем, ESP32 без std и реплицируемых кластеров Paxos.',
    heroTitleStart: 'Одно ядро акторов.',
    heroTitleAccent: 'Любой канал и масштаб.',
    heroLead:
      'Типизированный Rust-фреймворк для Telegram Bot API 10.5, нативного Discord API v10 и общих омниканальных акторов. Отдельная FIFO-очередь на каждого пользователя, DSL с проверкой на этапе компиляции и #![no_std]-ядро для запуска на ESP32, одном сервере или в кластере Paxos.',
    heroPrimaryCta: 'Начать работу',
    heroSecondaryCta: 'Открыть Атлас архитектуры',
    installCmd: 'cargo add relega',
    copyLabel: 'Копировать',
    copiedLabel: 'Скопировано',
    stops: {
      channels: {
        title: 'Одно ядро и три нативных стека каналов',
        lead: 'Компилируются только те каналы, которые вы включили. Запускайте Telegram Bot API 10.5, полностью нативный Discord API v10 без twilight или одного общего омниканального актора с единой сессией в Telegram, Discord и Web.',
        tabs: [
          {
            id: 'telegram',
            label: 'Telegram 10.5',
            file: 'src/main.rs',
            badge: 'Bot API 10.5',
            summary:
              'Автоматически выводит allowed_updates и синхронизирует /commands, стримит черновики LLM через sendMessageDraft, изолирует акторы по пользователям и аккуратно завершает работу по Ctrl+C.',
            code: TELEGRAM_SNIPPET,
            focusLines: [3, 10, 16, 23],
            docSlug: 'bot-api-10.5',
            docLabel: 'Гайд по Telegram 10.5',
          },
          {
            id: 'discord',
            label: 'Нативный Discord v10',
            file: 'src/discord.rs',
            badge: 'Без twilight',
            summary:
              '552 модели OpenAPI 3.1, Components V2, Modals V2, шардинг Gateway v10, Voice DAVE E2EE, чистый Lavalink v4 на Rust и автоматический defer до 3 секунд.',
            code: DISCORD_SNIPPET,
            focusLines: [4, 14, 16, 17],
            docSlug: 'discord-guide',
            docLabel: 'Гайд по Discord v10',
          },
          {
            id: 'omni',
            label: 'Омниканальность',
            file: 'src/desk.rs',
            badge: 'Telegram + Discord + Web',
            summary:
              'Пишете одного актора и одно описание экрана. Пользователь один раз связывает аккаунты командой /link <code> и продолжает ту же сессию на любой платформе.',
            code: OMNI_SNIPPET,
            focusLines: [3, 11, 14, 16],
            docSlug: 'omni-channel',
            docLabel: 'Гайд по омниканальным акторам',
          },
        ],
      },
      compileTime: {
        title: 'Ошибки ловятся на cargo build, до продакшена',
        lead: 'Relega переносит связывание зависимостей, проверку прав доступа, лимиты callback-строк, переходы диалогов и ключи переводов в систему типов Rust и процедурные макросы без внешних зависимостей.',
        codeTitle: 'handlers/orders.rs',
        codeBadge: 'relega-macros',
        code: COMPILE_SNIPPET,
        focusLines: [1, 10, 11, 15],
        plateTitle: 'Проверено до сборки бинарника',
        plateLead: 'Каждое ограничение проверяется компилятором без рефлексии в рантайме и паник динамического TypeMap.',
        guarantees: [
          { symbol: 'CallbackData / CustomId', check: 'Константные проверки лимита 64 байта для Telegram и 100 байт для Discord.' },
          { symbol: 'Grant<T> (!Sync !Clone)', check: 'Доказательства прав проверяются в сигнатуре обработчика и не могут утечь в состояние сессии.' },
          { symbol: 'Provides<T> + Res<T>', check: 'Отсутствующий сервис не скомпилируется вместо паники на первом сообщении.' },
          { symbol: 'dialog! / DialogForm', check: 'Компилятор ловит битые переходы шагов, а ревизия @<rev> отсекает устаревшие клики.' },
          { symbol: 't! / t_plural!', check: 'Проверка каждого ключа локализации и параметров по каталогу на этапе сборки.' },
        ],
        docLabel: 'Все compile-time DSL',
      },
      compare: {
        title: 'Один stateful-обработчик в трёх фреймворках',
        lead: 'Сравнение того, как ведут себя зависимости, разбор кнопок и права доступа, когда бот вырастает из прототипа.',
        items: [
          {
            framework: 'teloxide',
            lang: 'rust',
            file: 'teloxide.rs',
            code: TELOXIDE_SNIPPET,
            focusLines: [6],
            note: 'Гибкие цепочки dptree, но зависимости лежат в рантаймовом TypeMap: забытая зависимость компилируется без ошибок и паникует только при вызове ветки.',
          },
          {
            framework: 'aiogram v3',
            lang: 'python',
            file: 'aiogram_bot.py',
            code: AIOGRAM_SNIPPET,
            focusLines: [4, 5],
            note: 'Удобные роутеры на Python, но формат callback-строки, структура состояния FSM и проверки прав проверяются только в момент клика пользователя.',
          },
          {
            framework: 'Relega',
            lang: 'rust',
            file: 'relega_bot.rs',
            code: RELEGA_COMPARE_SNIPPET,
            focusLines: [2, 3, 6],
            note: 'FIFO-очереди по ключам убирают гонки двойных кликов, а пропущенные зависимости, битые callback-данные и незащищённые админ-обработчики падают на cargo build.',
          },
        ],
        migrationPrefix: 'Миграция с',
      },
      dialogsAndTests: {
        title: 'Живые односообщенческие UI и оффлайн-тесты за миллисекунды',
        lead: 'Опишите форму структурой Rust для пошагового диалога с 9 виджетами, а затем прогоните настоящий роутер и машину состояний в памяти без токенов, HTTP и Tokio.',
        dialogTitle: 'forms/register.rs',
        dialogBadge: 'DialogForm + @rev',
        dialogCode: DIALOG_SNIPPET,
        dialogFocus: [1, 2, 4, 6],
        dialogNote:
          'Превращает обычную структуру Rust в интерактивный мастер в одном сообщении с кнопкой «Назад», защитой @<rev> от старых кликов и проверкой длины callback.',
        dialogLinkLabel: 'Гайд по живым диалогам',
        testTitle: 'tests/counter.rs',
        testBadge: 'Без HTTP · Без Tokio',
        testCode: TEST_SNIPPET,
        testFocus: [5, 7, 8, 9],
        testNote:
          'Запускает настоящий Bot и Router детерминированно в памяти. В комплекте есть discord_conversation(), omni_conversation() и снэпшоты экранов insta.',
        testLinkLabel: 'Гайд по тестированию',
      },
      scale: {
        title: 'Один код для памяти, SQLite, ESP32 и кластера Paxos',
        lead: 'Агрегаты и обработчики остаются прежними, пока вы меняете хост под ними: память процесса, SQLite WAL, PostgreSQL 17, Redis/Valkey, флеш-память контроллера или кластер TCP+mTLS.',
        tiers: [
          {
            stage: 'Локальные акторы',
            layer: 'runtime',
            crate: 'relega-tokio',
            detail: 'Ограниченные FIFO-очереди на ключ, семафор приёма, перезапуск после паник и плавное дренирование.',
            docSlug: 'architecture',
            atlasLayer: 'runtime',
          },
          {
            stage: 'Устойчивый хост',
            layer: 'storage',
            crate: 'relega-sqlite · postgres · redis',
            detail: 'Приём и фиксация в двух транзакциях, сверка Unknown в outbox, расписания и компакция журнала.',
            docSlug: 'storage',
            atlasLayer: 'storage',
          },
          {
            stage: 'ESP32 и Web',
            layer: 'core',
            crate: 'relega-core · relega-device',
            detail: 'Ядро #![no_std] + alloc, двухслотовый FlashStore с CRC32, канонический CBOR, MQTT 5 и Axum WebSockets.',
            docSlug: 'esp32',
            atlasLayer: 'core',
          },
          {
            stage: 'Кластер реплик',
            layer: 'cluster',
            crate: 'relega-cluster · cluster-net',
            detail: 'Sans-I/O Paxos, голосующие узлы TCP+mTLS с fsync до ответа, перенос SWIM/HRW и Joint Consensus.',
            docSlug: 'cluster',
            atlasLayer: 'cluster',
          },
        ],
        atlasTitle: 'Разберите каждую границу в Интерактивном атласе',
        atlasLead:
          'Пять изометрических слоёв системы, пошаговые маршруты сообщений, восстановление после сбоев и команды запуска реальных тестов Cargo.',
        atlasCta: 'Открыть Атлас архитектуры',
        tlaNote: 'Протоколы консенсуса и передачи владения проверены моделью TLA+ / TLC более чем на 105M достижимых состояний без нарушений инвариантов.',
      },
      terminal: {
        title: 'Готовы собрать своё первое реле?',
        lead: 'Выберите точку входа: документацию с маршрутами чтения, интерактивный чертёж архитектуры или сгенерированный справочник API.',
        cards: [
          {
            title: 'Центр документации',
            desc: 'Маршруты чтения по Telegram 10.5, Discord v10, омниканальности, диалогам, хранилищам и эксплуатации.',
            href: '/ru/docs/',
            layer: 'core',
          },
          {
            title: 'Интерактивный атлас',
            desc: 'Разнесённая 5-слойная PCB-карта архитектуры, анимированные сценарии обмена и реестр проверок.',
            href: '/ru/atlas/',
            layer: 'channels',
          },
          {
            title: 'Справочник Rustdoc API',
            desc: 'Полная сгенерированная документация по всем крейтам, трейтам и макросам workspace.',
            href: '/api/relega/index.html',
            layer: 'runtime',
          },
          {
            title: 'Рабочие примеры',
            desc: '13 автономных примеров: Telegram, Discord, Omni-Channel, WebRooms, ESP32 и кластер Paxos.',
            href: 'https://github.com/bondiano/relega/blob/main/examples/README.md',
            layer: 'cluster',
            external: true,
          },
        ],
      },
    },
  },
};
