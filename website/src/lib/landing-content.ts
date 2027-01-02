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
  lang: 'rust' | 'python' | 'ts';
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
  archHash: string;
}

export interface CoursePreviewItem {
  num: string;
  id: string;
  title: string;
  badge: string;
  concept: string;
}

export interface QuickstartTrack {
  id: string;
  num: string;
  title: string;
  status: 'available' | 'partial';
  statusLabel: string;
  summary: string;
  command: string;
  primaryHref: string;
  primaryLabel: string;
  secondaryHref: string;
  secondaryLabel: string;
  plannedNote?: string;
}

export interface RoadmapStatusRow {
  area: string;
  availableNow: string;
  plannedNext: string;
  statusBadge: string;
}

export interface LandingCopy {
  metaTitle: string;
  metaDescription: string;
  heroTitleLine1: string;
  heroTitleLine2: string;
  heroLead: string;
  heroPrimaryCta: string;
  heroArchCta: string;
  heroCourseCta: string;
  installCmd: string;
  copyLabel: string;
  copiedLabel: string;
  heroCodeTabs: Array<{
    id: string;
    label: string;
    code: string;
  }>;
  catalog: Array<{
    num: string;
    title: string;
    desc: string;
    href: string;
    icon: 'bots' | 'ledger' | 'course';
  }>;
  quickstarts: {
    plateCode: string;
    title: string;
    lead: string;
    tracks: QuickstartTrack[];
    matrixTitle: string;
    colArea: string;
    colAvailable: string;
    colPlanned: string;
    colStatus: string;
    rows: RoadmapStatusRow[];
  };
  stops: {
    channels: {
      plateCode: string;
      title: string;
      lead: string;
      plateCaption: string;
      tabs: ChannelTab[];
    };
    ledger: {
      plateCode: string;
      title: string;
      lead: string;
      plateCaption: string;
      codeTitle: string;
      codeBadge: string;
      code: string;
      focusLines: number[];
      plateTitle: string;
      plateLead: string;
      guarantees: GuaranteeItem[];
      archCta: string;
      dslLink: string;
    };
    course: {
      plateCode: string;
      title: string;
      lead: string;
      highlights: string[];
      plateCaption: string;
      ctaLabel: string;
      archLinkLabel: string;
      lessons: CoursePreviewItem[];
    };
    compare: {
      plateCode: string;
      title: string;
      lead: string;
      items: CompareEntry[];
      migrationPrefix: string;
    };
    dialogsAndTests: {
      plateCode: string;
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
      plateCode: string;
      title: string;
      lead: string;
      tiers: ScaleTier[];
      dossierTitle: string;
      dossierLead: string;
      dossierCta: string;
      tlaNote: string;
    };
  };
}

const HERO_LEDGER_SNIPPET = `use relega::domain::Aggregate;

struct Account(u64);
impl Aggregate for Account {
    type Command = u64;
    type Event = u64;
    type Rejection = &'static str;

    fn decide(&self, debit: &u64) -> Result<u64, Self::Rejection> {
        self.0.checked_sub(*debit).ok_or("Insufficient funds")
    }
    fn evolve(&self, balance: &u64) -> Self { Self(*balance) }
}`;

const HERO_LLM_SNIPPET = `use relega::runtime::DraftRegistry;
use relega::telegram::client::stream::DraftTarget;

// Share this registry with the polling or webhook runtime.
let drafts = DraftRegistry::new();
let active = drafts.start(DraftTarget::new(42));
let target = active.target();
let cancel = active.signal();
let config = active.config();`;

const TELEGRAM_LLM_SNIPPET = `use relega::telegram::prelude::*;
use relega::telegram::client::stream::{
    DraftTarget, TextChunkStream, stream_draft,
};
use relega::runtime::{DraftRegistry, TokioStreamClock};

async fn send_completion(
    api: &Telegram,
    drafts: &DraftRegistry,
    private_chat_id: i64,
    tokens: impl TextChunkStream,
) -> Result<(), BotError> {
    let active = drafts.start(DraftTarget::new(private_chat_id));
    stream_draft(
        api,
        active.target(),
        tokens,
        &TokioStreamClock::new(),
        &active.signal(),
        &active.config(),
    ).await?;
    Ok(())
}`;

const DISCORD_SNIPPET = `use std::time::Duration;
use relega_discord::prelude::*;

#[derive(SlashCommands)]
enum OpsCmd {
    #[command(description = "Deploy a release", permissions = Permissions::MANAGE_GUILD)]
    Deploy {
        #[arg(description = "Release tag", autocomplete)]
        tag: String,
    },
}

let router = DiscordRouter::<ReqwestTransport>::new()
    .auto_defer(Some(Duration::from_millis(2_200)), true)
    .slash::<OpsCmd, _, _>(|ctx, OpsCmd::Deploy { tag }| async move {
        let _grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
        let panel = ui! {
            container(accent = 0xCF_4520) {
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
    /// Open a support ticket
    Open { subject: String },
}

fn open_ticket(ctx: &OmniCtx, ev: OmniEvent) {
    if let Some(Ok(DeskCmd::Open { subject })) = ev.parse_command::<DeskCmd>() {
        ctx.screen(
            OmniScreen::new("Support ticket", OmniRichText::plain(subject))
                .row(vec![OmniButton::primary("esc", "Escalate")])
                .with_options(
                    ChannelOptions::new()
                        .with_telegram(|t| t.disable_notification = true)
                        .with_discord(|d| d.ephemeral = true)
                        .with_web(|w| w.event_tag = Some("ticket.opened".into())),
                ),
        );
    }
}`;

const AGENT_MCP_SNIPPET = `use relega::agent::{ToolApprovalPolicy, ToolOutput, ToolRegistry};
use relega::mcp::{McpClientPool, McpClientServerConfig};
use serde_json::json;

async fn tools(endpoint: &str) -> Result<ToolRegistry, relega::mcp::McpError> {
    let pool = McpClientPool::new();
    pool.connect(McpClientServerConfig::streamable_http("ops", endpoint)).await?;

    Ok(pool.register_into(ToolRegistry::new()).register_hitl(
        "approve_order",
        "Confirm the order after human review",
        json!({"type": "object", "properties": {"id": {"type": "string"}},
               "required": ["id"]}),
        ToolApprovalPolicy::require_self(),
        |_ctx, args| async move {
            Ok(ToolOutput::json(json!({"approved": args["id"]})))
        },
    ))
}`;

