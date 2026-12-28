//! Per-method metadata generated from `codegen/telegram/api.json` (Bot API 10.5).
//!
//! Do not edit by hand — run `cargo relega codegen` to regenerate.

/// Telegram Bot API version this method table was generated from.
pub const BOT_API_VERSION: &str = "Bot API 10.5";

/// Total number of Telegram Bot API methods covered by this table.
pub const METHOD_COUNT: usize = 194;

/// Every Telegram Bot API method in this spec version, sorted lexicographically.
pub const METHODS: &[&str] = &[
    "addStickerToSet",
    "answerCallbackQuery",
    "answerChatJoinRequestQuery",
    "answerGuestQuery",
    "answerInlineQuery",
    "answerPreCheckoutQuery",
    "answerShippingQuery",
    "answerWebAppQuery",
    "answerWidgetQuery",
    "approveChatJoinRequest",
    "approveSuggestedPost",
    "banChatMember",
    "banChatSenderChat",
    "close",
    "closeForumTopic",
    "closeGeneralForumTopic",
    "convertGiftToStars",
    "copyMessage",
    "copyMessages",
    "createChatInviteLink",
    "createChatSubscriptionInviteLink",
    "createForumTopic",
    "createInvoiceLink",
    "createNewStickerSet",
    "declineChatJoinRequest",
    "declineSuggestedPost",
    "deleteAllMessageReactions",
    "deleteBusinessAccountGift",
    "deleteBusinessMessages",
    "deleteChatPhoto",
    "deleteChatStickerSet",
    "deleteEphemeralMessage",
    "deleteForumTopic",
    "deleteMessage",
    "deleteMessageReaction",
    "deleteMessages",
    "deleteMyCommands",
    "deleteStickerFromSet",
    "deleteStickerSet",
    "deleteStory",
    "deleteWebhook",
    "editChatInviteLink",
    "editChatSubscriptionInviteLink",
    "editEphemeralMessageCaption",
    "editEphemeralMessageMedia",
    "editEphemeralMessageReplyMarkup",
    "editEphemeralMessageText",
    "editForumTopic",
    "editGeneralForumTopic",
    "editMessageCaption",
    "editMessageChecklist",
    "editMessageLiveLocation",
    "editMessageMedia",
    "editMessageReplyMarkup",
    "editMessageText",
    "editMessageWidgetData",
    "editSharedWidgetData",
    "editStory",
    "editUserStarSubscription",
    "exportChatInviteLink",
    "forwardMessage",
    "forwardMessages",
    "getAvailableGifts",
    "getBusinessAccountGifts",
    "getBusinessAccountStarBalance",
    "getBusinessConnection",
    "getChat",
    "getChatAdministrators",
    "getChatGifts",
    "getChatMember",
    "getChatMemberCount",
    "getChatMenuButton",
    "getChatShareThemeBackdrops",
    "getCustomEmojiStickers",
    "getFile",
    "getForumTopicIconStickers",
    "getGameHighScores",
    "getManagedBotAccessSettings",
    "getManagedBotToken",
    "getMe",
    "getMyCommands",
    "getMyDefaultAdministratorRights",
    "getMyDescription",
    "getMyName",
    "getMyShortDescription",
    "getMyStarBalance",
    "getStarTransactions",
    "getStickerSet",
    "getUniqueGift",
    "getUpdates",
    "getUserChatBoosts",
    "getUserGifts",
    "getUserPersonalChatMessages",
    "getUserProfileAudios",
    "getUserProfilePhotos",
    "getWebhookInfo",
    "giftPremiumSubscription",
    "hideGeneralForumTopic",
    "leaveChat",
    "logOut",
    "pinChatMessage",
    "postStory",
    "promoteChatMember",
    "readBusinessMessage",
    "refundStarPayment",
    "removeBusinessAccountProfilePhoto",
    "removeChatVerification",
    "removeMyProfilePhoto",
    "removeUserVerification",
    "reopenForumTopic",
    "reopenGeneralForumTopic",
    "replaceManagedBotToken",
    "replaceStickerInSet",
    "repostStory",
    "restrictChatMember",
    "revokeChatInviteLink",
    "savePreparedInlineMessage",
    "savePreparedKeyboardButton",
    "sendAnimation",
    "sendAudio",
    "sendChatAction",
    "sendChatJoinRequestWebApp",
    "sendChecklist",
    "sendContact",
    "sendDice",
    "sendDocument",
    "sendGame",
    "sendGift",
    "sendInvoice",
    "sendLivePhoto",
    "sendLocation",
    "sendMediaGroup",
    "sendMessage",
    "sendMessageDraft",
    "sendPaidMedia",
    "sendPhoto",
    "sendPoll",
    "sendRichMessage",
    "sendRichMessageDraft",
    "sendSharedWidget",
    "sendSticker",
    "sendVenue",
    "sendVideo",
    "sendVideoNote",
    "sendVoice",
    "sendWidget",
    "setBusinessAccountBio",
    "setBusinessAccountGiftSettings",
    "setBusinessAccountName",
    "setBusinessAccountProfilePhoto",
    "setBusinessAccountUsername",
    "setChatAdministratorCustomTitle",
    "setChatDescription",
    "setChatMemberTag",
    "setChatMenuButton",
    "setChatPermissions",
    "setChatPhoto",
    "setChatStickerSet",
    "setChatTitle",
    "setCustomEmojiStickerSetThumbnail",
    "setGameScore",
    "setManagedBotAccessSettings",
    "setMessageReaction",
    "setMyCommands",
    "setMyDefaultAdministratorRights",
    "setMyDescription",
    "setMyName",
    "setMyProfilePhoto",
    "setMySettings",
    "setMyShortDescription",
    "setPassportDataErrors",
    "setStickerEmojiList",
    "setStickerKeywords",
    "setStickerMaskPosition",
    "setStickerPositionInSet",
    "setStickerSetThumbnail",
    "setStickerSetTitle",
    "setUserEmojiStatus",
    "setWebhook",
    "stopMessageLiveLocation",
    "stopPoll",
    "transferBusinessAccountStars",
    "transferGift",
    "unbanChatMember",
    "unbanChatSenderChat",
    "unhideGeneralForumTopic",
    "unpinAllChatMessages",
    "unpinAllForumTopicMessages",
    "unpinAllGeneralForumTopicMessages",
    "unpinChatMessage",
    "upgradeGift",
    "uploadStickerFile",
    "verifyChat",
    "verifyUser",
];

