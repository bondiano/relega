//! End-to-end offline conversation tests for Discord bots using `discord_conversation()`.

use std::collections::BTreeMap;

use relega_discord::command::SlashOptionChoice;
use relega_discord::{CustomId, DiscordModal, DiscordRouter, SlashCommands, ui};
use relega_discord_client::requests::CreateInteractionResponse;
use relega_testing::discord_conversation;
use serde_json::json;

#[derive(SlashCommands)]
enum BotCmd {
    #[command(description = "Open feedback wizard")]
    Feedback {
        #[arg(description = "Topic", autocomplete)]
        topic: String,
    },
}

#[derive(CustomId)]
#[custom_id(prefix = "fb")]
enum FeedbackBtn {
    OpenModal,
}

#[derive(DiscordModal)]
#[modal(id = "fb_modal", title = "Send Feedback")]
struct FeedbackForm {
    #[field(label = "Details", style = "paragraph")]
    details: String,
}

#[tokio::test]
async fn discord_conversation_exercises_autocomplete_slash_v2_click_and_modal() {
    let router = DiscordRouter::new()
        .autocomplete("feedback", |ctx, _opt, typed| async move {
            let choices = vec![SlashOptionChoice {
                name: format!("Topic: {typed}"),
                value: json!(typed),
                name_localizations: BTreeMap::new(),
            }];
            ctx.autocomplete(&choices).await
        })
        .slash::<BotCmd, _, _>(|ctx, BotCmd::Feedback { topic }| async move {
            let tree = ui! {
                container(accent = 0x58_65F2) {
                    text(format!("Feedback on **{topic}**")),
                    row {
                        button(primary, "fb:openmodal", "Write Feedback"),
                    }
                }
            };
            ctx.reply_v2(tree, true).await
        })
        .component::<FeedbackBtn, _, _>(|ctx, FeedbackBtn::OpenModal| async move {
            ctx.show_modal(FeedbackForm::build_modal()).await
        })
        .modal::<FeedbackForm, _, _>(|ctx, form| async move {
            ctx.reply_ephemeral(format!("Thanks: {}", form.details))
                .await
        });

    let mut conv = discord_conversation(router).with_locale("ru");
    conv.autocomplete("feedback", "topic", "voice")
        .await
        .expect_ack_within_3s()
        .expect_reply_contains("Topic: voice");

    conv.slash("feedback", &[("topic", json!("voice"))])
        .await
        .expect_ack_within_3s()
        .expect_ephemeral()
        .expect_v2_components()
        .expect_call::<CreateInteractionResponse>()
        .expect_reply_contains("Feedback on **voice**");

    conv.click("fb:openmodal")
        .await
        .expect_ack_within_3s()
        .expect_modal("fb_modal");

    conv.submit_modal("fb_modal", &[("details", json!("DAVE E2EE works great!"))])
        .await
        .expect_ack_within_3s()
        .expect_ephemeral()
        .expect_reply_contains("Thanks: DAVE E2EE works great!");

    let transcript = conv.transcript();
    assert!(transcript.contains("[1] autocomplete:feedback:topic -> Handled"));
    assert!(transcript.contains("[2] /feedback -> Handled"));
    assert!(transcript.contains("[3] click:fb:openmodal -> Handled"));
    assert!(transcript.contains("[4] modal:fb_modal -> Handled"));
}
