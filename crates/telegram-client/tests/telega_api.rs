//! Wire regressions from Telega's `test/api_contract_test.gleam`.
//! These fixtures are independent of the generator and the vendored specification.

use std::future::ready;
use std::io;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use relega_telegram_client::requests::{
    ApproveChatJoinRequest, ApproveSuggestedPost, CopyMessage, CopyMessages, DeclineSuggestedPost,
    ForwardMessages, GetCustomEmojiStickers, GetGameHighScores, GetManagedBotToken,
    GetMyStarBalance, GiftPremiumSubscription, SendAudio, SendMessageDraft, SetChatMemberTag,
    SetPassportDataErrors, SetUserEmojiStatus,
};
use relega_telegram_client::{Client, ClientError, Execute, Request, Transport};
use relega_telegram_types::model::{GameHighScore, MessageId, StarAmount, Sticker};
use serde_json::{Value, json};

struct Exchange {
    method: &'static str,
    params: Value,
    response: Value,
}

impl Transport for Exchange {
    type Error = io::Error;

    fn post_json(
        &self,
        method: &'static str,
        body: Vec<u8>,
    ) -> impl Future<Output = io::Result<Vec<u8>>> {
        assert_eq!(method, self.method);
        let params: Value = serde_json::from_slice(&body).expect("JSON payload");
        assert_eq!(params, self.params, "{method}");
        ready(Ok(self.response.to_string().into_bytes()))
    }
}

fn call<R: Request>(
    request: R,
    method: &'static str,
    params: Value,
    response: Value,
) -> Result<R::Output, ClientError<io::Error>> {
    let client = Client::new(Exchange {
        method,
        params,
        response,
    });
    let mut future = pin!(client.execute(request));
    let Poll::Ready(result) = future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("{method} did not complete with a ready transport");
    };
    result
}

fn success<R: Request>(
    request: R,
    method: &'static str,
    params: Value,
    result: Value,
) -> R::Output {
    let mut reply = json!({"ok": true});
    reply["result"] = result;
    call(request, method, params, reply).expect(method)
}

fn rejected<R: Request>(request: R, method: &'static str, params: Value, reason: &str) {
    let reply = json!({"ok": false, "error_code": 400, "description": reason});
    assert!(matches!(
        call(request, method, params, reply),
        Err(ClientError::Telegram {
            method: actual,
            code: 400,
            description,
            parameters: None,
        }) if actual == method && description == reason
    ));
}

#[test]
fn gift_premium_uses_the_documented_path() {
    assert!(success(
        GiftPremiumSubscription::new(1, 3, 1000),
        "giftPremiumSubscription",
        json!({"user_id": 1, "month_count": 3, "star_count": 1000}),
        json!(true),
    ));
}

#[test]
fn send_audio_reports_an_api_error() {
    rejected(
        SendAudio::new(1, "audio-file-id"),
        "sendAudio",
        json!({"chat_id": 1, "audio": "audio-file-id"}),
        "Bad Request: chat not found",
    );
}

#[test]
fn approve_chat_join_request_reports_an_api_error() {
    rejected(
        ApproveChatJoinRequest::new(1, 2),
        "approveChatJoinRequest",
        json!({"chat_id": 1, "user_id": 2}),
        "Bad Request: user not found",
    );
}

#[test]
fn newly_wired_methods_hit_their_paths() {
    assert!(success(
        SetUserEmojiStatus::new(1),
        "setUserEmojiStatus",
        json!({"user_id": 1}),
        json!(true),
    ));
    assert!(success(
        SetPassportDataErrors::new(1, vec![]),
        "setPassportDataErrors",
        json!({"user_id": 1, "errors": []}),
        json!(true),
    ));
    assert!(success(
        ApproveSuggestedPost::new(1, 2),
        "approveSuggestedPost",
        json!({"chat_id": 1, "message_id": 2}),
        json!(true),
    ));
    assert!(success(
        DeclineSuggestedPost::new(1, 2),
        "declineSuggestedPost",
        json!({"chat_id": 1, "message_id": 2}),
        json!(true),
    ));
}