/// Returns whether replaying `method` after a transport error or 5xx is safe,
/// or `None` if `method` does not exist in this Bot API version.
#[expect(
    clippy::too_many_lines,
    reason = "generated lookup table covering every Bot API method"
)]
pub fn lookup_idempotent(method: &str) -> Option<bool> {
    match method {
        "answerCallbackQuery"
        | "answerChatJoinRequestQuery"
        | "answerInlineQuery"
        | "answerPreCheckoutQuery"
        | "answerShippingQuery"
        | "answerWidgetQuery"
        | "approveChatJoinRequest"
        | "approveSuggestedPost"
        | "banChatMember"
        | "banChatSenderChat"
        | "close"
        | "closeForumTopic"
        | "closeGeneralForumTopic"
        | "declineChatJoinRequest"
        | "declineSuggestedPost"
        | "deleteAllMessageReactions"
        | "deleteBusinessAccountGift"
        | "deleteBusinessMessages"
        | "deleteChatPhoto"
        | "deleteChatStickerSet"
        | "deleteEphemeralMessage"
        | "deleteForumTopic"
        | "deleteMessage"
        | "deleteMessageReaction"
        | "deleteMessages"
        | "deleteMyCommands"
        | "deleteStickerFromSet"
        | "deleteStickerSet"
        | "deleteStory"
        | "deleteWebhook"
        | "editChatInviteLink"
        | "editChatSubscriptionInviteLink"
        | "editEphemeralMessageCaption"
        | "editEphemeralMessageMedia"
        | "editEphemeralMessageReplyMarkup"
        | "editEphemeralMessageText"
        | "editForumTopic"
        | "editGeneralForumTopic"
        | "editMessageCaption"
        | "editMessageChecklist"
        | "editMessageLiveLocation"
        | "editMessageMedia"
        | "editMessageReplyMarkup"
        | "editMessageText"
        | "editMessageWidgetData"
        | "editSharedWidgetData"
        | "editStory"
        | "editUserStarSubscription"
        | "getAvailableGifts"
        | "getBusinessAccountGifts"
        | "getBusinessAccountStarBalance"
        | "getBusinessConnection"
        | "getChat"
        | "getChatAdministrators"
        | "getChatGifts"
        | "getChatMember"
        | "getChatMemberCount"
        | "getChatMenuButton"
        | "getChatShareThemeBackdrops"
        | "getCustomEmojiStickers"
        | "getFile"
        | "getForumTopicIconStickers"
        | "getGameHighScores"
        | "getManagedBotAccessSettings"
        | "getManagedBotToken"
        | "getMe"
        | "getMyCommands"
        | "getMyDefaultAdministratorRights"
        | "getMyDescription"
        | "getMyName"
        | "getMyShortDescription"
        | "getMyStarBalance"
        | "getStarTransactions"
        | "getStickerSet"
        | "getUniqueGift"
        | "getUpdates"
        | "getUserChatBoosts"
        | "getUserGifts"
        | "getUserPersonalChatMessages"
        | "getUserProfileAudios"
        | "getUserProfilePhotos"
        | "getWebhookInfo"
        | "hideGeneralForumTopic"
        | "leaveChat"
        | "logOut"
        | "pinChatMessage"
        | "promoteChatMember"
        | "readBusinessMessage"
        | "removeBusinessAccountProfilePhoto"
        | "removeChatVerification"
        | "removeMyProfilePhoto"
        | "removeUserVerification"
        | "reopenForumTopic"
        | "reopenGeneralForumTopic"
        | "restrictChatMember"
        | "revokeChatInviteLink"
        | "sendChatAction"
        | "setBusinessAccountBio"
        | "setBusinessAccountGiftSettings"
        | "setBusinessAccountName"
        | "setBusinessAccountProfilePhoto"
        | "setBusinessAccountUsername"
        | "setChatAdministratorCustomTitle"
        | "setChatDescription"
        | "setChatMemberTag"
        | "setChatMenuButton"
        | "setChatPermissions"
        | "setChatPhoto"
        | "setChatStickerSet"
        | "setChatTitle"
        | "setCustomEmojiStickerSetThumbnail"
        | "setGameScore"
        | "setManagedBotAccessSettings"
        | "setMessageReaction"
        | "setMyCommands"
        | "setMyDefaultAdministratorRights"
        | "setMyDescription"
        | "setMyName"
        | "setMyProfilePhoto"
        | "setMySettings"
        | "setMyShortDescription"
        | "setPassportDataErrors"
        | "setStickerEmojiList"
        | "setStickerKeywords"
        | "setStickerMaskPosition"
        | "setStickerPositionInSet"
        | "setStickerSetThumbnail"
        | "setStickerSetTitle"
        | "setUserEmojiStatus"
        | "setWebhook"
        | "stopMessageLiveLocation"
        | "stopPoll"
        | "unbanChatMember"
        | "unbanChatSenderChat"
        | "unhideGeneralForumTopic"
        | "unpinAllChatMessages"
        | "unpinAllForumTopicMessages"
        | "unpinAllGeneralForumTopicMessages"
        | "unpinChatMessage"
        | "verifyChat"
        | "verifyUser" => Some(true),
        "addStickerToSet"
        | "answerGuestQuery"
        | "answerWebAppQuery"
        | "convertGiftToStars"
        | "copyMessage"
        | "copyMessages"
        | "createChatInviteLink"
        | "createChatSubscriptionInviteLink"
        | "createForumTopic"
        | "createInvoiceLink"
        | "createNewStickerSet"
        | "exportChatInviteLink"
        | "forwardMessage"
        | "forwardMessages"
        | "giftPremiumSubscription"
        | "postStory"
        | "refundStarPayment"
        | "replaceManagedBotToken"
        | "replaceStickerInSet"
        | "repostStory"
        | "savePreparedInlineMessage"
        | "savePreparedKeyboardButton"
        | "sendAnimation"
        | "sendAudio"
        | "sendChatJoinRequestWebApp"
        | "sendChecklist"
        | "sendContact"
        | "sendDice"
        | "sendDocument"
        | "sendGame"
        | "sendGift"
        | "sendInvoice"
        | "sendLivePhoto"
        | "sendLocation"
        | "sendMediaGroup"
        | "sendMessage"
        | "sendMessageDraft"
        | "sendPaidMedia"
        | "sendPhoto"
        | "sendPoll"
        | "sendRichMessage"
        | "sendRichMessageDraft"
        | "sendSharedWidget"
        | "sendSticker"
        | "sendVenue"
        | "sendVideo"
        | "sendVideoNote"
        | "sendVoice"
        | "sendWidget"
        | "transferBusinessAccountStars"
        | "transferGift"
        | "upgradeGift"
        | "uploadStickerFile" => Some(false),
        _ => None,
    }
}

/// Returns `true` if replaying `method` is safe; unknown methods return `false`.
pub fn is_idempotent(method: &str) -> bool {
    lookup_idempotent(method).unwrap_or(false)
}

/// Returns `true` if `method` is a known method in this Bot API version.
pub fn is_method(method: &str) -> bool {
    lookup_idempotent(method).is_some()
}