const LEDGER_ACTOR_SNIPPET = `use relega::domain::Aggregate;

// One outstanding reservation per account.
#[derive(Clone, Copy)]
struct Account { available: u64, pending: Option<u64> }
enum Command { Reserve(u64), Post, Void }
enum Refusal { ExceedsCredits, AlreadyHeld, NoHold }

impl Aggregate for Account {
    type Command = Command;
    type Event = Account;
    type Rejection = Refusal;

    fn decide(&self, cmd: &Command) -> Result<Account, Refusal> {
        match (cmd, self.pending) {
            (Command::Reserve(amount), None) => Ok(Account {
                available: self.available.checked_sub(*amount)
                    .ok_or(Refusal::ExceedsCredits)?,
                pending: Some(*amount),
            }),
            (Command::Reserve(_), Some(_)) => Err(Refusal::AlreadyHeld),
            (Command::Post, Some(_)) => Ok(Account { pending: None, ..*self }),
            (Command::Void, Some(amount)) => Ok(Account {
                available: self.available + amount, pending: None,
            }),
            (_, None) => Err(Refusal::NoHold),
        }
    }

    fn evolve(&self, event: &Account) -> Self { *event }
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

const AIOGRAM_SNIPPET = `# aiogram — runtime string callbacks & dynamic FSM states
@router.callback_query(F.data.startswith("ord:approve:"))
async def approve(call: CallbackQuery, state: FSMContext, db: OrderRepo):
    order_id = int(call.data.split(":")[2])  # unchecked payload format
    if not await is_admin(call.from_user.id):
        return await call.answer("Forbidden", show_alert=True)
    await db.approve(order_id)
    await call.answer("Approved")`;

const GRAMMY_SNIPPET = `// grammY (TypeScript) — regex callbacks & middleware-injected context
bot.callbackQuery(/^ord:approve:(\\d+)$/, async (ctx) => {
  const orderId = Number(ctx.match[1]); // parsed at runtime via regex
  if (!(await isAdmin(ctx.from.id))) {
    return ctx.answerCallbackQuery({ text: "Forbidden", show_alert: true });
  }
  await ctx.db.approve(orderId);        // relies on runtime middleware setup
  await ctx.answerCallbackQuery({ text: "Approved" });
});`;

const RELEGA_COMPARE_SNIPPET = `use relega::telegram::prelude::*;

#[derive(CallbackData, Debug, Clone)]
#[callback(prefix = "ord")]
enum Order { Approve(u64) }

struct IsAdmin;

async fn approve(cb: Callback<Order>, _: Grant<IsAdmin>, ctx: Ctx) -> BotResult {
    let Order::Approve(id) = cb.data;
    ctx.answer_toast(format!("Approved #{id}")).await?;
    Ok(Change::Handled)
}

fn routes(admin_id: i64) -> impl Plugin<(), BotError, Telegram> {
    Router::new()
        .on(callback_data::<Order>(), approve)
        .authorize(
            move |ctx: Ctx| async move {
                Ok(if ctx.sender_id() == Some(admin_id) {
                    Access::Allow(IsAdmin)
                } else { Access::Deny(()) })
            },
            |_: (), ctx: Ctx| async move {
                ctx.answer_alert("Forbidden").await?;
                Ok(Change::Handled)
            },
        )
}`;

const DIALOG_SNIPPET = `use relega_flow::{DialogForm, dialog::{EmailInput, NonEmptyText}};
use serde::{Deserialize, Serialize};

#[derive(DialogForm, Clone, Serialize, Deserialize)]
#[form(id = "register", confirm(step = "confirm", btn = "Confirm"))]
struct Registration {
    #[step("name", ask = "Name?", err = "Enter your name")]
    name: NonEmptyText,
    #[step("email", ask = "Email?", err = "Invalid email")]
    email: EmailInput,
}`;

const TEST_SNIPPET = `use relega::telegram::prelude::*;
use relega_testing::{conversation, mock::MockClient};

