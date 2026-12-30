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

const HERO_LEDGER_SNIPPET = `impl Aggregate for Account {
    fn decide(&self, cmd: Transfer) -> Result<Event> {
        // Double-entry validation: debit == credit, no overdraft
        ensure!(self.available() >= cmd.amount, Refusal::Insufficient);
        Ok(Event::Transferred { id: cmd.id, amount: cmd.amount })
    }
    fn evolve(&mut self, ev: Event) {
        self.debits_posted += ev.amount; // pure, deterministic, no_std
    }
}`;

const HERO_LLM_SNIPPET = `// Native Telegram draft streaming + per-user FIFO actor
async fn ask_llm(Text(prompt): Text, llm: Res<LlmClient>, ctx: Ctx) -> BotResult {
    let tokens = llm.stream_completion(&prompt).await?;
    ctx.stream_draft(tokens).await?; // atomic edit/draft via DraftRegistry
    Ok(Change::Handled)
}`;

const TELEGRAM_LLM_SNIPPET = `use relega::telegram::prelude::*;

#[derive(BotCommands, Debug)]
enum Cmd {
    /// Start an isolated per-user LLM agent session
    Start,
    /// Clear conversation context
    Reset,
}

async fn ask(Text(prompt): Text, llm: Res<LlmClient>, mut s: State<ChatMem>, ctx: Ctx) -> BotResult {
    s.push_user(&prompt);
    let reply = ctx.stream_draft(llm.stream(&s.history)).await?;
    s.push_assistant(reply.text());
    Ok(Change::Set(s.into_inner()))
}

#[tokio::main]
async fn main() -> Result<(), BotError> {
    let router = Router::new()
        .on(bot_commands::<Cmd>(), handle_cmd)
        .on(text, ask);

    polling_from_env(router)?.with_deps(deps).sync_commands().run().await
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

const AGENT_MCP_SNIPPET = `use relega::agent::{
    ApprovalTarget, DurableAgentRunner, ToolApprovalPolicy, ToolOutput, ToolRegistry, ToolSchema,
};
use relega::mcp::{McpClientPool, McpClientServerConfig};

// Remote MCP tools without readOnlyHint=true automatically require HITL approval:
let mcp = McpClientPool::new();
mcp.connect(McpClientServerConfig::streamable_http("ops", "https://mcp.internal/mcp")).await?;

let tools = mcp.register_into(ToolRegistry::new()).register_hitl(
    ToolSchema::read_only("refund_order", "Issue refund", refund_schema),
    ToolApprovalPolicy::RequireApproval {
        target: ApprovalTarget::SelfUser,
        timeout_ms: 300_000,
        allow_edit_args: true,
    },
    |_ctx, args, _grant| async move {
        // !Sync Grant<ToolApproved> proves human authorization before side effects
        Ok(ToolOutput::json(args))
    },
);`;

const TIGERBEETLE_LEDGER_SNIPPET = `use relega_core::domain::Aggregate;

#[derive(Clone, Default)]
pub struct LedgerAccount {
    pub debits_posted: u64,
    pub debits_pending: u64,
    pub credits_posted: u64,
}

impl Aggregate for LedgerAccount {
    type Command = TransferCmd; // carries 128-bit idempotency key
    type Event = LedgerFact;
    type Error = LedgerRefusal;

    fn decide(&self, cmd: &Self::Command) -> Result<Self::Event, Self::Error> {
        match *cmd {
            TransferCmd::Reserve { transfer_id, amount } => {
                let avail = self.credits_posted.saturating_sub(self.debits_posted + self.debits_pending);
                if avail < amount { return Err(LedgerRefusal::ExceedsCredits); }
                Ok(LedgerFact::PendingReserved { transfer_id, amount })
            }
            TransferCmd::PostPending { transfer_id, amount } =>
                Ok(LedgerFact::PendingPosted { transfer_id, amount }),
        }
    }

