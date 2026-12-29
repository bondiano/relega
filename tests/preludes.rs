//! Prelude & facade isolation tests covering all 6 preludes:
//! - `relega::core::prelude::*` (strictly neutral `#![no_std]`-compatible core)
//! - `relega::prelude::*` (clash-free umbrella prelude without shadowing `core` or `axum`)
//! - `relega::telegram::prelude::*` (self-contained Telegram stack)
//! - `relega::discord::prelude::*` (self-contained native Discord v10 stack)
//! - `relega::omni::prelude::*` (self-contained Omni-Channel stack)
//! - `relega::web::prelude::*` (self-contained Axum WebSocket + `TopicHub` stack)

mod core_prelude_is_neutral_and_clash_free {
    use core::any::type_name;
    use core::fmt::Write as _;

    use relega::core::prelude::*;

    #[derive(BotCommands, Debug, PartialEq, Eq)]
    enum NeutralCmd {
        /// Check health
        Ping,
    }

    #[derive(Scene, Default, Debug, PartialEq, Eq)]
    enum FlowStage {
        #[default]
        Idle,
        Active,
    }

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct Counter(u32);

    impl Aggregate for Counter {
        type Command = u32;
        type Event = u32;
        type Rejection = &'static str;

        fn decide(&self, command: &Self::Command) -> Result<Self::Event, Self::Rejection> {
            if *command == 0 {
                Err("zero")
            } else {
                Ok(*command)
            }
        }

        fn evolve(&self, event: &Self::Event) -> Self {
            Self(self.0 + *event)
        }
    }

    #[test]
    fn core_prelude_exposes_portable_primitives_without_shadowing_core() {
        let mut buf = String::new();
        let _ = write!(&mut buf, "{:?}", FlowStage::Idle.stage());
        assert_eq!(buf, "Idle");
        assert_eq!(FlowStage::Active.stage(), FlowStageStage::Active);

        let parsed = NeutralCmd::parse_text("/ping")
            .expect("command")
            .expect("ping");
        assert_eq!(parsed, NeutralCmd::Ping);

        let addr = Address {
            namespace: 1,
            id: 7_u64,
        };
        let mut entity = Entity::new(addr, Counter::default());
        assert_eq!(
            entity.submit(Envelope {
                address: addr,
                command_id: 1,
                payload: 3,
            }),
            Ok(Submission::Committed)
        );
        assert_eq!(entity.state(), &Counter(3));

        // Verify neutral core types resolve cleanly under `relega::core::prelude::*`.
        let router = Router::<(), (), (), (), _, ()>::for_event();
        let bot_ty = type_name::<Bot<(), (), (), ()>>();
        let actor_ty = type_name::<Actor<(), ()>>();
        let change = Change::<()>::Pass;
        let outcome = Outcome::<()>::Handled;
        let transition: Transition<FlowStage, ()> = Transition::Pass;
        #[cfg(feature = "std")]
        {
            let _scope = TurnScope::new();
            let _wait_ty = type_name::<WaitHandle<(), ()>>();
        }
        let _ = (router, bot_ty, actor_ty, change, outcome, transition);
    }
}

mod umbrella_prelude_is_clash_free_and_never_shadows_core {
    use core::any::type_name;
    use core::fmt::Write as _;
    use core::time::Duration;

    use relega::prelude::*;