#[test]
fn get_my_star_balance_decodes_the_balance() {
    let balance: StarAmount = success(
        GetMyStarBalance::new(),
        "getMyStarBalance",
        json!({}),
        json!({"amount": 42, "nanostar_amount": 500_000_000}),
    );
    assert_eq!(balance.amount, 42);
    assert_eq!(balance.nanostar_amount, Some(500_000_000));
}

#[test]
fn set_chat_member_tag_is_reachable() {
    assert!(success(
        SetChatMemberTag::new(-100, 5),
        "setChatMemberTag",
        json!({"chat_id": -100, "user_id": 5}),
        json!(true),
    ));
}

#[test]
fn copy_message_decodes_a_message_id() {
    let id: MessageId = success(
        CopyMessage::new(1, 2, 3),
        "copyMessage",
        json!({"chat_id": 1, "from_chat_id": 2, "message_id": 3}),
        json!({"message_id": 42}),
    );
    assert_eq!(id.message_id, 42);
}

#[test]
fn copy_messages_decodes_message_ids() {
    let ids: Vec<MessageId> = success(
        CopyMessages::new(1, 2, vec![3, 4]),
        "copyMessages",
        json!({"chat_id": 1, "from_chat_id": 2, "message_ids": [3, 4]}),
        json!([{"message_id": 42}, {"message_id": 43}]),
    );
    assert_eq!(
        ids,
        [MessageId { message_id: 42 }, MessageId { message_id: 43 }]
    );
}

#[test]
fn forward_messages_decodes_message_ids() {
    let ids: Vec<MessageId> = success(
        ForwardMessages::new(1, 2, vec![3]),
        "forwardMessages",
        json!({"chat_id": 1, "from_chat_id": 2, "message_ids": [3]}),
        json!([{"message_id": 42}]),
    );
    assert_eq!(ids, [MessageId { message_id: 42 }]);
}

#[test]
fn get_custom_emoji_stickers_decodes_an_array() {
    let stickers: Vec<Sticker> = success(
        GetCustomEmojiStickers::new(vec!["emoji".to_owned()]),
        "getCustomEmojiStickers",
        json!({"custom_emoji_ids": ["emoji"]}),
        json!([{
            "file_id": "file", "file_unique_id": "unique", "type": "custom_emoji",
            "width": 1, "height": 1, "is_animated": false, "is_video": false
        }]),
    );
    assert_eq!(stickers.len(), 1);
    assert_eq!(stickers[0].file_id, "file");
    assert_eq!(stickers[0].kind, "custom_emoji");
}

#[test]
fn get_game_high_scores_decodes_an_array() {
    let scores: Vec<GameHighScore> = success(
        GetGameHighScores::new(1).inline_message_id("game"),
        "getGameHighScores",
        json!({"user_id": 1, "inline_message_id": "game"}),
        json!([{"position": 1, "user": {"id": 1, "is_bot": false, "first_name": "U"}, "score": 10}]),
    );
    assert_eq!(scores.len(), 1);
    assert_eq!(scores[0].position, 1);
    assert_eq!(scores[0].score, 10);
}

#[test]
fn send_message_draft_decodes_true() {
    assert!(success(
        SendMessageDraft::new(1, 2).text("partial"),
        "sendMessageDraft",
        json!({"chat_id": 1, "draft_id": 2, "text": "partial"}),
        json!(true),
    ));
}

#[test]
fn managed_bot_token_decodes_a_bare_string() {
    let token: String = success(
        GetManagedBotToken::new(5),
        "getManagedBotToken",
        json!({"user_id": 5}),
        json!("123:ABC"),
    );
    assert_eq!(token, "123:ABC");
}