    fn evolve(&mut self, ev: &Self::Event) {
        match *ev {
            LedgerFact::PendingReserved { amount, .. } => self.debits_pending += amount,
            LedgerFact::PendingPosted { amount, .. } => {
                self.debits_pending -= amount;
                self.debits_posted += amount;
            }
        }
    }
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
    installCmd: 'cargo add relega',
    copyLabel: 'Копировать',
    copiedLabel: 'Скопировано',
    heroCodeTabs: [
      { id: 'ledger', label: 'Account · Double-Entry', code: HERO_LEDGER_SNIPPET },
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
        desc: 'Разбор слоёв, границ консенсуса и транзакционных акторов в духе TigerBeetle: двойная запись, холды и идемпотентность.',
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
            file: 'src/main.rs',
            badge: 'sendMessageDraft · FIFO',
            summary:
              'Нативный стриминг черновиков LLM через `DraftRegistry`, статический вывод `allowed_updates`, публикация `/commands` и защита от гонок при быстрых сообщениях пользователя.',
            code: TELEGRAM_LLM_SNIPPET,
            focusLines: [12, 13, 21],
            docSlug: 'bot-api-10.5',
            docLabel: 'Руководство по Telegram и стримингу',
          },
          {
            id: 'discord',
            label: 'Discord',
            file: 'examples/discord/src/main.rs',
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
            file: 'examples/omnichannel/src/main.rs',
            badge: 'Telegram + Discord + Web',
            summary:
              'Один `OmniActor` ведёт единую сессию сразу в Telegram, Discord и WebSockets. Пользователь связывает аккаунты одноразовым кодом `/link <code>` без потери состояния.',
            code: OMNI_SNIPPET,
            focusLines: [11, 14, 15, 16],
            docSlug: 'omni-channel',
            docLabel: 'Руководство по омниканальности',
          },
          {
            id: 'agent-mcp',
            label: 'AI Agent & MCP',
            file: 'examples/agent/src/lib.rs',
            badge: 'ReAct · HITL · MCP · OTel',
            summary:
              'Журналируемый цикл ReAct поверх `DurableHost`, карточки HITL с `!Sync Grant<ToolApproved>` и правкой аргументов, fail-closed MCP (`rmcp`), `CalmBridge` и трассы OpenTelemetry `gen_ai.*`.',
            code: AGENT_MCP_SNIPPET,
            focusLines: [8, 10, 12, 18],
            docSlug: 'agents',
            docLabel: 'Руководство по AI-агентам и MCP',
          },
        ],
      },
      ledger: {
        plateCode: 'PLATE 02 · ТРАНЗАКЦИОННЫЕ АКТОРЫ',
        title: 'Двойная запись, двухфазные холды и строгая сериализация — в духе TigerBeetle',
        lead: 'Чистый агрегат `Aggregate::decide → evolve` не знает о сети и БД. Каждый счёт или пользовательский ключ обрабатывается строго последовательно, а ошибки прав, зависимостей и лимитов отсекаются на `cargo build`.',
        plateCaption:
          'FIG. 06 — Механизм двойной записи: дебетовый и кредитовый цилиндры связаны атомарным поршнем decide → evolve со стопором коммита над последовательным WAL-журналом.',
        codeTitle: 'ledger_actor.rs',
        codeBadge: '#![no_std] · Aggregate',
        code: TIGERBEETLE_LEDGER_SNIPPET,
        focusLines: [16, 18, 22, 29],
        plateTitle: 'Инварианты уровня компиляции и хранилища',
        plateLead: 'Никаких скрытых паник в рантайме и двойных списаний при повторе сетевого пакета:',
        guarantees: [
          {
            symbol: 'decide → evolve',
            check: 'Чистая валидация без I/O: отказ (`ExceedsCredits`) не мутирует состояние и не создаёт исходящих эффектов.',
          },
          {
            symbol: 'CommandId + Receipt',
            check: 'Повтор с тем же 128-битным ключом возвращает `Duplicate`; изменённый payload — `Conflict`.',
          },
          {
            symbol: 'Grant<T> (!Sync + !Clone)',
            check: 'Доказательство прав нельзя сохранить в сессию или подделать в другом потоке.',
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
        lead: 'Вместо сухих схем — живой кластер из 5 узлов, который можно ломать. Пройдите путь от простого актора до отказоустойчивого консенсуса: переключите рубильник сетевого разрыва, уроните узел кликом, посмотрите на летящие и потерянные пакеты и сравните CRDT с Paxos-кворумом на реальном Rust-коде Relega.',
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
          { num: '05', id: 'kafka-log', title: 'Реплицируемый журнал и Paxos', badge: 'PAXOS CP', concept: 'Почему меньшинство обязано отказать в записи ради единой истории смещений' },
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
            focusLines: [3, 4, 7],
            note: 'FIFO-актор на каждый ключ, `const`-проверка 64 байт callback, непередаваемый токен `Grant<IsAdmin>` и статическая проверка `Res<T>`.',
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
        dialogFocus: [1, 2, 4, 5],
        dialogNote:
          'Переход «Назад», повторный ввод при ошибке парсинга, 9 управляемых виджетов и защита от двойных нажатий вшиты в макрос.',
        dialogLinkLabel: 'Глава «Живые диалоги»',
        testTitle: 'tests/counter.rs',
        testBadge: 'без HTTP · без Tokio',
        testCode: TEST_SNIPPET,
        testFocus: [5, 8, 9, 10],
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
          'Изучите 4 слоя системы, инженерные подходы (FIFO vs замки, Sans-I/O, Outbox Unknown, Epoch Fencing) и живой стенд транзакционных акторов в духе TigerBeetle.',
        dossierCta: 'Открыть раздел «Архитектура»',
        tlaNote:
          'Протоколы консенсуса, передачи владения и реконфигурации проверены TLA+/TLC (0 нарушений безопасности на >105M состояний) и 64-seed DST.',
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
    installCmd: 'cargo add relega',
    copyLabel: 'Copy',
    copiedLabel: 'Copied',
    heroCodeTabs: [
      { id: 'ledger', label: 'Account · Double-Entry', code: HERO_LEDGER_SNIPPET },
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
        desc: 'Deep layer & invariant breakdown plus TigerBeetle-style transactional actors: double-entry, two-phase holds, idempotency.',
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
            file: 'src/main.rs',
            badge: 'sendMessageDraft · FIFO',
            summary:
              'Native LLM draft streaming via `DraftRegistry`, static `allowed_updates` derivation, `/commands` sync, and per-user FIFO mailboxes preventing race conditions.',
            code: TELEGRAM_LLM_SNIPPET,
            focusLines: [12, 13, 21],
            docSlug: 'bot-api-10.5',
            docLabel: 'Telegram & Streaming Guide',
          },
          {
            id: 'discord',
            label: 'Discord',
            file: 'examples/discord/src/main.rs',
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
            file: 'examples/omnichannel/src/main.rs',
            badge: 'Telegram + Discord + Web',
            summary:
              'One `OmniActor` maintains a single live session across Telegram, Discord, and WebSockets. Users link accounts once via `/link <code>` without losing state.',
            code: OMNI_SNIPPET,
            focusLines: [11, 14, 15, 16],
            docSlug: 'omni-channel',
            docLabel: 'Omni-Channel Guide',
          },
          {
            id: 'agent-mcp',
            label: 'AI Agent & MCP',
            file: 'examples/agent/src/lib.rs',
            badge: 'ReAct · HITL · MCP · OTel',
            summary:
              'Journaled ReAct loop over `DurableHost`, `@rev`-fenced HITL cards with `!Sync Grant<ToolApproved>` & Edit Args, fail-closed bidirectional MCP (`rmcp`), `CalmBridge`, and `gen_ai.*` OpenTelemetry spans.',
            code: AGENT_MCP_SNIPPET,
            focusLines: [8, 10, 12, 18],
            docSlug: 'agents',
            docLabel: 'Durable AI Agents & MCP Guide',
          },
        ],
      },
      ledger: {
        plateCode: 'PLATE 02 · TRANSACTIONAL ACTORS',
        title: 'Double-entry transfers, two-phase holds, and strict serialization — TigerBeetle style',
        lead: 'Pure `Aggregate::decide → evolve` touches neither network nor disk. Every account or session key executes strictly in sequence, while missing deps, permissions, and limits fail at `cargo build`.',
        plateCaption:
          'FIG. 06 — Double-entry transfer cutaway: debit and credit brass vaults coupled through an atomic decide → evolve commit lock above an append-only WAL rail.',
        codeTitle: 'ledger_actor.rs',
        codeBadge: '#![no_std] · Aggregate',
        code: TIGERBEETLE_LEDGER_SNIPPET,
        focusLines: [16, 18, 22, 29],
        plateTitle: 'Compile-time & durable storage invariants',
        plateLead: 'Eliminate runtime DI panics and duplicate debits across network retries:',
        guarantees: [
          {
            symbol: 'decide → evolve',
            check: 'Pure I/O-free validation: business refusals (`ExceedsCredits`) leave state unchanged and emit zero effects.',
          },
          {
            symbol: 'CommandId + Receipt',
            check: 'Retries with the same 128-bit key return `Duplicate`; mutated payloads return `Conflict`.',
          },
          {
            symbol: 'Grant<T> (!Sync + !Clone)',
            check: 'Permission proofs cannot leak into persisted session state or cross actor boundaries.',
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
        lead: 'Skip static textbook diagrams and operate a real 5-node cluster right here. Start with a single message-passing actor, flip a physical network-partition breaker, kill and reboot nodes with a click, watch packets drop and retry, and compare CRDT convergence against strict Paxos quorums — every step backed by real Relega Rust code.',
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
          { num: '05', id: 'kafka-log', title: 'Replicated Log & Paxos Quorum', badge: 'PAXOS CP', concept: 'Why a 2-node minority must refuse writes to keep log offsets strictly linearizable' },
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
            focusLines: [3, 4, 7],
            note: 'Per-key FIFO actors, `const`-checked 64-byte callbacks, non-storable `Grant<IsAdmin>`, and compile-time `Res<T>` checks.',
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
        dialogFocus: [1, 2, 4, 5],
        dialogNote:
          'Back navigation, validation retries, 9 managed widgets, and stale-click `@rev` fencing are generated at compile time.',
        dialogLinkLabel: 'Live Dialogs Guide',
        testTitle: 'tests/counter.rs',
        testBadge: 'zero HTTP · zero Tokio',
        testCode: TEST_SNIPPET,
        testFocus: [5, 8, 9, 10],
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
          'Inspect all four strata, engineering approaches (FIFO vs locks, Sans-I/O, Outbox Unknown, Epoch Fencing), and the TigerBeetle-inspired transactional actor workbench.',
        dossierCta: 'Open Architecture Explorer',
        tlaNote:
          'Consensus, ownership handoff, and reconfiguration protocols are model-checked with TLA+/TLC (0 safety violations across >105M states) and 64-seed DST.',
      },
    },
  },
};