    #[test]
    fn umbrella_prelude_combines_enabled_layers_without_collisions() {
        // Rust's built-in `core` crate must never be shadowed by `use relega::prelude::*;`.
        let mut out = String::new();
        let _ = write!(&mut out, "{}ms", Duration::from_millis(5).as_millis());
        assert_eq!(out, "5ms");

        assert_eq!(Change::<()>::Handled, Change::Handled);
        let addr = Address {
            namespace: 1,
            id: 1_u32,
        };
        assert_eq!(addr.id, 1);
        assert!(!type_name::<Address<u32>>().is_empty());

        #[cfg(feature = "telegram")]
        {
            let chat = telegram::ChatId::from(42_i64);
            assert_eq!(chat, telegram::ChatId::from(42_i64));
            let _ = type_name::<telegram::client::Client<()>>();
            #[cfg(feature = "std")]
            let _ = type_name::<telegram::Ctx<()>>();
        }

        #[cfg(feature = "discord")]
        {
            assert!(discord::types::Permissions::MANAGE_GUILD.bits() != 0);
            let _ = type_name::<discord::client::Client<()>>();
            let _ = type_name::<discord::Grant>();
        }

        #[cfg(all(feature = "telegram", feature = "discord"))]
        {
            // Both channel facades coexist cleanly in the same scope via their modules.
            let tg_grant = type_name::<telegram::router::Grant<()>>();
            let dc_grant = type_name::<discord::Grant>();
            assert_ne!(tg_grant, dc_grant);
        }

        #[cfg(feature = "tokio")]
        {
            let _ = type_name::<ActorSystem>();
            let _ = type_name::<TopicHub<String, u64, String>>();
            assert_eq!(CloseReason::Shutdown.code(), 1001);
            let _ = shutdown_signal;
        }

        #[cfg(feature = "flow")]
        {
            let _ = type_name::<FlowOutcome<(), ()>>();
            let _ = type_name::<FlowError<()>>();
        }

        #[cfg(feature = "i18n")]
        {
            let catalog = Catalog::new("en");
            assert_eq!(catalog.default_locale(), "en");
        }

        #[cfg(feature = "omni")]
        {
            let screen = OmniScreen::new("Title", OmniRichText::plain("Body"))
                .with_options(ChannelOptions::new());
            assert_eq!(screen.title, "Title");
            let _ = type_name::<omni::OmniKey>();
        }

        #[cfg(feature = "web")]
        {
            let cfg = web::ws::WsConfig::default();
            assert!(cfg.outgoing_queue_capacity > 0);
        }
    }
}

#[cfg(all(feature = "telegram", feature = "std"))]
mod telegram_prelude_is_self_contained {
    use core::any::type_name;

    use relega::telegram::prelude::*;

    #[derive(BotCommands, Debug)]
    enum Cmd {
        /// Start the bot
        Start,
    }

    #[derive(CallbackData, Debug, Clone, PartialEq, Eq)]
    #[callback(prefix = "p")]
    enum Action {
        Ping,
    }

    async fn start(_: Cmd, ctx: Ctx) -> BotResult {
        ctx.answer(text![
            "Welcome! Send any text and I'll ",
            bold("echo"),
            " it back."
        ])
        .await?;
        Ok(Change::Handled)
    }

    async fn echo(Text(body): Text, ctx: Ctx) -> BotResult {
        ctx.answer(body).await?;
        Ok(Change::Handled)
    }

    async fn on_action(_: Callback<Action>, ctx: Ctx) -> BotResult {
        ctx.answer_toast("ok").await?;
        Ok(Change::Handled)
    }

    #[test]
    fn telegram_quickstart_compiles_with_single_prelude_import() {
        #[cfg(feature = "reqwest")]
        fn check_quickstart(api: Telegram) -> impl Program<(), BotError, Telegram> {
            let router = Router::new()
                .on(bot_commands::<Cmd>(), start)
                .on(text, echo)
                .on(callback_data::<Action>(), on_action);
            Bot::new(api).plugin(router)
        }
        #[cfg(feature = "reqwest")]
        let _ = check_quickstart;

        let packed = Action::Ping.pack().expect("pack");
        assert_eq!(
            Action::unpack(packed.as_str()).expect("unpack"),
            Some(Action::Ping)
        );

        #[cfg(all(feature = "tokio", feature = "reqwest"))]
        {
            let _ = polling_from_env::<Router<(), BotError, Telegram>>;
        }

        #[cfg(feature = "flow")]
        {
            let _ = type_name::<FlowOutcome<(), ()>>();
        }

        #[cfg(feature = "dialog")]
        {
            let _ = type_name::<DialogButton>();
        }

        #[cfg(feature = "i18n")]
        {
            let _catalog = Catalog::new("en");
        }
    }
}

#[cfg(feature = "discord")]
mod discord_prelude_is_self_contained {
    use core::any::type_name;
    use std::time::Duration;

    use relega::discord::prelude::*;
    #[cfg(feature = "discord-ureq")]
    use relega::discord::ureq::UreqTransport;

