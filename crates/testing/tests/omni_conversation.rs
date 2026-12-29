//! Cross-channel `omni_conversation()` integration tests proving one actor seamlessly
//! continues the same conversation across Telegram, Discord, and Web.

use std::future::{Future, ready};
use std::sync::Arc;

use pretty_assertions::assert_eq;
use relega_omni::{
    ChannelOptions, OmniActor, OmniButton, OmniCommands, OmniCtx, OmniEvent, OmniRichText,
    OmniRuntime, OmniScreen,
};
use relega_storage::MemoryStore;
use relega_testing::omni_conversation;
use serde::{Deserialize, Serialize};

#[derive(Debug, OmniCommands)]
enum NoteCmd {
    /// Save a note into the shared cross-channel notebook
    Note {
        /// Short note content
        body: String,
    },
    /// Show all saved notes
    List,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct NotebookState {
    notes: Vec<String>,
}

struct NotebookActor;

impl OmniActor for NotebookActor {
    type State = NotebookState;
    type Deps = ();

    fn deps(&self) -> Arc<Self::Deps> {
        Arc::new(())
    }

    fn handle(
        &self,
        state: &mut Self::State,
        ctx: &OmniCtx,
        event: OmniEvent,
    ) -> impl Future<Output = ()> + Send {
        if let Some(Ok(cmd)) = event.parse_command::<NoteCmd>() {
            match cmd {
                NoteCmd::Note { body } => {
                    state.notes.push(body);
                    ctx.screen(
                        OmniScreen::new(
                            "Notebook",
                            OmniRichText::new()
                                .push_bold("Saved!")
                                .push_plain(format!(" Total notes: {}", state.notes.len())),
                        )
                        .row(vec![OmniButton::primary("clear", "Clear All")])
                        .with_options(
                            ChannelOptions::new()
                                .with_discord(|d| d.ephemeral = true)
                                .with_telegram(|t| t.disable_notification = true),
                        ),
                    );
                }
                NoteCmd::List => {
                    ctx.reply(format!("Notes: {}", state.notes.join(", ")));
                }
            }
        } else if let OmniEvent::Action { action_id, .. } = event
            && action_id == "clear"
        {
            state.notes.clear();
            ctx.reply("Notebook cleared");
        }
        ready(())
    }
}

#[tokio::test]
async fn omni_conversation_switches_telegram_discord_and_web_over_one_linked_actor() {
    let rt = OmniRuntime::new(NotebookActor, MemoryStore::default());
    let mut conv = omni_conversation(rt);

    // 1. Start on Telegram
    conv.as_telegram(10, 100)
        .send("/note buy-milk")
        .await
        .expect_reply_contains("Total notes: 1")
        .expect_screen_renders_all_channels();

    // 2. Generate /link code on Telegram
    conv.send("/link").await;
    let code = conv.extract_link_code();

    // 3. Complete /link on Discord and append another note to the SAME notebook!
    conv.as_discord(Some(5), 6, 200)
        .send(format!("/link {code}"))
        .await
        .expect_linked()
        .expect_reply_contains("Account linked!");

    conv.send("/note ship-v2")
        .await
        .expect_linked()
        .expect_reply_contains("Total notes: 2")
        .expect_screen_renders_all_channels();

    // 4. Link Web and inspect the combined notes from Telegram + Discord!
    conv.send("/link").await;
    let web_code = conv.extract_link_code();
    conv.as_web("lobby", "alice")
        .send(format!("/link {web_code}"))
        .await
        .expect_linked();

    conv.send("/list")
        .await
        .expect_linked()
        .expect_reply_contains("Notes: buy-milk, ship-v2");
    assert_eq!(
        conv.last_turn().state.notes,
        vec![String::from("buy-milk"), String::from("ship-v2")]
    );
    assert!(conv.transcript().contains("telegram:/note buy-milk"));
    assert!(conv.transcript().contains("discord:/note ship-v2"));
    assert!(conv.transcript().contains("web:/list"));
}