#[test]
fn echo_flow() {
    async fn echo(Text(body): Text, ctx: Ctx<MockClient>) -> BotResult {
        ctx.answer(body).await?;
        Ok(Change::Handled)
    }

    conversation()
        .as_user(1)
        .send("Hello")
        .expect_reply("Hello")
        .run(|api| Bot::new(api).plugin(Router::new().on(text, echo)), || ());
}`;

export const LANDING_COPY: Record<Locale, LandingCopy> = {
  ru: {
    metaTitle: 'Relega — Stateful-акторы, транзакции и распределённые системы на Rust',
    metaDescription:
      'Типизированный Rust-фреймворк для распределённых акторов, транзакционных реестров двойной записи, Paxos-кластеров и ботов Telegram, Discord и LLM на компактном ядре #![no_std].',
    heroTitleLine1: 'Один актор.',
    heroTitleLine2: 'Любой масштаб.',
    heroLead:
      'Типизированный Rust-фреймворк для распределённых акторов, транзакционных реестров двойной записи, Paxos-кластеров и стриминг-ботов на компактном ядре #![no_std].',
    heroPrimaryCta: 'Быстрый старт',
    heroArchCta: 'Архитектура',
    heroCourseCta: 'Курсы',
    installCmd: 'cargo add relega -F tokio --git https://github.com/bondiano/relega.git',
    copyLabel: 'Копировать',
    copiedLabel: 'Скопировано',
    heroCodeTabs: [
      { id: 'ledger', label: 'Account · Aggregate', code: HERO_LEDGER_SNIPPET },
      { id: 'llm', label: 'Telegram / LLM Draft Turn', code: HERO_LLM_SNIPPET },
    ],
    catalog: [
      {
        num: '01 /',
        title: 'ПРИКЛАДНЫЕ БОТЫ',
        desc: 'Нативный Telegram-клиент со стримингом черновиков LLM, нативный Discord с интерактивными формами и общая омниканальная сессия.',
        href: '#stop-channels',
        icon: 'bots',
      },
      {
        num: '02 /',
        title: 'АРХИТЕКТУРА И ТРАНЗАКЦИИ',
        desc: 'Разбор слоёв, границ консенсуса и транзакционных акторов двойной записи: балансы, холды и идемпотентность.',
        href: '/ru/atlas/',
        icon: 'ledger',
      },
      {
        num: '03 /',
        title: 'ТРИЛОГИЯ КУРСОВ',
        desc: 'Базовый курс по акторам, 6 сетевых стендов (CRDT и Paxos) и реальный WASM TUI relega-observer с инцидентами и Chaos Lab.',
        href: '/ru/course/',
        icon: 'course',
      },
    ],
    quickstarts: {
      plateCode: 'TRACKS · ПЯТЬ ПУТЕЙ БЫСТРОГО СТАРТА',
      title: 'Единый вход в Relega и пять независимых стартовых маршрутов',
      lead: 'Выберите только нужный слой: нативный Telegram или Discord без лишних зависимостей, омниканальный мультичат, распределённые акторы или интерактивную архитектуру.',
      tracks: [
        {
          id: 'telegram',
          num: '01',
          title: 'Telegram SDK',
          status: 'available',
          statusLabel: 'Доступно',
          summary: 'Нативный Bot API 10.5, типобезопасный DSL, стриминг черновиков LLM и початные FIFO-акторы.',
          command: 'relega new --template telegram --storage sqlite my-tg-bot',
          primaryHref: '/ru/docs/telegram-guide/',
          primaryLabel: 'Руководство Telegram',
          secondaryHref: '/ru/docs/dsl/',
          secondaryLabel: 'DSL и диалоги',
          plannedNote: 'В плане 0.5: регулярный контроль схемы Bot API и сравнительные бенчмарки под сбоями.',
        },
        {
          id: 'discord',
          num: '02',
          title: 'Discord SDK',
          status: 'available',
          statusLabel: 'Доступно',
          summary: 'Нативный Gateway, HTTP Interactions (Ed25519), Components/Modals V2 и авто-defer без зависимостей Telegram.',
          command: 'relega new --template discord --storage sqlite my-dc-bot',
          primaryHref: '/ru/docs/discord-guide/',
          primaryLabel: 'Руководство Discord',
          secondaryHref: '/ru/docs/discord-dsl/',
          secondaryLabel: 'Discord DSL',
          plannedNote: 'В плане 0.5: стенды сравнения Gateway/HTTP против Poise/Twilight и контроль OpenAPI.',
        },
        {
          id: 'multichat',
          num: '03',
          title: 'Мультичат (Omni)',
          status: 'partial',
          statusLabel: 'База доступна · 0.5 в работе',
          summary: 'Единый OmniActor для Telegram, Discord, Slack и Web с `/link <code>` и моделью обращений (`OmniKey::SharedCase`).',
          command: 'relega new --template omni --storage sqlite my-omni-bot',
          primaryHref: '/ru/docs/omni-channel/',
          primaryLabel: 'Руководство Omni',
          secondaryHref: '/ru/docs/#quick-start',
          secondaryLabel: 'Матрица стартеров',
          plannedNote: 'В плане 0.5: отдельные очереди адресатов, треды Discord, доставка в Observer и 3-узловой кластер поддержки.',
        },
        {
          id: 'actors',
          num: '04',
          title: 'Акторы и кластер',
          status: 'partial',
          statusLabel: 'Кластер готов · KV 0.5 в работе',
          summary: 'Чистые агрегаты `decide → evolve`, двутранзакционный `DurableHost` (SQLite/Postgres/Redis) и Multi-Slot Paxos.',
          command: 'relega new --template agent --storage sqlite my-actor-app',
          primaryHref: '/ru/docs/cluster/',
          primaryLabel: 'Кластер и репликация',
          secondaryHref: '/ru/docs/storage/',
          secondaryLabel: 'Хранилища и DurableHost',
          plannedNote: 'В плане 0.5: выбор хранилища по сущности, миграция SQLite → кластер и экспериментальный распределённый KV.',
        },
        {
          id: 'architecture',
          num: '05',
          title: 'Архитектура и практикум',
          status: 'partial',
          statusLabel: 'Атлас и курсы доступны · 0.5 в работе',
          summary: '4-слойный Atlas, 3 интерактивных курса (акторы, CRDT/Paxos, WASM Observer) и контракты примеров.',
          command: 'cargo test --locked -p relega-core --test domain_contracts',
          primaryHref: '/ru/atlas/',
          primaryLabel: 'Открыть Атлас',
          secondaryHref: '/ru/course/',
          secondaryLabel: 'Интерактивные курсы',
          plannedNote: 'В плане 0.5: проверка границ домена для внешних проектов и генерация Rust-теста из Observer.',
        },
      ],
      matrixTitle: 'Статус возможностей: доступно сейчас vs. в плане 0.5.0',
      colArea: 'Направление',
      colAvailable: 'Доступно сейчас (0.4 / main)',
      colPlanned: 'В плане 0.5.0',
      colStatus: 'Статус',
      rows: [
        {
          area: 'Стартеры CLI и SDK',
          availableNow: 'Матрица 4×4 (`telegram`/`discord`/`omni`/`agent` × `memory`/`sqlite`/`postgres`/`redis`), проверка HITL после рестарта',
          plannedNext: 'Синхронизация публикации 0.5.0, разведение `stable` и `next`, миграции с teloxide/Poise',
          statusBadge: 'Доступно',
        },
        {
          area: 'Нативные Telegram и Discord',
          availableNow: 'Типизированные DSL, постоянное время проверки webhook / Ed25519, auto-defer, offline `conversation()`',
          plannedNext: 'Регулярный контроль схем Bot API/Discord OpenAPI, стенды скорости с инъекцией сбоев',
          statusBadge: 'Доступно + 0.5',
        },
        {
          area: 'Мультичат поддержки',
          availableNow: 'Адаптеры Telegram/Discord/Slack/Web, `/link`, квитанции `PushReport`, модель `ConversationDirectory`',
          plannedNext: 'Очереди адресатов с RBAC, веб-история с курсорами, правки/вложения, 3-узловая приёмка',
          statusBadge: 'В плане 0.5',
        },
        {
          area: 'Акторы, кластер и KV',
          availableNow: 'Paxos + mTLS + Joint Consensus + Wire v3↔v4 + streaming snapshot + TLA+/DST/Linux Jepsen',
          plannedNext: 'Пример резервирования без чатов, перехват таймеров, миграция SQLite→кластер, распределённый KV',
          statusBadge: 'Ядро готово · KV 0.5',
        },
        {
          area: 'Архитектура и Observer',
          availableNow: 'Контракты двух примеров (`domain_contracts`), Atlas, WASM Observer и 3 трека курсов',
          plannedNext: 'Проверка границ домена в CI, экспорт инцидента и генерация Rust-теста из Observer',
          statusBadge: 'База готова · 0.5',
        },
      ],
    },
    stops: {
      channels: {
        plateCode: 'PLATE 01 · ПРИКЛАДНЫЕ КАНАЛЫ И LLM',
        title: 'Telegram, Discord и LLM-боты поверх единого акторного ядра',
        lead: 'Каналы в Relega — это сменные адаптеры, а не каркас архитектуры. Один актор с изолированной FIFO-очередью обслуживает стриминг токенов LLM, интерактивные формы Discord и общую омниканальную сессию.',
        plateCaption:
          'FIG. 05 — Изометрический коммутатор каналов: центральный актор с FIFO-роликами раздаёт события на Telegram, Discord и потоковую ленту LLM.',
        tabs: [
          {
            id: 'telegram',
            label: 'Telegram & LLM',
            file: 'draft.rs',
            badge: 'sendMessageDraft · FIFO',
            summary:
              'Передайте поток токенов в `stream_draft`. Общий `DraftRegistry` позволяет пользователю остановить генерацию до обработки следующего сообщения.',
            code: TELEGRAM_LLM_SNIPPET,
            focusLines: [13, 14, 19],
            docSlug: 'bot-api-10.5',
            docLabel: 'Руководство по Telegram и стримингу',
          },
          {
            id: 'discord',
            label: 'Discord',
            file: 'deploy.rs',
            badge: 'Нативный Gateway · REST',
            summary:
              'Полностью нативный Discord-стек без внешних обёрток и зависимостей Telegram: `SlashCommands`, макрос `ui!`, авто-defer до 3 секунд и доказательство прав `require_perm`.',
            code: DISCORD_SNIPPET,
            focusLines: [14, 16, 17],
            docSlug: 'discord-guide',
            docLabel: 'Руководство по нативному Discord',
          },
          {
            id: 'omni',
            label: 'Omni-Channel',
            file: 'ticket.rs',
            badge: 'Telegram + Discord + Web',
            summary:
              'Один `OmniActor` ведёт единую сессию сразу в Telegram, Discord и WebSockets. Пользователь связывает аккаунты одноразовым кодом `/link <code>` без потери состояния.',
            code: OMNI_SNIPPET,
            focusLines: [10, 12, 16, 17],
            docSlug: 'omni-channel',
            docLabel: 'Руководство по омниканальности',
          },
          {
            id: 'agent-mcp',
            label: 'AI Agent & MCP',
            file: 'tools.rs',
            badge: 'ReAct · HITL · MCP · OTel',
            summary:
              'Журналируемый цикл ReAct поверх `DurableHost`, карточки HITL с `!Sync Grant<ToolApproved>` и правкой аргументов, fail-closed MCP (`rmcp`), `CalmBridge` и трассы OpenTelemetry `gen_ai.*`.',
            code: AGENT_MCP_SNIPPET,
            focusLines: [7, 9, 14, 16],
            docSlug: 'agents',
            docLabel: 'Руководство по AI-агентам и MCP',
          },
        ],
      },
      ledger: {
        plateCode: 'PLATE 02 · ТРАНЗАКЦИОННЫЕ АКТОРЫ',
        title: 'Двойная запись, двухфазные холды и строгая сериализация',
        lead: 'В примере счёт поддерживает один активный холд. `decide` проверяет остаток и возвращает событие, а `evolve` применяет его без сетевых запросов и записи в БД.',
        plateCaption:
          'FIG. 06 — Механизм двойной записи: дебетовый и кредитовый цилиндры связаны атомарным поршнем decide → evolve со стопором коммита над последовательным WAL-журналом.',
        codeTitle: 'ledger_actor.rs',
        codeBadge: '#![no_std] · Aggregate',
        code: LEDGER_ACTOR_SNIPPET,
        focusLines: [14, 17, 22, 30],
        plateTitle: 'Инварианты уровня компиляции и хранилища',
        plateLead: 'Какие проверки выполняют агрегат, типы и хранилище',
        guarantees: [
          {
            symbol: 'decide → evolve',
            check: 'Чистая валидация без I/O: отказ (`ExceedsCredits`) не мутирует состояние и не создаёт исходящих эффектов.',
          },
          {
            symbol: 'CommandId + Receipt',
            check: '`Entity` хранит последнюю квитанцию. Повтор принятой команды с тем же ID возвращает `Duplicate`, изменение команды с этим ID — `Conflict`.',
          },
          {
            symbol: 'Grant<T> (!Sync + !Clone)',
            check: '`Grant<T>` нельзя клонировать или сохранить в состоянии, которое должно реализовать `Sync`.',
          },
          {
            symbol: 'Res<T> + Provides<T>',
            check: 'Забытая зависимость БД или сервиса ломает сборку `cargo build`, а не прод в 3 часа ночи.',
          },
          {
            symbol: 'Two-Transaction Outbox',
            check: 'Состояние, квитанция и исходящие намерения фиксируются в одной ACID-транзакции SQLite WAL / PostgreSQL.',
          },
        ],
        archCta: 'Открыть стенд транзакционных акторов',
        dslLink: 'Все compile-time DSL',
      },
      course: {
        plateCode: 'PLATE 03 · ПРАКТИКУМ ПО РАСПРЕДЕЛЁННЫМ СИСТЕМАМ',
        title: 'Поймите распределённые сети руками: 6 интерактивных стендов прямо в браузере',
        lead: 'В симуляторе из пяти узлов разорвите сеть, перезапустите узел и проследите за доставкой пакетов. Сравните сходимость CRDT с записью через кворум Paxos.',
        highlights: [
          'Живая сеть из 5 узлов с анимацией пакетов',
          'Рубильник network partition и SIGKILL любого узла',
          'Каждая задача связана с Rust-кодом Relega',
        ],
        plateCaption:
          'FIG. 07 — Трёхузловой кворум Paxos с барабанами балотов, дисками fsync и двухполюсным рубильником сетевого разделения (network partition).',
        ctaLabel: 'Открыть интерактивный практикум',
        archLinkLabel: 'Разбор архитектуры и слоёв',
        lessons: [
          { num: '01', id: 'echo', title: 'Эхо-узел и протокол сообщений', badge: 'RPC', concept: 'Как устроены конверты, корреляция ответов и чистый шаг актора без сокетов' },
          { num: '02', id: 'unique-ids', title: 'Уникальные ID при разрыве связи', badge: 'AP', concept: 'Почему общий счётчик ломается и как генерировать ID без координации' },
          { num: '03', id: 'broadcast', title: 'Рассылка, Gossip и заживление', badge: 'GOSSIP', concept: 'Как узлы доносят потерянные сообщения после восстановления разорванной сети' },
          { num: '04', id: 'g-counter', title: 'Бесконфликтный счётчик (CRDT)', badge: 'CRDT', concept: 'Почему «прочитай + 1 → запиши» теряет инкременты, а вектор max() сходится всегда' },
          { num: '05', id: 'replicated-log', title: 'Реплицируемый журнал и Paxos', badge: 'PAXOS CP', concept: 'Почему меньшинство обязано отказать в записи ради единой истории смещений' },
          { num: '06', id: 'transactions', title: 'Транзакции, CAP и уровни изоляции', badge: 'CAP', concept: 'Переключайте AP против CP и наблюдайте конфликты записей vs строгую сериализацию' },
        ],
      },
      compare: {
        plateCode: 'PLATE 04 · ЧЕСТНОЕ СРАВНЕНИЕ',
        title: 'Один сценарий оплаты на четырёх фреймворках',
        lead: 'Валидация callback, проверка прав администратора и доступ к репозиторию заказов: что падает в рантайме, а что не собирается компилятором.',
        migrationPrefix: 'Подробные руководства по миграции',
        items: [
          {
            framework: 'teloxide',
            lang: 'rust',
            file: 'teloxide_order.rs',
            code: TELOXIDE_SNIPPET,
            focusLines: [6],
            note: '`dptree` хранит зависимости в динамическом `TypeMap`: забытый пул БД компилируется и паникует на первом запросе.',
          },
          {
            framework: 'aiogram',
            lang: 'python',
            file: 'aiogram_order.py',
            code: AIOGRAM_SNIPPET,
            focusLines: [4, 5],
            note: 'Разбор строковых callback и проверка прав происходят в рантайме внутри обработчика без статических гарантий.',
          },
          {
            framework: 'grammY',
            lang: 'ts',
            file: 'grammy_order.ts',
            code: GRAMMY_SNIPPET,
            focusLines: [3, 7],
            note: 'Регулярка для callback и `ctx.db` из middleware проверяются только в рантайме, а строгий per-chat FIFO требует отдельного плагина `sequentialize`.',
          },
          {
            framework: 'Relega',
            lang: 'rust',
            file: 'relega_order.rs',
            code: RELEGA_COMPARE_SNIPPET,
            focusLines: [4, 9, 18],
            note: 'Роутер проверяет отправителя при каждом клике. Обработчик получает `Grant<IsAdmin>` только после разрешения.',
          },
        ],
      },
      dialogsAndTests: {
        plateCode: 'PLATE 05 · ЖИВЫЕ ДИАЛОГИ И ОФФЛАЙН-ТЕСТЫ',
        title: 'Мастера из одной структуры и тесты за миллисекунды',
        lead: 'Опишите форму как Rust-структуру — компилятор соберёт односообщенческий диалог с защитой от устаревших кликов `@rev` и проверкой оффлайн без сети и Tokio.',
        dialogTitle: 'registration.rs',
        dialogBadge: 'DialogForm · @rev',
        dialogCode: DIALOG_SNIPPET,
        dialogFocus: [4, 5, 7, 9],
        dialogNote:
          'Типы `NonEmptyText` и `EmailInput` проверяют ввод. Для шага подтверждения определите `summary` и `on_confirm` перед вызовом `finish`.',
        dialogLinkLabel: 'Глава «Живые диалоги»',
        testTitle: 'tests/echo.rs',
        testBadge: 'без HTTP · без Tokio',
        testCode: TEST_SNIPPET,
        testFocus: [6, 11, 13, 14],
        testNote:
          'Тот же самый `Bot` и `Router` прогоняются локально через `conversation()`, `discord_conversation()`, `omni_conversation()` и `insta`-снэпшоты.',
        testLinkLabel: 'Глава «Тестирование»',
      },
      scale: {
        plateCode: 'PLATE 06 · ТРАЕКТОРИЯ МАСШТАБИРОВАНИЯ',
        title: 'От локальной памяти и ESP32 до реплицируемого Paxos-кластера',
        lead: 'Ядро доменной логики остаётся тем же — меняется только хост владения состоянием и выбранный уровень отказоустойчивости.',
        tiers: [
          {
            stage: 'Локальный прототип',
            layer: 'runtime',
            crate: 'relega-tokio::Registry',
            detail: 'Ограниченные FIFO-очереди по ключу в RAM и изоляция паник без внешних сервисов.',
            docSlug: 'architecture',
            archHash: '#layer/runtime',
          },
          {
            stage: 'SQL-продакшен',
            layer: 'storage',
            crate: 'relega-sqlite · relega-postgres · relega-redis',
            detail: 'SQLite WAL (synchronous=FULL), PostgreSQL и Redis/Valkey с двутранзакционным DurableHost и outbox.',
            docSlug: 'storage',
            archHash: '#layer/storage',
          },
          {
            stage: 'Edge и микроконтроллеры',
            layer: 'core',
            crate: 'relega-core (#![no_std]) · relega-device',
            detail: 'Прямой вызов Aggregate на ESP32-C3/C6 с двухслотовым CRC32 FlashStore и MQTT 5 QoS 1.',
            docSlug: 'esp32',
            archHash: '#layer/core',
          },
          {
            stage: 'Распределённый кластер',
            layer: 'cluster',
            crate: 'relega-cluster · relega-cluster-net',
            detail: 'Sans-I/O Multi-Slot Paxos, TCP+mTLS, fsync DiskReplicaStore, передача владения с epoch fencing и Joint Consensus.',
            docSlug: 'cluster',
            archHash: '#layer/cluster',
          },
        ],
        dossierTitle: 'Интерактивный разбор архитектуры',
        dossierLead:
          'Изучите 4 слоя системы, инженерные подходы (FIFO vs замки, Sans-I/O, Outbox Unknown, Epoch Fencing) и живой стенд транзакционных акторов двойной записи.',
        dossierCta: 'Открыть раздел «Архитектура»',
        tlaNote:
          'Протоколы консенсуса, передачи владения и реконфигурации проверены TLA+/TLC (0 нарушений безопасности на >105M состояний) и 256-seed DST.',
      },
    },
  },
  en: {
    metaTitle: 'Relega — Stateful Actors, Transactions & Distributed Systems in Rust',
    metaDescription:
      'Typed Rust framework for distributed stateful actors, double-entry transactional ledgers, Paxos clusters, and Telegram, Discord, and LLM bots on one #![no_std] core.',
    heroTitleLine1: 'One actor.',
    heroTitleLine2: 'Any scale.',
    heroLead:
      'Typed Rust framework for distributed stateful actors, double-entry transactional ledgers, Paxos clusters, and streaming bots on one compact #![no_std] core.',
    heroPrimaryCta: 'Quick Start',
    heroArchCta: 'Architecture',
    heroCourseCta: 'Courses',
    installCmd: 'cargo add relega -F tokio --git https://github.com/bondiano/relega.git',
    copyLabel: 'Copy',
    copiedLabel: 'Copied',
    heroCodeTabs: [
      { id: 'ledger', label: 'Account · Aggregate', code: HERO_LEDGER_SNIPPET },
      { id: 'llm', label: 'Telegram / LLM Draft Turn', code: HERO_LLM_SNIPPET },
    ],
    catalog: [
      {
        num: '01 /',
        title: 'APPLIED BOTS',
        desc: 'Native Telegram client with LLM draft streaming, native Discord interactive components, and shared omni-channel sessions.',
        href: '#stop-channels',
        icon: 'bots',
      },
      {
        num: '02 /',
        title: 'ARCHITECTURE & LEDGERS',
        desc: 'Deep layer & invariant breakdown plus transactional ledger actors: double-entry, two-phase holds, idempotency.',
        href: '/atlas/',
        icon: 'ledger',
      },
      {
        num: '03 /',
        title: 'INTERACTIVE COURSES',
        desc: 'Actor Model fundamentals, six distributed network labs (CRDT & Paxos), and the real WASM relega-observer TUI with incident cases & Chaos Lab.',
        href: '/course/',
        icon: 'course',
      },
    ],
    quickstarts: {
      plateCode: 'TRACKS · FIVE QUICKSTART PATHS',
      title: 'One entry into Relega, five focused quickstart paths',
      lead: 'Pick only the layer you need: native Telegram or Discord with isolated dependency trees, omnichannel support, distributed actors, or the interactive architecture labs.',
      tracks: [
        {
          id: 'telegram',
          num: '01',
          title: 'Telegram SDK',
          status: 'available',
          statusLabel: 'Available',
          summary: 'Native Bot API 10.5, compile-time DSLs, LLM draft streaming, and per-chat FIFO actors.',
          command: 'relega new --template telegram --storage sqlite my-tg-bot',
          primaryHref: '/docs/telegram-guide/',
          primaryLabel: 'Telegram Guide',
          secondaryHref: '/docs/dsl/',
          secondaryLabel: 'DSLs & Dialogs',
          plannedNote: 'Planned 0.5: periodic Bot API coverage watch and fault-injected comparative benchmarks.',
        },
        {
          id: 'discord',
          num: '02',
          title: 'Discord SDK',
          status: 'available',
          statusLabel: 'Available',
          summary: 'Native Gateway, Ed25519 HTTP Interactions, Components/Modals V2, and auto-defer with zero Telegram deps.',
          command: 'relega new --template discord --storage sqlite my-dc-bot',
          primaryHref: '/docs/discord-guide/',
          primaryLabel: 'Discord Guide',
          secondaryHref: '/docs/discord-dsl/',
          secondaryLabel: 'Discord DSL',
          plannedNote: 'Planned 0.5: Gateway/HTTP benchmarks vs Poise/Twilight and periodic OpenAPI diff watch.',
        },
        {
          id: 'multichat',
          num: '03',
          title: 'Multichat (Omni)',
          status: 'partial',
          statusLabel: 'Core Available · 0.5 In Progress',
          summary: 'Shared OmniActor across Telegram, Discord, Slack, and Web with `/link <code>` and `OmniKey::SharedCase`.',
          command: 'relega new --template omni --storage sqlite my-omni-bot',
          primaryHref: '/docs/omni-channel/',
          primaryLabel: 'Omni Guide',
          secondaryHref: '/docs/#quick-start',
          secondaryLabel: 'Starter Matrix',
          plannedNote: 'Planned 0.5: per-recipient isolated queues, Discord threads, Observer delivery view, and 3-node cluster support.',
        },
        {
          id: 'actors',
          num: '04',
          title: 'Actors & Cluster',
          status: 'partial',
          statusLabel: 'Cluster Ready · KV Planned 0.5',
          summary: 'Pure `decide → evolve` aggregates, two-transaction `DurableHost` (SQLite/Postgres/Redis), and Multi-Slot Paxos.',
          command: 'relega new --template agent --storage sqlite my-actor-app',
          primaryHref: '/docs/cluster/',
          primaryLabel: 'Cluster & Consensus',
          secondaryHref: '/docs/storage/',
          secondaryLabel: 'Storage & DurableHost',
          plannedNote: 'Planned 0.5: per-entity storage routing, SQLite → cluster migration, and experimental distributed KV.',
        },
        {
          id: 'architecture',
          num: '05',
          title: 'Architecture & Labs',
          status: 'partial',
          statusLabel: 'Atlas & Courses Live · 0.5 Tools Planned',
          summary: '4-layer Atlas, 3 interactive courses (Actors, CRDT/Paxos, WASM Observer), and executable domain contracts.',
          command: 'cargo test --locked -p relega-core --test domain_contracts',
          primaryHref: '/atlas/',
          primaryLabel: 'Open Atlas',
          secondaryHref: '/course/',
          secondaryLabel: 'Interactive Courses',
          plannedNote: 'Planned 0.5: external-project domain boundary checker and standalone Rust test export from Observer.',
        },
      ],
      matrixTitle: 'Capability status: available now vs. planned for 0.5.0',
      colArea: 'Track',
      colAvailable: 'Available now (0.4 / main)',
      colPlanned: 'Planned for 0.5.0',
      colStatus: 'Status',
      rows: [
        {
          area: 'CLI Starters & Setup',
          availableNow: 'Verified 4×4 starter matrix (`telegram`/`discord`/`omni`/`agent` × `memory`/`sqlite`/`postgres`/`redis`) and HITL restart recovery in Inspect',
          plannedNext: 'Unified 0.5.0 publish order, `stable`/`next` install split, runnable teloxide/Poise migration guides',
          statusBadge: 'Available',
        },
        {
          area: 'Native Telegram & Discord',
          availableNow: 'Compile-time DSLs, constant-time webhook / Ed25519 verification, auto-defer, offline `conversation()` tests',
          plannedNext: 'Scheduled Bot API & Discord OpenAPI coverage watches, fault-injected comparative benchmarks',
          statusBadge: 'Available + 0.5',
        },
        {
          area: 'Support Multichat',
          availableNow: 'Telegram/Discord/Slack/Web adapters, `/link`, per-recipient `PushReport`, `ConversationDirectory` model',
          plannedNext: 'Per-recipient RBAC queues, cursor Web history, versioned edits/attachments, 3-node acceptance',
          statusBadge: 'Planned 0.5',
        },
        {
          area: 'Actors, Cluster & KV',
          availableNow: 'Paxos + mTLS + Joint Consensus + Wire v3↔v4 + streaming snapshots + TLA+/DST/Linux Jepsen',
          plannedNext: 'Chat-free reservation actor, timer takeover, SQLite → cluster migration, experimental distributed KV',
          statusBadge: 'Core Ready · KV 0.5',
        },
        {
          area: 'Architecture & Observer',
          availableNow: 'Executable contracts for both examples (`domain_contracts`), Atlas, WASM Observer, and 3 course tracks',
          plannedNext: 'CI domain boundary checker for external apps, redacted incident reproducer export, Observer Rust test generator',
          statusBadge: 'Base Ready · 0.5',
        },
      ],
    },
    stops: {
      channels: {
        plateCode: 'PLATE 01 · APPLIED CHANNELS & LLM',
        title: 'Telegram, Discord, and LLM bots on one actor core',
        lead: 'Channels in Relega are replaceable adapters, never the core architecture. One isolated FIFO actor drives streaming LLM tokens, interactive Discord forms, and linked omni-channel sessions.',
        plateCaption:
          'FIG. 05 — Isometric multi-channel switchboard: a central FIFO actor core dispatches cleanly to Telegram, Discord, and a streaming LLM token ticker.',
        tabs: [
          {
            id: 'telegram',
            label: 'Telegram & LLM',
            file: 'draft.rs',
            badge: 'sendMessageDraft · FIFO',
            summary:
              'Pass a token stream to `stream_draft`. Sharing a `DraftRegistry` with the runtime lets the user stop generation before the next message is processed.',
            code: TELEGRAM_LLM_SNIPPET,
            focusLines: [13, 14, 19],
            docSlug: 'bot-api-10.5',
            docLabel: 'Telegram & Streaming Guide',
          },
          {
            id: 'discord',
            label: 'Discord',
            file: 'deploy.rs',
            badge: 'Native Gateway · REST',
            summary:
              '100% native Discord stack with no external wrapper crates and zero Telegram dependencies: `SlashCommands`, `ui!` macro, automatic <3s deferral, and `require_perm` capability proofs.',
            code: DISCORD_SNIPPET,
            focusLines: [14, 16, 17],
            docSlug: 'discord-guide',
            docLabel: 'Native Discord Guide',
          },
          {
            id: 'omni',
            label: 'Omni-Channel',
            file: 'ticket.rs',
            badge: 'Telegram + Discord + Web',
            summary:
              'One `OmniActor` maintains a single live session across Telegram, Discord, and WebSockets. Users link accounts once via `/link <code>` without losing state.',
            code: OMNI_SNIPPET,
            focusLines: [10, 12, 16, 17],
            docSlug: 'omni-channel',
            docLabel: 'Omni-Channel Guide',
          },
          {
            id: 'agent-mcp',
            label: 'AI Agent & MCP',
            file: 'tools.rs',
            badge: 'ReAct · HITL · MCP · OTel',
            summary:
              'Journaled ReAct loop over `DurableHost`, `@rev`-fenced HITL cards with `!Sync Grant<ToolApproved>` & Edit Args, fail-closed bidirectional MCP (`rmcp`), `CalmBridge`, and `gen_ai.*` OpenTelemetry spans.',
            code: AGENT_MCP_SNIPPET,
            focusLines: [7, 9, 14, 16],
            docSlug: 'agents',
            docLabel: 'Durable AI Agents & MCP Guide',
          },
        ],
      },
      ledger: {
        plateCode: 'PLATE 02 · TRANSACTIONAL ACTORS',
        title: 'Double-entry transfers, two-phase holds, and strict serialization',
        lead: 'This account supports one active hold. `decide` checks the balance and returns an event. `evolve` applies it without network or database access.',
        plateCaption:
          'FIG. 06 — Double-entry transfer cutaway: debit and credit brass vaults coupled through an atomic decide → evolve commit lock above an append-only WAL rail.',
        codeTitle: 'ledger_actor.rs',
        codeBadge: '#![no_std] · Aggregate',
        code: LEDGER_ACTOR_SNIPPET,
        focusLines: [14, 17, 22, 30],
        plateTitle: 'Compile-time & durable storage invariants',
        plateLead: 'How the aggregate, type system and storage enforce different guarantees',
        guarantees: [
          {
            symbol: 'decide → evolve',
            check: 'Pure I/O-free validation: business refusals (`ExceedsCredits`) leave state unchanged and emit zero effects.',
          },
          {
            symbol: 'CommandId + Receipt',
            check: '`Entity` keeps the latest receipt. Repeating the committed command returns `Duplicate`. Reusing its ID for a different payload returns `Conflict`.',
          },
          {
            symbol: 'Grant<T> (!Sync + !Clone)',
            check: 'A `Grant<T>` cannot be cloned or stored in session state that must implement `Sync`.',
          },
          {
            symbol: 'Res<T> + Provides<T>',
            check: 'Missing database or service dependencies fail `cargo build` instead of panicking in production.',
          },
          {
            symbol: 'Two-Transaction Outbox',
            check: 'State, receipt, and outbound intents commit atomically in one SQLite WAL or PostgreSQL transaction.',
          },
        ],
        archCta: 'Open Transactional Actor Workbench',
        dslLink: 'All compile-time DSLs',
      },
      course: {
        plateCode: 'PLATE 03 · INTERACTIVE DISTRIBUTED SYSTEMS LAB',
        title: 'Learn distributed networks by breaking them: 6 live cluster simulations in the browser',
        lead: 'Partition a five-node simulation, reboot a node and watch packets drop and retry. Compare CRDT convergence with Paxos quorum writes.',
        highlights: [
          'Live 5-node mesh with animated wire packets',
          'Network partition knife switch & click-to-crash nodes',
          'Every concept mapped to real Relega Rust code',
        ],
        plateCaption:
          'FIG. 07 — Three-voter Paxos cluster with brass ballot drums, fsync storage platters, and a ganged mechanical partition breaker isolating node 3.',
        ctaLabel: 'Launch Interactive Lab',
        archLinkLabel: 'Explore Architecture & Approaches',
        lessons: [
          { num: '01', id: 'echo', title: 'Echo Node & Wire Envelopes', badge: 'RPC', concept: 'How explicit message frames, reply correlation, and I/O-free actor turns work' },
          { num: '02', id: 'unique-ids', title: 'Unique IDs Across Partitions', badge: 'AP', concept: 'Why central counters stall on splits and how nodes mint IDs with zero coordination' },
          { num: '03', id: 'broadcast', title: 'Broadcast, Gossip & Healing', badge: 'GOSSIP', concept: 'How nodes buffer retries and reconcile diverged islands after links recover' },
          { num: '04', id: 'g-counter', title: 'Conflict-Free Counter (CRDT)', badge: 'CRDT', concept: 'Why naive read-add-write loses increments while per-node max() vectors always converge' },
          { num: '05', id: 'replicated-log', title: 'Replicated Log & Paxos Quorum', badge: 'PAXOS CP', concept: 'Why a 2-node minority must refuse writes to keep log offsets strictly linearizable' },
          { num: '06', id: 'transactions', title: 'Transactions, CAP & Isolation', badge: 'CAP', concept: 'Toggle AP vs CP live to contrast split-brain write conflicts against strict serialization' },
        ],
      },
      compare: {
        plateCode: 'PLATE 04 · SIDE-BY-SIDE COMPARISON',
        title: 'One approval handler across four frameworks',
        lead: 'Callback parsing, admin authorization, and repository access: see what crashes at runtime versus what fails cleanly at compile time.',
        migrationPrefix: 'Detailed migration guides',
        items: [
          {
            framework: 'teloxide',
            lang: 'rust',
            file: 'teloxide_order.rs',
            code: TELOXIDE_SNIPPET,
            focusLines: [6],
            note: '`dptree` keeps dependencies in a dynamic `TypeMap`: a missing pool compiles cleanly and panics on first dispatch.',
          },
          {
            framework: 'aiogram',
            lang: 'python',
            file: 'aiogram_order.py',
            code: AIOGRAM_SNIPPET,
            focusLines: [4, 5],
            note: 'String callback splitting and admin checks live at runtime inside the handler with no static contract.',
          },
          {
            framework: 'grammY',
            lang: 'ts',
            file: 'grammy_order.ts',
            code: GRAMMY_SNIPPET,
            focusLines: [3, 7],
            note: 'Regex callback matching and middleware-attached `ctx.db` are checked only at runtime; strict per-chat FIFO needs a separate `sequentialize` plugin.',
          },
          {
            framework: 'Relega',
            lang: 'rust',
            file: 'relega_order.rs',
            code: RELEGA_COMPARE_SNIPPET,
            focusLines: [4, 9, 18],
            note: 'The router checks the sender on every click. The handler receives `Grant<IsAdmin>` only after authorization succeeds.',
          },
        ],
      },
      dialogsAndTests: {
        plateCode: 'PLATE 05 · LIVE DIALOGS & OFFLINE TESTS',
        title: 'Single-struct wizards and millisecond offline tests',
        lead: 'Declare a Rust struct — the compiler builds a persisted single-message dialog with `@rev` stale-click fencing and offline tests requiring zero HTTP or Tokio.',
        dialogTitle: 'registration.rs',
        dialogBadge: 'DialogForm · @rev',
        dialogCode: DIALOG_SNIPPET,
        dialogFocus: [4, 5, 7, 9],
        dialogNote:
          '`NonEmptyText` and `EmailInput` validate the fields. Define `summary` and `on_confirm` before calling `finish` for the confirmation step.',
        dialogLinkLabel: 'Live Dialogs Guide',
        testTitle: 'tests/echo.rs',
        testBadge: 'zero HTTP · zero Tokio',
        testCode: TEST_SNIPPET,
        testFocus: [6, 11, 13, 14],
        testNote:
          'Drive your real `Bot` and `Router` offline with `conversation()`, `discord_conversation()`, `omni_conversation()`, and `insta` snapshots.',
        testLinkLabel: 'Testing Guide',
      },
      scale: {
        plateCode: 'PLATE 06 · SCALING TRAJECTORY',
        title: 'From RAM and ESP32 to a replicated TCP+mTLS Paxos cluster',
        lead: 'Your domain logic stays untouched — swap only the state ownership host to match your durability and fault-tolerance requirements.',
        tiers: [
          {
            stage: 'Local Prototype',
            layer: 'runtime',
            crate: 'relega-tokio::Registry',
            detail: 'Bounded per-key FIFO mailboxes in RAM with panic isolation and zero external infrastructure.',
            docSlug: 'architecture',
            archHash: '#layer/runtime',
          },
          {
            stage: 'SQL Production',
            layer: 'storage',
            crate: 'relega-sqlite · relega-postgres · relega-redis',
            detail: 'SQLite WAL (synchronous=FULL), PostgreSQL, or Redis/Valkey with two-transaction DurableHost and outbox.',
            docSlug: 'storage',
            archHash: '#layer/storage',
          },
          {
            stage: 'Edge & Embedded',
            layer: 'core',
            crate: 'relega-core (#![no_std]) · relega-device',
            detail: 'Direct Aggregate execution on ESP32-C3/C6 with dual-slot CRC32 FlashStore and MQTT 5 QoS 1.',
            docSlug: 'esp32',
            archHash: '#layer/core',
          },
          {
            stage: 'Replicated Cluster',
            layer: 'cluster',
            crate: 'relega-cluster · relega-cluster-net',
            detail: 'Sans-I/O Multi-Slot Paxos, TCP+mTLS voters, fsync DiskReplicaStore, epoch-fenced live handoff & Joint Consensus.',
            docSlug: 'cluster',
            archHash: '#layer/cluster',
          },
        ],
        dossierTitle: 'Interactive Architecture Explorer',
        dossierLead:
          'Inspect all four strata, engineering approaches (FIFO vs locks, Sans-I/O, Outbox Unknown, Epoch Fencing), and the interactive transactional actor workbench.',
        dossierCta: 'Open Architecture Explorer',
        tlaNote:
          'Consensus, ownership handoff, and reconfiguration protocols are model-checked with TLA+/TLC (0 safety violations across >105M states) and 256-seed DST.',
      },
    },
  },
};