    #[derive(SlashCommands)]
    enum OpsCmd {
        #[command(
            description = "Deploy a release",
            permissions = Permissions::MANAGE_GUILD
        )]
        Deploy {
            #[arg(description = "Release tag", autocomplete)]
            tag: String,
        },
    }

    #[test]
    fn discord_quickstart_compiles_with_single_prelude_import() {
        let specs = OpsCmd::command_specs();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, "deploy");

        let panel = ui! {
            container(accent = 0x58_65F2) {
                text("### Deploy `v1.0.0`?"),
                row {
                    button(primary, "ops:ship", "Ship"),
                    button(danger, "ops:cancel", "Cancel"),
                }
            }
        };
        assert!(!panel.is_empty());

        assert!(MessageFlags::EPHEMERAL.bits() != 0);
        assert!(GatewayIntents::GUILDS.bits() != 0);
        let cache = InMemoryCache::new(CacheConfig::default());
        assert!(cache.guild(GuildId::new(1)).is_none());
        let _ = Duration::from_millis(2_200);

        #[cfg(feature = "discord-reqwest")]
        {
            let router = DiscordRouter::<ReqwestTransport>::new()
                .auto_defer(Some(Duration::from_millis(2_200)), true)
                .slash::<OpsCmd, _, _>(|ctx, OpsCmd::Deploy { tag }| async move {
                    let _grant: Grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
                    let card = ui! {
                        container(accent = 0x58_65F2) {
                            text(format!("### Deploy `{tag}`?")),
                        }
                    };
                    ctx.reply_v2(card, true).await
                });
            let _ = router;
            assert!(discord("").is_err());
        }

        #[cfg(feature = "discord-ureq")]
        {
            // Blocking ureq stays cleanly scoped under `relega::discord::ureq`.
            let _ = type_name::<UreqTransport>();
        }

        #[cfg(feature = "discord-gateway")]
        {
            let _ = type_name::<ShardGroup>();
        }

        #[cfg(feature = "flow")]
        {
            let _ = type_name::<DiscordDialogScreen>();
        }

        #[cfg(feature = "i18n")]
        {
            assert_eq!(to_discord_locale("en"), Some("en-US"));
            let _catalog = Catalog::new("en");
        }

        #[cfg(feature = "axum")]
        {
            let _ = type_name::<DiscordPublicKey>();
        }
    }
}

#[cfg(feature = "omni")]
mod omni_prelude_is_self_contained {
    use relega::omni::prelude::*;

    #[derive(OmniCommands)]
    enum DeskCmd {
        /// Open a ticket shared across Telegram, Discord & Web
        Open { subject: String },
    }

    #[test]
    fn omni_quickstart_compiles_with_single_prelude_import() {
        let specs = DeskCmd::command_specs();
        assert_eq!(specs.len(), 1);
        assert_eq!(specs[0].name, "open");
        let parsed = DeskCmd::parse_slash_text("/open billing").expect("parse open");
        let DeskCmd::Open { subject } = parsed;
        assert_eq!(subject, "billing");

        let screen = OmniScreen::new("Support Ticket", OmniRichText::plain("Demo"))
            .row(vec![OmniButton::primary("esc", "Escalate P1")])
            .with_options(
                ChannelOptions::new()
                    .with_telegram(|t| t.disable_notification = true)
                    .with_discord(|d| d.ephemeral = true)
                    .with_web(|w| w.event_tag = Some("ticket.opened".into())),
            );
        assert_eq!(screen.rows.len(), 1);

        #[cfg(feature = "omni-web")]
        {
            let _cfg = OmniWebConfig::new(specs.to_vec());
        }
    }
}

#[cfg(feature = "web")]
mod web_prelude_is_self_contained {
    use relega::web::prelude::*;

    #[test]
    fn web_prelude_exposes_core_hub_and_ws_primitives() {
        let hub = TopicHub::<String, u64, String>::new();
        let cfg = WsConfig::default();
        let addr = Address {
            namespace: 1,
            id: 42_u64,
        };
        assert_eq!(addr.id, 42);
        assert!(cfg.outgoing_queue_capacity > 0);
        assert_eq!(CloseReason::SlowConsumer.code(), 4008);
        let _ = (
            hub,
            health_router,
            inspector_router,
            verify_localhost_origin,
            shutdown_signal,
        );
    }
}
