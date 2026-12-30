---
title: "Discord Compile-Time DSLs"
description: "Relega's zero-dependency relega-macros crate extends the same compile-time safety guarantees from Telegram to Discord API v10. Invalid slash command names, overflowing…"
---

Relega's zero-dependency `relega-macros` crate extends the same compile-time safety guarantees from Telegram to Discord API v10. Invalid slash command names, overflowing `custom_id`s (`> 100` bytes), nested Components V2 containers, over-stuffed action rows (`> 5` buttons), and malformed modals fail at `cargo build` — never at runtime.

## Slash Commands, Choices & Context Menus

```rust
use relega::discord::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, SlashChoice)]
enum DeployEnv {
    #[choice(name = "Staging", value = "staging")]
    Staging,
    #[choice(name = "Production", value = "prod")]
    Production,
}

#[derive(Debug, SlashCommands)]
enum OpsCmd {
    #[command(description = "Deploy a release", permissions = Permissions::MANAGE_GUILD)]
    Deploy {
        #[arg(description = "Target environment")]
        env: DeployEnv,
        #[arg(description = "Optional release tag", autocomplete)]
        tag: Option<String>,
    },
    #[command(description = "Show live cluster status")]
    Status,
}

#[derive(Debug, ContextCommands)]
enum ModMenu {
    #[context(user, name = "Inspect Member")]
    InspectMember(UserId),
    #[context(message, name = "Archive Message")]
    ArchiveMessage(MessageId),
}
```

Compile-time checks enforced automatically:
- Command and option names: `1..=32` lowercase ASCII characters (`a-z`, `0-9`, `-`, `_`).
- Descriptions: `1..=100` characters.
- Option counts (`<= 25`), choice counts (`1..=25`), and required-before-optional parameter ordering.
- `sync_commands(&client, app_id, guild_id, &specs)` registers commands cleanly with Discord.

## Bounded `CustomId` & Modals V2 (`DiscordModal`)

```rust
use relega::discord::{CustomId, DiscordModal, FencedCustomId};

#[derive(Clone, Copy, Debug, PartialEq, Eq, CustomId)]
#[custom_id(prefix = "ops")]
enum OpsButton {
    Approve { deploy_id: u64 },
    Cancel(u64),
}

#[derive(Debug, DiscordModal)]
#[modal(id = "deploy_approval", title = "Confirm Deployment")]
struct ApprovalModal {
    #[field(label = "Change reason", style = "paragraph", min = 5, max = 500)]
    reason: String,
    #[field(label = "Notify #announcements?", kind = "checkbox")]
    notify: bool,
    #[field(label = "Optional ticket URL")]
    ticket: Option<String>,
}
```

- `#[derive(CustomId)]` enforces Discord's 100-byte wire limit (including `FencedCustomId<T>` `@<rev>` headroom).
- `#[derive(DiscordModal)]` emits Discord **Modals V2** (`type: 18` `Label` wrapping `TextInput`, `Checkbox`, `RadioGroup`, `Select`, `FileUpload`) and decodes submitted modal payloads into typed Rust fields.

## Components V2 (`ui!`), Embeds (`embed!`), Markdown (`md!`) & `discord_dialog!`

```rust
use relega::discord::{discord_dialog, embed, md, ui};
use relega::discord::types::UserId;

let tree = ui! {
    container(accent = 0x58_65F2) {
        section(accessory = button(primary, "ops:approve:42", "Ship")) {
            text("## Release v2.4.0"),
        },
        separator(divider = true, spacing = small),
        row {
            button(danger, "ops:cancel:42", "Cancel"),
            link_button("https://example.com", "Changelog"),
        }
    }
};

let summary = embed! {
    title: "Release Notes",
    description: "All checks green",
    color: 0x00_FF88,
    field("Env", "Production", inline: true),
};

let line = md![
    bold("Deploy"), " by ", user(UserId::new(42)), " ", ts(1_700_000_000, R), "\n",
    subtext("automated by relega")
];

discord_dialog! {
    ReleaseWizard {
        id: "rel",
        ephemeral: true,
        step Review {
            title: "Review Release",
            action Approve("ok", "Approve"),
            action Abort("no", "Abort"),
        },
        step Shipped {
            title: "Shipped",
        }
    }
}
```

## `DiscordRouter`, Automatic 3-Second Defer Watchdog & Static Intent Guard

`DiscordRouter` infers the minimal `GatewayIntents` bitmask from your registered handlers and refuses to start with privileged intents (`MESSAGE_CONTENT`, `GUILD_MEMBERS`, `GUILD_PRESENCES`) unless explicitly opted in via `.allow_privileged_intents(...)`:

```rust
use std::time::Duration;
use relega::discord::{DiscordRouter, types::Permissions};

let router = DiscordRouter::new()
    .auto_defer(Some(Duration::from_millis(2_200)), true)
    .slash::<OpsCmd, _, _>(|ctx, cmd| async move {
        let _grant = ctx.require_perm(Permissions::MANAGE_GUILD)?;
        // If this handler takes longer than 2.2s, Ctx automatically sends a DEFERRED ACK
        // so Discord never hits its hard 3-second timeout, and ctx.reply() transparently
        // edits the original interaction response!
        ctx.reply(format!("Executed {cmd:?}")).await
    });
```

## Hybrid Prefix + Slash Commands (`HybridCtx`)

Serve both native `/deploy prod v2.0` Slash Commands and classic `!deploy prod v2.0` (or `@Bot deploy prod v2.0`) prefix messages from the same `#[derive(SlashCommands)]` enum via `.hybrid(...)` / `.hybrid_with_config(...)`:

```rust
use std::sync::Arc;
use relega::discord::prelude::*;

let router = DiscordRouter::new()
    .hybrid_with_config(
        HybridConfig::new("!").with_prefix(".").with_mention_prefix(UserId::new(999)),
        |ctx: Arc<HybridCtx<_>>, cmd: OpsCmd| async move {
            ctx.defer().await?; // Slash defer OR channel typing indicator on prefix
            ctx.reply(format!("Handled {cmd:?} (slash={})", ctx.is_slash())).await
        },
    )
    .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT);
```

Prefix parsing reuses `SlashCommandSpec` automatically: quoted strings (`"multi word"`), user/channel/role mentions (`<@id>`, `<#id>`, `<@&id>`), static `#[derive(SlashChoice)]` names or wire values, nested `#[derive(SlashSubCommands)]`, and trailing multi-word string arguments work identically across both entry points.

## Offline Testing with `discord_conversation()`

Test slash commands, autocomplete, Components V2 clicks, Modals V2 submissions, 3-second ACK deadlines, ephemeral flags, and REST calls completely offline using `relega-testing` (`features = ["discord"]`):

```rust
use relega_testing::discord_conversation;
use serde_json::json;

let mut conv = discord_conversation(router).with_locale("ru");
conv.slash("deploy", &[("env", json!("prod"))])
    .await
    .expect_ack_within_3s()
    .expect_ephemeral()
    .expect_v2_components()
    .expect_reply_contains("Release");
```
