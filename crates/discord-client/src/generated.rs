//! Typed Discord REST API v10 requests generated from `codegen/discord/openapi.json`.
//!
//! Do not edit by hand — run `cargo relega discord-codegen` to regenerate.
#![allow(
    clippy::doc_markdown,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::return_self_not_must_use,
    clippy::struct_excessive_bools,
    clippy::derive_partial_eq_without_eq,
    missing_docs
)]

/// Discord API version used to generate these typed request structs.
pub const DISCORD_API_VERSION: &str = "10";
/// Total generated request operations.
pub const OPERATION_COUNT: usize = 250;

/// All 250 typed Discord REST API v10 operations.
pub mod requests {
    use alloc::borrow::Cow;
    use alloc::collections::BTreeMap;
    use alloc::format;
    use alloc::string::{String, ToString as _};
    use alloc::vec::Vec;

    use relega_discord_types::{AuthMode, HttpMethod, MajorParamKind, Snowflake, models};
    use serde::{Deserialize, Serialize};
    use serde_json::{Error as JsonError, Value, to_value, to_vec};

    use crate::{
        DiscordFile, JsonOutput, MajorParam, OptionalJsonOutput, PreparedRequest, RawBytes,
        RawText, Request, RequestBody, ResponseKind, encode_path_segment,
    };

    /// Request body for [`ActionGuildJoinRequest`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct ActionGuildJoinRequestBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub action: Option<models::GuildJoinRequestApplicationStatus>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub rejection_reason: Option<String>,
    }

    /// `PATCH` `/guilds/{guild_id}/requests/{request_id}` — Approve or reject guild join request
    #[derive(Clone, Debug, PartialEq)]
    pub struct ActionGuildJoinRequest {
        pub guild_id: Snowflake,
        pub request_id: Snowflake,
        pub body: ActionGuildJoinRequestBody,
        pub audit_log_reason: Option<String>,
    }

    impl ActionGuildJoinRequest {
        /// Construct a new `ActionGuildJoinRequest` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            request_id: impl Into<Snowflake>,
            body: ActionGuildJoinRequestBody,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                request_id: request_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for ActionGuildJoinRequest {
        const OPERATION_ID: &'static str = "action_guild_join_request";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/requests/{request_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildJoinRequestResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/requests/{}", self.guild_id, self.request_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`AddGroupDmUser`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct AddGroupDmUserBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub access_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub nick: Option<String>,
    }

    /// `PUT` `/channels/{channel_id}/recipients/{user_id}` — add_group_dm_user
    #[derive(Clone, Debug, PartialEq)]
    pub struct AddGroupDmUser {
        pub channel_id: Snowflake,
        pub user_id: Snowflake,
        pub body: AddGroupDmUserBody,
        pub audit_log_reason: Option<String>,
    }

    impl AddGroupDmUser {
        /// Construct a new `AddGroupDmUser` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            body: AddGroupDmUserBody,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                user_id: user_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for AddGroupDmUser {
        const OPERATION_ID: &'static str = "add_group_dm_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/recipients/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::AddGroupDmUserResponseUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/recipients/{}", self.channel_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/guilds/{guild_id}/members/{user_id}` — add_guild_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct AddGuildMember {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub body: models::BotAddGuildMemberRequest,
        pub audit_log_reason: Option<String>,
    }

    impl AddGuildMember {
        /// Construct a new `AddGuildMember` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            body: models::BotAddGuildMemberRequest,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for AddGuildMember {
        const OPERATION_ID: &'static str = "add_guild_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::GuildMemberResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/members/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/guilds/{guild_id}/members/{user_id}/roles/{role_id}` — add_guild_member_role
    #[derive(Clone, Debug, PartialEq)]
    pub struct AddGuildMemberRole {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub role_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl AddGuildMemberRole {
        /// Construct a new `AddGuildMemberRole` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            role_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                role_id: role_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for AddGuildMemberRole {
        const OPERATION_ID: &'static str = "add_guild_member_role";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/{user_id}/roles/{role_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/members/{}/roles/{}",
                self.guild_id, self.user_id, self.role_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/invites/{code}/target-users/{user_id}` — Add a target user to an existing invite.
    #[derive(Clone, Debug, PartialEq)]
    pub struct AddInviteTargetUser {
        pub code: String,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl AddInviteTargetUser {
        /// Construct a new `AddInviteTargetUser` request.
        #[must_use]
        pub fn new(code: impl Into<String>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                code: code.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for AddInviteTargetUser {
        const OPERATION_ID: &'static str = "add_invite_target_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}/target-users/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/invites/{}/target-users/{}",
                encode_path_segment(&self.code),
                self.user_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`AddLobbyMember`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct AddLobbyMemberBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub additional_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub flags: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub metadata: Option<BTreeMap<String, String>>,
    }

    /// `PUT` `/lobbies/{lobby_id}/members/{user_id}` — add_lobby_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct AddLobbyMember {
        pub lobby_id: Snowflake,
        pub user_id: Snowflake,
        pub body: AddLobbyMemberBody,
        pub audit_log_reason: Option<String>,
    }

    impl AddLobbyMember {
        /// Construct a new `AddLobbyMember` request.
        #[must_use]
        pub fn new(
            lobby_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            body: AddLobbyMemberBody,
        ) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                user_id: user_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for AddLobbyMember {
        const OPERATION_ID: &'static str = "add_lobby_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyMemberResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/members/{}", self.lobby_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}/@me` — add_my_message_reaction
    #[derive(Clone, Debug, PartialEq)]
    pub struct AddMyMessageReaction {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub emoji_name: String,
        pub audit_log_reason: Option<String>,
    }

    impl AddMyMessageReaction {
        /// Construct a new `AddMyMessageReaction` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            emoji_name: impl Into<String>,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                emoji_name: emoji_name.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for AddMyMessageReaction {
        const OPERATION_ID: &'static str = "add_my_message_reaction";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/reactions/{}/@me",
                self.channel_id,
                self.message_id,
                encode_path_segment(&self.emoji_name)
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/channels/{channel_id}/thread-members/{user_id}` — add_thread_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct AddThreadMember {
        pub channel_id: Snowflake,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl AddThreadMember {
        /// Construct a new `AddThreadMember` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for AddThreadMember {
        const OPERATION_ID: &'static str = "add_thread_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/thread-members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/thread-members/{}",
                self.channel_id, self.user_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/activity-instances/{instance_id}` — applications_get_activity_instance
    #[derive(Clone, Debug, PartialEq)]
    pub struct ApplicationsGetActivityInstance {
        pub application_id: Snowflake,
        pub instance_id: String,
    }

    impl ApplicationsGetActivityInstance {
        /// Construct a new `ApplicationsGetActivityInstance` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, instance_id: impl Into<String>) -> Self {
            Self {
                application_id: application_id.into(),
                instance_id: instance_id.into(),
            }
        }
    }

    impl Request for ApplicationsGetActivityInstance {
        const OPERATION_ID: &'static str = "applications_get_activity_instance";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/activity-instances/{instance_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EmbeddedActivityInstance>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/activity-instances/{}",
                self.application_id,
                encode_path_segment(&self.instance_id)
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `PUT` `/guilds/{guild_id}/bans/{user_id}` — ban_user_from_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct BanUserFromGuild {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub body: models::BanUserFromGuildRequest,
        pub audit_log_reason: Option<String>,
    }

    impl BanUserFromGuild {
        /// Construct a new `BanUserFromGuild` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            body: models::BanUserFromGuildRequest,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BanUserFromGuild {
        const OPERATION_ID: &'static str = "ban_user_from_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/bans/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/bans/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`BotPartnerSdkToken`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct BotPartnerSdkTokenBody {
        pub external_user_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub preferred_global_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub provisional_user_id: Option<Snowflake>,
    }

    /// `POST` `/partner-sdk/token/bot` — bot_partner_sdk_token
    #[derive(Clone, Debug, PartialEq)]
    pub struct BotPartnerSdkToken {
        pub body: BotPartnerSdkTokenBody,
        pub audit_log_reason: Option<String>,
    }

    impl BotPartnerSdkToken {
        /// Construct a new `BotPartnerSdkToken` request.
        #[must_use]
        pub fn new(body: BotPartnerSdkTokenBody) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BotPartnerSdkToken {
        const OPERATION_ID: &'static str = "bot_partner_sdk_token";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/partner-sdk/token/bot";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ProvisionalTokenResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/partner-sdk/token/bot");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`BotPartnerSdkUnmergeProvisionalAccount`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct BotPartnerSdkUnmergeProvisionalAccountBody {
        pub external_user_id: String,
    }

    /// `POST` `/partner-sdk/provisional-accounts/unmerge/bot` — bot_partner_sdk_unmerge_provisional_account
    #[derive(Clone, Debug, PartialEq)]
    pub struct BotPartnerSdkUnmergeProvisionalAccount {
        pub body: BotPartnerSdkUnmergeProvisionalAccountBody,
        pub audit_log_reason: Option<String>,
    }

    impl BotPartnerSdkUnmergeProvisionalAccount {
        /// Construct a new `BotPartnerSdkUnmergeProvisionalAccount` request.
        #[must_use]
        pub fn new(body: BotPartnerSdkUnmergeProvisionalAccountBody) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BotPartnerSdkUnmergeProvisionalAccount {
        const OPERATION_ID: &'static str = "bot_partner_sdk_unmerge_provisional_account";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/partner-sdk/provisional-accounts/unmerge/bot";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/partner-sdk/provisional-accounts/unmerge/bot");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`BulkAddInviteTargetUsers`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct BulkAddInviteTargetUsersBody {
        pub user_ids: Vec<Snowflake>,
    }

    /// `POST` `/invites/{code}/target-users/bulk-add` — Add multiple target users to an existing invite.
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkAddInviteTargetUsers {
        pub code: String,
        pub body: BulkAddInviteTargetUsersBody,
        pub audit_log_reason: Option<String>,
    }

    impl BulkAddInviteTargetUsers {
        /// Construct a new `BulkAddInviteTargetUsers` request.
        #[must_use]
        pub fn new(code: impl Into<String>, body: BulkAddInviteTargetUsersBody) -> Self {
            Self {
                code: code.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkAddInviteTargetUsers {
        const OPERATION_ID: &'static str = "bulk_add_invite_target_users";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}/target-users/bulk-add";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/invites/{}/target-users/bulk-add",
                encode_path_segment(&self.code)
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/bulk-ban` — bulk_ban_users_from_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkBanUsersFromGuild {
        pub guild_id: Snowflake,
        pub body: models::BulkBanUsersRequest,
        pub audit_log_reason: Option<String>,
    }

    impl BulkBanUsersFromGuild {
        /// Construct a new `BulkBanUsersFromGuild` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: models::BulkBanUsersRequest) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkBanUsersFromGuild {
        const OPERATION_ID: &'static str = "bulk_ban_users_from_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/bulk-ban";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::BulkBanUsersResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/bulk-ban", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`BulkDeleteMessages`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct BulkDeleteMessagesBody {
        pub messages: Vec<Snowflake>,
    }

    /// `POST` `/channels/{channel_id}/messages/bulk-delete` — bulk_delete_messages
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkDeleteMessages {
        pub channel_id: Snowflake,
        pub body: BulkDeleteMessagesBody,
        pub audit_log_reason: Option<String>,
    }

    impl BulkDeleteMessages {
        /// Construct a new `BulkDeleteMessages` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: BulkDeleteMessagesBody) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkDeleteMessages {
        const OPERATION_ID: &'static str = "bulk_delete_messages";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/bulk-delete";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/messages/bulk-delete", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`BulkRemoveInviteTargetUsers`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct BulkRemoveInviteTargetUsersBody {
        pub user_ids: Vec<Snowflake>,
    }

    /// `POST` `/invites/{code}/target-users/bulk-delete` — Remove multiple target users from an existing invite.
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkRemoveInviteTargetUsers {
        pub code: String,
        pub body: BulkRemoveInviteTargetUsersBody,
        pub audit_log_reason: Option<String>,
    }

    impl BulkRemoveInviteTargetUsers {
        /// Construct a new `BulkRemoveInviteTargetUsers` request.
        #[must_use]
        pub fn new(code: impl Into<String>, body: BulkRemoveInviteTargetUsersBody) -> Self {
            Self {
                code: code.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkRemoveInviteTargetUsers {
        const OPERATION_ID: &'static str = "bulk_remove_invite_target_users";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}/target-users/bulk-delete";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/invites/{}/target-users/bulk-delete",
                encode_path_segment(&self.code)
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/applications/{application_id}/commands` — bulk_set_application_commands
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkSetApplicationCommands {
        pub application_id: Snowflake,
        pub body: Vec<models::ApplicationCommandUpdateRequest>,
        pub audit_log_reason: Option<String>,
    }

    impl BulkSetApplicationCommands {
        /// Construct a new `BulkSetApplicationCommands` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            body: Vec<models::ApplicationCommandUpdateRequest>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkSetApplicationCommands {
        const OPERATION_ID: &'static str = "bulk_set_application_commands";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/commands";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ApplicationCommandResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/commands", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/applications/{application_id}/guilds/{guild_id}/commands` — bulk_set_guild_application_commands
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkSetGuildApplicationCommands {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub body: Vec<models::ApplicationCommandUpdateRequest>,
        pub audit_log_reason: Option<String>,
    }

    impl BulkSetGuildApplicationCommands {
        /// Construct a new `BulkSetGuildApplicationCommands` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            guild_id: impl Into<Snowflake>,
            body: Vec<models::ApplicationCommandUpdateRequest>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkSetGuildApplicationCommands {
        const OPERATION_ID: &'static str = "bulk_set_guild_application_commands";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ApplicationCommandResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands",
                self.application_id, self.guild_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/channels` — bulk_update_guild_channels
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkUpdateGuildChannels {
        pub guild_id: Snowflake,
        pub body: Vec<Value>,
        pub audit_log_reason: Option<String>,
    }

    impl BulkUpdateGuildChannels {
        /// Construct a new `BulkUpdateGuildChannels` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: Vec<Value>) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkUpdateGuildChannels {
        const OPERATION_ID: &'static str = "bulk_update_guild_channels";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/channels";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/channels", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/roles` — bulk_update_guild_roles
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkUpdateGuildRoles {
        pub guild_id: Snowflake,
        pub body: Vec<models::UpdateRolePositionsRequest>,
        pub audit_log_reason: Option<String>,
    }

    impl BulkUpdateGuildRoles {
        /// Construct a new `BulkUpdateGuildRoles` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: Vec<models::UpdateRolePositionsRequest>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkUpdateGuildRoles {
        const OPERATION_ID: &'static str = "bulk_update_guild_roles";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/roles";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::GuildRoleResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/roles", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/lobbies/{lobby_id}/members/bulk` — bulk_update_lobby_members
    #[derive(Clone, Debug, PartialEq)]
    pub struct BulkUpdateLobbyMembers {
        pub lobby_id: Snowflake,
        pub body: Vec<models::BulkLobbyMemberRequest>,
        pub audit_log_reason: Option<String>,
    }

    impl BulkUpdateLobbyMembers {
        /// Construct a new `BulkUpdateLobbyMembers` request.
        #[must_use]
        pub fn new(
            lobby_id: impl Into<Snowflake>,
            body: Vec<models::BulkLobbyMemberRequest>,
        ) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for BulkUpdateLobbyMembers {
        const OPERATION_ID: &'static str = "bulk_update_lobby_members";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/members/bulk";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::LobbyMemberResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/members/bulk", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/applications/{application_id}/entitlements/{entitlement_id}/consume` — consume_entitlement
    #[derive(Clone, Debug, PartialEq)]
    pub struct ConsumeEntitlement {
        pub application_id: Snowflake,
        pub entitlement_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl ConsumeEntitlement {
        /// Construct a new `ConsumeEntitlement` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            entitlement_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                entitlement_id: entitlement_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for ConsumeEntitlement {
        const OPERATION_ID: &'static str = "consume_entitlement";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/entitlements/{entitlement_id}/consume";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/entitlements/{}/consume",
                self.application_id, self.entitlement_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/users/counts` — Get the count of users subscribed to a guild scheduled event
    #[derive(Clone, Debug, PartialEq)]
    pub struct CountGuildScheduledEventUsers {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub guild_scheduled_event_exception_ids: Option<Vec<Snowflake>>,
    }

    impl CountGuildScheduledEventUsers {
        /// Construct a new `CountGuildScheduledEventUsers` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                guild_scheduled_event_exception_ids: None,
            }
        }
        pub fn guild_scheduled_event_exception_ids(mut self, value: Vec<Snowflake>) -> Self {
            self.guild_scheduled_event_exception_ids = Some(value);
            self
        }
    }

    impl Request for CountGuildScheduledEventUsers {
        const OPERATION_ID: &'static str = "count_guild_scheduled_event_users";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/users/counts";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ScheduledEventUserCountResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}/users/counts",
                self.guild_id, self.guild_scheduled_event_id
            );
            let mut query = Vec::new();
            if let Some(ref items) = self.guild_scheduled_event_exception_ids {
                for item in items {
                    query.push((
                        Cow::Borrowed("guild_scheduled_event_exception_ids"),
                        format_query_value(item),
                    ));
                }
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `POST` `/applications/{application_id}/commands` — create_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateApplicationCommand {
        pub application_id: Snowflake,
        pub body: models::ApplicationCommandCreateRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateApplicationCommand {
        /// Construct a new `CreateApplicationCommand` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            body: models::ApplicationCommandCreateRequest,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateApplicationCommand {
        const OPERATION_ID: &'static str = "create_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/commands";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationCommandResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/commands", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateApplicationEmoji`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateApplicationEmojiBody {
        pub image: String,
        pub name: String,
    }

    /// `POST` `/applications/{application_id}/emojis` — create_application_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateApplicationEmoji {
        pub application_id: Snowflake,
        pub body: CreateApplicationEmojiBody,
        pub audit_log_reason: Option<String>,
    }

    impl CreateApplicationEmoji {
        /// Construct a new `CreateApplicationEmoji` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, body: CreateApplicationEmojiBody) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateApplicationEmoji {
        const OPERATION_ID: &'static str = "create_application_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/emojis";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EmojiResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/emojis", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/auto-moderation/rules` — create_auto_moderation_rule
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateAutoModerationRule {
        pub guild_id: Snowflake,
        pub body: models::CreateAutoModerationRuleBodyUnion,
        pub audit_log_reason: Option<String>,
    }

    impl CreateAutoModerationRule {
        /// Construct a new `CreateAutoModerationRule` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: models::CreateAutoModerationRuleBodyUnion,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateAutoModerationRule {
        const OPERATION_ID: &'static str = "create_auto_moderation_rule";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/auto-moderation/rules";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseAutoModerationRulesItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/auto-moderation/rules", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/invites` — create_channel_invite
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateChannelInvite {
        pub channel_id: Snowflake,
        pub body: models::CreateChannelInviteBodyUnion,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl CreateChannelInvite {
        /// Construct a new `CreateChannelInvite` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            body: models::CreateChannelInviteBodyUnion,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateChannelInvite {
        const OPERATION_ID: &'static str = "create_channel_invite";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/invites";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::ListChannelInvitesResponseItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/invites", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/users/@me/channels` — create_dm
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateDm {
        pub body: models::CreatePrivateChannelRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateDm {
        /// Construct a new `CreateDm` request.
        #[must_use]
        pub fn new(body: models::CreatePrivateChannelRequest) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateDm {
        const OPERATION_ID: &'static str = "create_dm";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/users/@me/channels";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::AddGroupDmUserResponseUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/users/@me/channels");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/applications/{application_id}/entitlements` — create_entitlement
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateEntitlement {
        pub application_id: Snowflake,
        pub body: models::CreateEntitlementRequestData,
        pub audit_log_reason: Option<String>,
    }

    impl CreateEntitlement {
        /// Construct a new `CreateEntitlement` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            body: models::CreateEntitlementRequestData,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateEntitlement {
        const OPERATION_ID: &'static str = "create_entitlement";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/entitlements";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EntitlementResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/entitlements", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/applications/{application_id}/guilds/{guild_id}/commands` — create_guild_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildApplicationCommand {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub body: models::ApplicationCommandCreateRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildApplicationCommand {
        /// Construct a new `CreateGuildApplicationCommand` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            guild_id: impl Into<Snowflake>,
            body: models::ApplicationCommandCreateRequest,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildApplicationCommand {
        const OPERATION_ID: &'static str = "create_guild_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationCommandResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands",
                self.application_id, self.guild_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/channels` — create_guild_channel
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildChannel {
        pub guild_id: Snowflake,
        pub body: models::CreateGuildChannelRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildChannel {
        /// Construct a new `CreateGuildChannel` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: models::CreateGuildChannelRequest,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildChannel {
        const OPERATION_ID: &'static str = "create_guild_channel";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/channels";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildChannelResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/channels", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateGuildEmoji`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateGuildEmojiBody {
        pub image: String,
        pub name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub roles: Option<Vec<Option<Snowflake>>>,
    }

    /// `POST` `/guilds/{guild_id}/emojis` — create_guild_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildEmoji {
        pub guild_id: Snowflake,
        pub body: CreateGuildEmojiBody,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildEmoji {
        /// Construct a new `CreateGuildEmoji` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: CreateGuildEmojiBody) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildEmoji {
        const OPERATION_ID: &'static str = "create_guild_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/emojis";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EmojiResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/emojis", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/roles` — create_guild_role
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildRole {
        pub guild_id: Snowflake,
        pub body: models::CreateRoleRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildRole {
        /// Construct a new `CreateGuildRole` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: models::CreateRoleRequest) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildRole {
        const OPERATION_ID: &'static str = "create_guild_role";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/roles";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildRoleResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/roles", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/scheduled-events` — create_guild_scheduled_event
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildScheduledEvent {
        pub guild_id: Snowflake,
        pub body: models::CreateGuildScheduledEventBodyUnion,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildScheduledEvent {
        /// Construct a new `CreateGuildScheduledEvent` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: models::CreateGuildScheduledEventBodyUnion,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildScheduledEvent {
        const OPERATION_ID: &'static str = "create_guild_scheduled_event";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/scheduled-events";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseGuildScheduledEventsItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/scheduled-events", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/exceptions` — Create an exception to a recurring guild scheduled event
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildScheduledEventException {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub body: models::GuildScheduledEventExceptionCreateRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildScheduledEventException {
        /// Construct a new `CreateGuildScheduledEventException` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
            body: models::GuildScheduledEventExceptionCreateRequest,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildScheduledEventException {
        const OPERATION_ID: &'static str = "create_guild_scheduled_event_exception";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str =
            "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/exceptions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildScheduledEventExceptionResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}/exceptions",
                self.guild_id, self.guild_scheduled_event_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/soundboard-sounds` — create_guild_soundboard_sound
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildSoundboardSound {
        pub guild_id: Snowflake,
        pub body: models::SoundboardCreateRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildSoundboardSound {
        /// Construct a new `CreateGuildSoundboardSound` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: models::SoundboardCreateRequest) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildSoundboardSound {
        const OPERATION_ID: &'static str = "create_guild_soundboard_sound";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/soundboard-sounds";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::SoundboardSoundResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/soundboard-sounds", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateGuildSticker`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateGuildStickerBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub description: Option<String>,
        pub file: String,
        pub name: String,
        pub tags: String,
    }

    /// `POST` `/guilds/{guild_id}/stickers` — create_guild_sticker
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildSticker {
        pub guild_id: Snowflake,
        pub body: CreateGuildStickerBody,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildSticker {
        /// Construct a new `CreateGuildSticker` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: CreateGuildStickerBody) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildSticker {
        const OPERATION_ID: &'static str = "create_guild_sticker";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/stickers";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildStickerResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/stickers", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateGuildTemplate`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateGuildTemplateBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub description: Option<String>,
        pub name: String,
    }

    /// `POST` `/guilds/{guild_id}/templates` — create_guild_template
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateGuildTemplate {
        pub guild_id: Snowflake,
        pub body: CreateGuildTemplateBody,
        pub audit_log_reason: Option<String>,
    }

    impl CreateGuildTemplate {
        /// Construct a new `CreateGuildTemplate` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: CreateGuildTemplateBody) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateGuildTemplate {
        const OPERATION_ID: &'static str = "create_guild_template";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/templates";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildTemplateResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/templates", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/interactions/{interaction_id}/{interaction_token}/callback` — create_interaction_response
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateInteractionResponse {
        pub interaction_id: Snowflake,
        pub interaction_token: String,
        pub with_response: Option<bool>,
        pub body: models::CreateInteractionResponseBodyUnion,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl CreateInteractionResponse {
        /// Construct a new `CreateInteractionResponse` request.
        #[must_use]
        pub fn new(
            interaction_id: impl Into<Snowflake>,
            interaction_token: impl Into<String>,
            body: models::CreateInteractionResponseBodyUnion,
        ) -> Self {
            Self {
                interaction_id: interaction_id.into(),
                interaction_token: interaction_token.into(),
                with_response: None,
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn with_response(mut self, value: bool) -> Self {
            self.with_response = Some(value);
            self
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateInteractionResponse {
        const OPERATION_ID: &'static str = "create_interaction_response";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str =
            "/interactions/{interaction_id}/{interaction_token}/callback";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::InteractionToken;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::InteractionCallbackResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/interactions/{}/{}/callback",
                self.interaction_id,
                encode_path_segment(&self.interaction_token)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.with_response {
                query.push((Cow::Borrowed("with_response"), format_query_value(value)));
            }
            let major_param = MajorParam::Interaction(self.interaction_token.clone());
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/lobbies/{lobby_id}/members/@me/invites` — create_linked_lobby_guild_invite_for_self
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateLinkedLobbyGuildInviteForSelf {
        pub lobby_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl CreateLinkedLobbyGuildInviteForSelf {
        /// Construct a new `CreateLinkedLobbyGuildInviteForSelf` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateLinkedLobbyGuildInviteForSelf {
        const OPERATION_ID: &'static str = "create_linked_lobby_guild_invite_for_self";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/members/@me/invites";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyGuildInviteResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/members/@me/invites", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/lobbies/{lobby_id}/members/{user_id}/invites` — create_linked_lobby_guild_invite_for_user
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateLinkedLobbyGuildInviteForUser {
        pub lobby_id: Snowflake,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl CreateLinkedLobbyGuildInviteForUser {
        /// Construct a new `CreateLinkedLobbyGuildInviteForUser` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateLinkedLobbyGuildInviteForUser {
        const OPERATION_ID: &'static str = "create_linked_lobby_guild_invite_for_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/members/{user_id}/invites";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyGuildInviteResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/lobbies/{}/members/{}/invites",
                self.lobby_id, self.user_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateLobby`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateLobbyBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub flags: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub idle_timeout_seconds: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub members: Option<Vec<models::LobbyMemberRequest>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub metadata: Option<BTreeMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub override_event_webhooks_url: Option<String>,
    }

    /// `POST` `/lobbies` — create_lobby
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateLobby {
        pub body: CreateLobbyBody,
        pub audit_log_reason: Option<String>,
    }

    impl CreateLobby {
        /// Construct a new `CreateLobby` request.
        #[must_use]
        pub fn new(body: CreateLobbyBody) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateLobby {
        const OPERATION_ID: &'static str = "create_lobby";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/lobbies";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/lobbies");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/lobbies/{lobby_id}/messages` — create_lobby_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateLobbyMessage {
        pub lobby_id: Snowflake,
        pub body: models::SDKMessageRequest,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl CreateLobbyMessage {
        /// Construct a new `CreateLobbyMessage` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>, body: models::SDKMessageRequest) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateLobbyMessage {
        const OPERATION_ID: &'static str = "create_lobby_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/messages";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyMessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/messages", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/messages` — create_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateMessage {
        pub channel_id: Snowflake,
        pub body: models::MessageCreateRequest,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl CreateMessage {
        /// Construct a new `CreateMessage` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: models::MessageCreateRequest) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateMessage {
        const OPERATION_ID: &'static str = "create_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/messages", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateOrJoinLobby`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateOrJoinLobbyBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub flags: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub idle_timeout_seconds: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub lobby_metadata: Option<BTreeMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub member_metadata: Option<BTreeMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        pub secret: String,
    }

    /// `PUT` `/lobbies` — create_or_join_lobby
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateOrJoinLobby {
        pub body: CreateOrJoinLobbyBody,
        pub audit_log_reason: Option<String>,
    }

    impl CreateOrJoinLobby {
        /// Construct a new `CreateOrJoinLobby` request.
        #[must_use]
        pub fn new(body: CreateOrJoinLobbyBody) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateOrJoinLobby {
        const OPERATION_ID: &'static str = "create_or_join_lobby";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/lobbies";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/lobbies");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/channels/{channel_id}/messages/pins/{message_id}` — create_pin
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreatePin {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl CreatePin {
        /// Construct a new `CreatePin` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreatePin {
        const OPERATION_ID: &'static str = "create_pin";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/pins/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/pins/{}",
                self.channel_id, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateStageInstance`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateStageInstanceBody {
        pub channel_id: Snowflake,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub guild_scheduled_event_id: Option<Snowflake>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub privacy_level: Option<models::StageInstancesPrivacyLevels>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub send_start_notification: Option<bool>,
        pub topic: String,
    }

    /// `POST` `/stage-instances` — create_stage_instance
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateStageInstance {
        pub body: CreateStageInstanceBody,
        pub audit_log_reason: Option<String>,
    }

    impl CreateStageInstance {
        /// Construct a new `CreateStageInstance` request.
        #[must_use]
        pub fn new(body: CreateStageInstanceBody) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateStageInstance {
        const OPERATION_ID: &'static str = "create_stage_instance";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/stage-instances";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::StageInstanceResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/stage-instances");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/threads` — create_thread
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateThread {
        pub channel_id: Snowflake,
        pub body: models::CreateThreadBodyUnion,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl CreateThread {
        /// Construct a new `CreateThread` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: models::CreateThreadBodyUnion) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateThread {
        const OPERATION_ID: &'static str = "create_thread";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/threads";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::CreatedThreadResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/threads", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/messages/{message_id}/threads` — create_thread_from_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateThreadFromMessage {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub body: models::CreateTextThreadWithMessageRequest,
        pub audit_log_reason: Option<String>,
    }

    impl CreateThreadFromMessage {
        /// Construct a new `CreateThreadFromMessage` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            body: models::CreateTextThreadWithMessageRequest,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateThreadFromMessage {
        const OPERATION_ID: &'static str = "create_thread_from_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/{message_id}/threads";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ThreadResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/threads",
                self.channel_id, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`CreateWebhook`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct CreateWebhookBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub avatar: Option<String>,
        pub name: String,
    }

    /// `POST` `/channels/{channel_id}/webhooks` — create_webhook
    #[derive(Clone, Debug, PartialEq)]
    pub struct CreateWebhook {
        pub channel_id: Snowflake,
        pub body: CreateWebhookBody,
        pub audit_log_reason: Option<String>,
    }

    impl CreateWebhook {
        /// Construct a new `CreateWebhook` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: CreateWebhookBody) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CreateWebhook {
        const OPERATION_ID: &'static str = "create_webhook";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/webhooks";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildIncomingWebhookResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/webhooks", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/messages/{message_id}/crosspost` — crosspost_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct CrosspostMessage {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl CrosspostMessage {
        /// Construct a new `CrosspostMessage` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for CrosspostMessage {
        const OPERATION_ID: &'static str = "crosspost_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/messages/{message_id}/crosspost";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/crosspost",
                self.channel_id, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/messages/{message_id}/reactions` — delete_all_message_reactions
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteAllMessageReactions {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteAllMessageReactions {
        /// Construct a new `DeleteAllMessageReactions` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteAllMessageReactions {
        const OPERATION_ID: &'static str = "delete_all_message_reactions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/messages/{message_id}/reactions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/reactions",
                self.channel_id, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}` — delete_all_message_reactions_by_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteAllMessageReactionsByEmoji {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub emoji_name: String,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteAllMessageReactionsByEmoji {
        /// Construct a new `DeleteAllMessageReactionsByEmoji` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            emoji_name: impl Into<String>,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                emoji_name: emoji_name.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteAllMessageReactionsByEmoji {
        const OPERATION_ID: &'static str = "delete_all_message_reactions_by_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/reactions/{}",
                self.channel_id,
                self.message_id,
                encode_path_segment(&self.emoji_name)
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/applications/{application_id}/commands/{command_id}` — delete_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteApplicationCommand {
        pub application_id: Snowflake,
        pub command_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteApplicationCommand {
        /// Construct a new `DeleteApplicationCommand` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, command_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                command_id: command_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteApplicationCommand {
        const OPERATION_ID: &'static str = "delete_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/commands/{command_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/commands/{}",
                self.application_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/applications/{application_id}/emojis/{emoji_id}` — delete_application_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteApplicationEmoji {
        pub application_id: Snowflake,
        pub emoji_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteApplicationEmoji {
        /// Construct a new `DeleteApplicationEmoji` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, emoji_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                emoji_id: emoji_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteApplicationEmoji {
        const OPERATION_ID: &'static str = "delete_application_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/emojis/{emoji_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/emojis/{}",
                self.application_id, self.emoji_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/users/@me/applications/{application_id}/role-connection` — delete_application_user_role_connection
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteApplicationUserRoleConnection {
        pub application_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteApplicationUserRoleConnection {
        /// Construct a new `DeleteApplicationUserRoleConnection` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteApplicationUserRoleConnection {
        const OPERATION_ID: &'static str = "delete_application_user_role_connection";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/users/@me/applications/{application_id}/role-connection";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::OAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/users/@me/applications/{}/role-connection",
                self.application_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/auto-moderation/rules/{rule_id}` — delete_auto_moderation_rule
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteAutoModerationRule {
        pub guild_id: Snowflake,
        pub rule_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteAutoModerationRule {
        /// Construct a new `DeleteAutoModerationRule` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, rule_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                rule_id: rule_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteAutoModerationRule {
        const OPERATION_ID: &'static str = "delete_auto_moderation_rule";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/auto-moderation/rules/{rule_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/auto-moderation/rules/{}",
                self.guild_id, self.rule_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}` — delete_channel
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteChannel {
        pub channel_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteChannel {
        /// Construct a new `DeleteChannel` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteChannel {
        const OPERATION_ID: &'static str = "delete_channel";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ResolvedObjectsResponseChannelsValueUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/permissions/{overwrite_id}` — delete_channel_permission_overwrite
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteChannelPermissionOverwrite {
        pub channel_id: Snowflake,
        pub overwrite_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteChannelPermissionOverwrite {
        /// Construct a new `DeleteChannelPermissionOverwrite` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, overwrite_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                overwrite_id: overwrite_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteChannelPermissionOverwrite {
        const OPERATION_ID: &'static str = "delete_channel_permission_overwrite";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/permissions/{overwrite_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/permissions/{}",
                self.channel_id, self.overwrite_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/applications/{application_id}/entitlements/{entitlement_id}` — delete_entitlement
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteEntitlement {
        pub application_id: Snowflake,
        pub entitlement_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteEntitlement {
        /// Construct a new `DeleteEntitlement` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            entitlement_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                entitlement_id: entitlement_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteEntitlement {
        const OPERATION_ID: &'static str = "delete_entitlement";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/entitlements/{entitlement_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/entitlements/{}",
                self.application_id, self.entitlement_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/recipients/{user_id}` — delete_group_dm_user
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGroupDmUser {
        pub channel_id: Snowflake,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGroupDmUser {
        /// Construct a new `DeleteGroupDmUser` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGroupDmUser {
        const OPERATION_ID: &'static str = "delete_group_dm_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/recipients/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/recipients/{}", self.channel_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/applications/{application_id}/guilds/{guild_id}/commands/{command_id}` — delete_guild_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildApplicationCommand {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub command_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildApplicationCommand {
        /// Construct a new `DeleteGuildApplicationCommand` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            guild_id: impl Into<Snowflake>,
            command_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                command_id: command_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildApplicationCommand {
        const OPERATION_ID: &'static str = "delete_guild_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands/{command_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands/{}",
                self.application_id, self.guild_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/emojis/{emoji_id}` — delete_guild_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildEmoji {
        pub guild_id: Snowflake,
        pub emoji_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildEmoji {
        /// Construct a new `DeleteGuildEmoji` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, emoji_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                emoji_id: emoji_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildEmoji {
        const OPERATION_ID: &'static str = "delete_guild_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/emojis/{emoji_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/emojis/{}", self.guild_id, self.emoji_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/integrations/{integration_id}` — delete_guild_integration
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildIntegration {
        pub guild_id: Snowflake,
        pub integration_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildIntegration {
        /// Construct a new `DeleteGuildIntegration` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, integration_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                integration_id: integration_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildIntegration {
        const OPERATION_ID: &'static str = "delete_guild_integration";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/integrations/{integration_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/integrations/{}",
                self.guild_id, self.integration_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/members/{user_id}` — delete_guild_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildMember {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildMember {
        /// Construct a new `DeleteGuildMember` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildMember {
        const OPERATION_ID: &'static str = "delete_guild_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/members/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/members/{user_id}/roles/{role_id}` — delete_guild_member_role
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildMemberRole {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub role_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildMemberRole {
        /// Construct a new `DeleteGuildMemberRole` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            role_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                role_id: role_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildMemberRole {
        const OPERATION_ID: &'static str = "delete_guild_member_role";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/{user_id}/roles/{role_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/members/{}/roles/{}",
                self.guild_id, self.user_id, self.role_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/roles/{role_id}` — delete_guild_role
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildRole {
        pub guild_id: Snowflake,
        pub role_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildRole {
        /// Construct a new `DeleteGuildRole` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, role_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                role_id: role_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildRole {
        const OPERATION_ID: &'static str = "delete_guild_role";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/roles/{role_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/roles/{}", self.guild_id, self.role_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}` — delete_guild_scheduled_event
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildScheduledEvent {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildScheduledEvent {
        /// Construct a new `DeleteGuildScheduledEvent` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildScheduledEvent {
        const OPERATION_ID: &'static str = "delete_guild_scheduled_event";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}",
                self.guild_id, self.guild_scheduled_event_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/exceptions/{exception_id}` — Delete an exception to a recurring guild scheduled event
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildScheduledEventException {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub exception_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildScheduledEventException {
        /// Construct a new `DeleteGuildScheduledEventException` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
            exception_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                exception_id: exception_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildScheduledEventException {
        const OPERATION_ID: &'static str = "delete_guild_scheduled_event_exception";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/exceptions/{exception_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}/exceptions/{}",
                self.guild_id, self.guild_scheduled_event_id, self.exception_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/soundboard-sounds/{sound_id}` — delete_guild_soundboard_sound
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildSoundboardSound {
        pub guild_id: Snowflake,
        pub sound_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildSoundboardSound {
        /// Construct a new `DeleteGuildSoundboardSound` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, sound_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                sound_id: sound_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildSoundboardSound {
        const OPERATION_ID: &'static str = "delete_guild_soundboard_sound";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/soundboard-sounds/{sound_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/soundboard-sounds/{}",
                self.guild_id, self.sound_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/stickers/{sticker_id}` — delete_guild_sticker
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildSticker {
        pub guild_id: Snowflake,
        pub sticker_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildSticker {
        /// Construct a new `DeleteGuildSticker` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, sticker_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                sticker_id: sticker_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildSticker {
        const OPERATION_ID: &'static str = "delete_guild_sticker";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/stickers/{sticker_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/stickers/{}", self.guild_id, self.sticker_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/templates/{code}` — delete_guild_template
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteGuildTemplate {
        pub guild_id: Snowflake,
        pub code: String,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteGuildTemplate {
        /// Construct a new `DeleteGuildTemplate` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, code: impl Into<String>) -> Self {
            Self {
                guild_id: guild_id.into(),
                code: code.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteGuildTemplate {
        const OPERATION_ID: &'static str = "delete_guild_template";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/templates/{code}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildTemplateResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/templates/{}",
                self.guild_id,
                encode_path_segment(&self.code)
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/lobbies/{lobby_id}` — Deletes the specified lobby if it exists. It is safe to call even if the lobby is already deleted.
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteLobby {
        pub lobby_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteLobby {
        /// Construct a new `DeleteLobby` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteLobby {
        const OPERATION_ID: &'static str = "delete_lobby";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/lobbies/{lobby_id}/members/{user_id}` — delete_lobby_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteLobbyMember {
        pub lobby_id: Snowflake,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteLobbyMember {
        /// Construct a new `DeleteLobbyMember` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteLobbyMember {
        const OPERATION_ID: &'static str = "delete_lobby_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/members/{}", self.lobby_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/messages/{message_id}` — delete_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteMessage {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteMessage {
        /// Construct a new `DeleteMessage` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteMessage {
        const OPERATION_ID: &'static str = "delete_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/messages/{}", self.channel_id, self.message_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}/@me` — delete_my_message_reaction
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteMyMessageReaction {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub emoji_name: String,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteMyMessageReaction {
        /// Construct a new `DeleteMyMessageReaction` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            emoji_name: impl Into<String>,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                emoji_name: emoji_name.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteMyMessageReaction {
        const OPERATION_ID: &'static str = "delete_my_message_reaction";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/reactions/{}/@me",
                self.channel_id,
                self.message_id,
                encode_path_segment(&self.emoji_name)
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/webhooks/{webhook_id}/{webhook_token}/messages/@original` — delete_original_webhook_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteOriginalWebhookMessage {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub thread_id: Option<Snowflake>,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteOriginalWebhookMessage {
        /// Construct a new `DeleteOriginalWebhookMessage` request.
        #[must_use]
        pub fn new(webhook_id: impl Into<Snowflake>, webhook_token: impl Into<String>) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                thread_id: None,
                audit_log_reason: None,
            }
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteOriginalWebhookMessage {
        const OPERATION_ID: &'static str = "delete_original_webhook_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/webhooks/{webhook_id}/{webhook_token}/messages/@original";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/messages/@original",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/messages/pins/{message_id}` — delete_pin
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeletePin {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeletePin {
        /// Construct a new `DeletePin` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeletePin {
        const OPERATION_ID: &'static str = "delete_pin";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/pins/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/pins/{}",
                self.channel_id, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/stage-instances/{channel_id}` — delete_stage_instance
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteStageInstance {
        pub channel_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteStageInstance {
        /// Construct a new `DeleteStageInstance` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteStageInstance {
        const OPERATION_ID: &'static str = "delete_stage_instance";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/stage-instances/{channel_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/stage-instances/{}", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/thread-members/{user_id}` — delete_thread_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteThreadMember {
        pub channel_id: Snowflake,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteThreadMember {
        /// Construct a new `DeleteThreadMember` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteThreadMember {
        const OPERATION_ID: &'static str = "delete_thread_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/thread-members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/thread-members/{}",
                self.channel_id, self.user_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}/{user_id}` — delete_user_message_reaction
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteUserMessageReaction {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub emoji_name: String,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteUserMessageReaction {
        /// Construct a new `DeleteUserMessageReaction` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            emoji_name: impl Into<String>,
            user_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                emoji_name: emoji_name.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteUserMessageReaction {
        const OPERATION_ID: &'static str = "delete_user_message_reaction";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/reactions/{}/{}",
                self.channel_id,
                self.message_id,
                encode_path_segment(&self.emoji_name),
                self.user_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/webhooks/{webhook_id}` — delete_webhook
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteWebhook {
        pub webhook_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteWebhook {
        /// Construct a new `DeleteWebhook` request.
        #[must_use]
        pub fn new(webhook_id: impl Into<Snowflake>) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteWebhook {
        const OPERATION_ID: &'static str = "delete_webhook";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/webhooks/{}", self.webhook_id);
            let query = Vec::new();
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: None,
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/webhooks/{webhook_id}/{webhook_token}` — delete_webhook_by_token
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteWebhookByToken {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteWebhookByToken {
        /// Construct a new `DeleteWebhookByToken` request.
        #[must_use]
        pub fn new(webhook_id: impl Into<Snowflake>, webhook_token: impl Into<String>) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteWebhookByToken {
        const OPERATION_ID: &'static str = "delete_webhook_by_token";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}/{webhook_token}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let query = Vec::new();
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/webhooks/{webhook_id}/{webhook_token}/messages/{message_id}` — delete_webhook_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeleteWebhookMessage {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub message_id: Snowflake,
        pub thread_id: Option<Snowflake>,
        pub audit_log_reason: Option<String>,
    }

    impl DeleteWebhookMessage {
        /// Construct a new `DeleteWebhookMessage` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            message_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                message_id: message_id.into(),
                thread_id: None,
                audit_log_reason: None,
            }
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeleteWebhookMessage {
        const OPERATION_ID: &'static str = "delete_webhook_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str =
            "/webhooks/{webhook_id}/{webhook_token}/messages/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/messages/{}",
                self.webhook_id,
                encode_path_segment(&self.webhook_token),
                self.message_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/channels/{channel_id}/pins/{message_id}` — deprecated_create_pin
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeprecatedCreatePin {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeprecatedCreatePin {
        /// Construct a new `DeprecatedCreatePin` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeprecatedCreatePin {
        const OPERATION_ID: &'static str = "deprecated_create_pin";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/pins/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/pins/{}", self.channel_id, self.message_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/pins/{message_id}` — deprecated_delete_pin
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeprecatedDeletePin {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl DeprecatedDeletePin {
        /// Construct a new `DeprecatedDeletePin` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for DeprecatedDeletePin {
        const OPERATION_ID: &'static str = "deprecated_delete_pin";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/pins/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/pins/{}", self.channel_id, self.message_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/pins` — deprecated_list_pins
    #[derive(Clone, Debug, PartialEq)]
    pub struct DeprecatedListPins {
        pub channel_id: Snowflake,
    }

    impl DeprecatedListPins {
        /// Construct a new `DeprecatedListPins` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
            }
        }
    }

    impl Request for DeprecatedListPins {
        const OPERATION_ID: &'static str = "deprecated_list_pins";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/pins";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::MessageResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/pins", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// Request body for [`EditLobby`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct EditLobbyBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub flags: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub idle_timeout_seconds: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub members: Option<Vec<models::LobbyMemberRequest>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub metadata: Option<BTreeMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub override_event_webhooks_url: Option<String>,
    }

    /// `PATCH` `/lobbies/{lobby_id}` — edit_lobby
    #[derive(Clone, Debug, PartialEq)]
    pub struct EditLobby {
        pub lobby_id: Snowflake,
        pub body: EditLobbyBody,
        pub audit_log_reason: Option<String>,
    }

    impl EditLobby {
        /// Construct a new `EditLobby` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>, body: EditLobbyBody) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for EditLobby {
        const OPERATION_ID: &'static str = "edit_lobby";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`EditLobbyChannelLink`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct EditLobbyChannelLinkBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub channel_id: Option<Snowflake>,
    }

    /// `PATCH` `/lobbies/{lobby_id}/channel-linking` — edit_lobby_channel_link
    #[derive(Clone, Debug, PartialEq)]
    pub struct EditLobbyChannelLink {
        pub lobby_id: Snowflake,
        pub body: EditLobbyChannelLinkBody,
        pub audit_log_reason: Option<String>,
    }

    impl EditLobbyChannelLink {
        /// Construct a new `EditLobbyChannelLink` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>, body: EditLobbyChannelLinkBody) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for EditLobbyChannelLink {
        const OPERATION_ID: &'static str = "edit_lobby_channel_link";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/channel-linking";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/channel-linking", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/webhooks/{webhook_id}/{webhook_token}/github` — execute_github_compatible_webhook
    #[derive(Clone, Debug, PartialEq)]
    pub struct ExecuteGithubCompatibleWebhook {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub wait: Option<bool>,
        pub thread_id: Option<Snowflake>,
        pub body: models::GithubWebhook,
        pub audit_log_reason: Option<String>,
    }

    impl ExecuteGithubCompatibleWebhook {
        /// Construct a new `ExecuteGithubCompatibleWebhook` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            body: models::GithubWebhook,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                wait: None,
                thread_id: None,
                body,
                audit_log_reason: None,
            }
        }
        pub fn wait(mut self, value: bool) -> Self {
            self.wait = Some(value);
            self
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for ExecuteGithubCompatibleWebhook {
        const OPERATION_ID: &'static str = "execute_github_compatible_webhook";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}/{webhook_token}/github";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/github",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.wait {
                query.push((Cow::Borrowed("wait"), format_query_value(value)));
            }
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/webhooks/{webhook_id}/{webhook_token}/slack` — execute_slack_compatible_webhook
    #[derive(Clone, Debug, PartialEq)]
    pub struct ExecuteSlackCompatibleWebhook {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub wait: Option<bool>,
        pub thread_id: Option<Snowflake>,
        pub body: models::SlackWebhook,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl ExecuteSlackCompatibleWebhook {
        /// Construct a new `ExecuteSlackCompatibleWebhook` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            body: models::SlackWebhook,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                wait: None,
                thread_id: None,
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn wait(mut self, value: bool) -> Self {
            self.wait = Some(value);
            self
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for ExecuteSlackCompatibleWebhook {
        const OPERATION_ID: &'static str = "execute_slack_compatible_webhook";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}/{webhook_token}/slack";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<String>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/slack",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.wait {
                query.push((Cow::Borrowed("wait"), format_query_value(value)));
            }
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/webhooks/{webhook_id}/{webhook_token}` — execute_webhook
    #[derive(Clone, Debug, PartialEq)]
    pub struct ExecuteWebhook {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub wait: Option<bool>,
        pub thread_id: Option<Snowflake>,
        pub with_components: Option<bool>,
        pub body: models::ExecuteWebhookBodyUnion,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl ExecuteWebhook {
        /// Construct a new `ExecuteWebhook` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            body: models::ExecuteWebhookBodyUnion,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                wait: None,
                thread_id: None,
                with_components: None,
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn wait(mut self, value: bool) -> Self {
            self.wait = Some(value);
            self
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
        pub fn with_components(mut self, value: bool) -> Self {
            self.with_components = Some(value);
            self
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for ExecuteWebhook {
        const OPERATION_ID: &'static str = "execute_webhook";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}/{webhook_token}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.wait {
                query.push((Cow::Borrowed("wait"), format_query_value(value)));
            }
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.with_components {
                query.push((Cow::Borrowed("with_components"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`FollowChannel`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct FollowChannelBody {
        pub webhook_channel_id: Snowflake,
    }

    /// `POST` `/channels/{channel_id}/followers` — follow_channel
    #[derive(Clone, Debug, PartialEq)]
    pub struct FollowChannel {
        pub channel_id: Snowflake,
        pub body: FollowChannelBody,
        pub audit_log_reason: Option<String>,
    }

    impl FollowChannel {
        /// Construct a new `FollowChannel` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: FollowChannelBody) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for FollowChannel {
        const OPERATION_ID: &'static str = "follow_channel";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/followers";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ChannelFollowerResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/followers", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/threads/active` — get_active_guild_threads
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetActiveGuildThreads {
        pub guild_id: Snowflake,
    }

    impl GetActiveGuildThreads {
        /// Construct a new `GetActiveGuildThreads` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetActiveGuildThreads {
        const OPERATION_ID: &'static str = "get_active_guild_threads";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/threads/active";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ThreadsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/threads/active", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/polls/{message_id}/answers/{answer_id}` — get_answer_voters
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetAnswerVoters {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub answer_id: i64,
        pub after: Option<Snowflake>,
        pub limit: Option<i64>,
    }

    impl GetAnswerVoters {
        /// Construct a new `GetAnswerVoters` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            answer_id: i64,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                answer_id,
                after: None,
                limit: None,
            }
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for GetAnswerVoters {
        const OPERATION_ID: &'static str = "get_answer_voters";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/polls/{message_id}/answers/{answer_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PollAnswerDetailsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/polls/{}/answers/{}",
                self.channel_id, self.message_id, self.answer_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}` — get_application
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetApplication {
        pub application_id: Snowflake,
    }

    impl GetApplication {
        /// Construct a new `GetApplication` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
            }
        }
    }

    impl Request for GetApplication {
        const OPERATION_ID: &'static str = "get_application";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PrivateApplicationResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/commands/{command_id}` — get_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetApplicationCommand {
        pub application_id: Snowflake,
        pub command_id: Snowflake,
    }

    impl GetApplicationCommand {
        /// Construct a new `GetApplicationCommand` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, command_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                command_id: command_id.into(),
            }
        }
    }

    impl Request for GetApplicationCommand {
        const OPERATION_ID: &'static str = "get_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/commands/{command_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationCommandResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/commands/{}",
                self.application_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/emojis/{emoji_id}` — get_application_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetApplicationEmoji {
        pub application_id: Snowflake,
        pub emoji_id: Snowflake,
    }

    impl GetApplicationEmoji {
        /// Construct a new `GetApplicationEmoji` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, emoji_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                emoji_id: emoji_id.into(),
            }
        }
    }

    impl Request for GetApplicationEmoji {
        const OPERATION_ID: &'static str = "get_application_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/emojis/{emoji_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EmojiResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/emojis/{}",
                self.application_id, self.emoji_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/role-connections/metadata` — get_application_role_connections_metadata
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetApplicationRoleConnectionsMetadata {
        pub application_id: Snowflake,
    }

    impl GetApplicationRoleConnectionsMetadata {
        /// Construct a new `GetApplicationRoleConnectionsMetadata` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
            }
        }
    }

    impl Request for GetApplicationRoleConnectionsMetadata {
        const OPERATION_ID: &'static str = "get_application_role_connections_metadata";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/role-connections/metadata";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output =
            JsonOutput<Option<Vec<models::ApplicationRoleConnectionsMetadataItemResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/role-connections/metadata",
                self.application_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/users/@me/applications/{application_id}/role-connection` — get_application_user_role_connection
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetApplicationUserRoleConnection {
        pub application_id: Snowflake,
    }

    impl GetApplicationUserRoleConnection {
        /// Construct a new `GetApplicationUserRoleConnection` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
            }
        }
    }

    impl Request for GetApplicationUserRoleConnection {
        const OPERATION_ID: &'static str = "get_application_user_role_connection";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/users/@me/applications/{application_id}/role-connection";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::OAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationUserRoleConnectionResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/users/@me/applications/{}/role-connection",
                self.application_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/auto-moderation/rules/{rule_id}` — get_auto_moderation_rule
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetAutoModerationRule {
        pub guild_id: Snowflake,
        pub rule_id: Snowflake,
    }

    impl GetAutoModerationRule {
        /// Construct a new `GetAutoModerationRule` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, rule_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                rule_id: rule_id.into(),
            }
        }
    }

    impl Request for GetAutoModerationRule {
        const OPERATION_ID: &'static str = "get_auto_moderation_rule";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/auto-moderation/rules/{rule_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseAutoModerationRulesItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/auto-moderation/rules/{}",
                self.guild_id, self.rule_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/gateway/bot` — get_bot_gateway
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetBotGateway {}

    impl GetBotGateway {
        /// Construct a new `GetBotGateway` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetBotGateway {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetBotGateway {
        const OPERATION_ID: &'static str = "get_bot_gateway";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/gateway/bot";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GatewayBotResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/gateway/bot");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}` — get_channel
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetChannel {
        pub channel_id: Snowflake,
    }

    impl GetChannel {
        /// Construct a new `GetChannel` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
            }
        }
    }

    impl Request for GetChannel {
        const OPERATION_ID: &'static str = "get_channel";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ResolvedObjectsResponseChannelsValueUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/permissions/member/{user_id}` — Returns the fully cascaded permissions for a member in this channel, applying their roles and the channel's permission overwrites.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetChannelMemberPermissions {
        pub channel_id: Snowflake,
        pub user_id: Snowflake,
        pub implicit: Option<bool>,
    }

    impl GetChannelMemberPermissions {
        /// Construct a new `GetChannelMemberPermissions` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                user_id: user_id.into(),
                implicit: None,
            }
        }
        pub fn implicit(mut self, value: bool) -> Self {
            self.implicit = Some(value);
            self
        }
    }

    impl Request for GetChannelMemberPermissions {
        const OPERATION_ID: &'static str = "get_channel_member_permissions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/permissions/member/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PermissionsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/permissions/member/{}",
                self.channel_id, self.user_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.implicit {
                query.push((Cow::Borrowed("implicit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/permissions/role/{role_id}` — Returns the permissions a role grants in this channel, applying the channel's permission overwrites on top of the role's guild-level permissions.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetChannelRolePermissions {
        pub channel_id: Snowflake,
        pub role_id: Snowflake,
        pub implicit: Option<bool>,
    }

    impl GetChannelRolePermissions {
        /// Construct a new `GetChannelRolePermissions` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, role_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                role_id: role_id.into(),
                implicit: None,
            }
        }
        pub fn implicit(mut self, value: bool) -> Self {
            self.implicit = Some(value);
            self
        }
    }

    impl Request for GetChannelRolePermissions {
        const OPERATION_ID: &'static str = "get_channel_role_permissions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/permissions/role/{role_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PermissionsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/permissions/role/{}",
                self.channel_id, self.role_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.implicit {
                query.push((Cow::Borrowed("implicit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/users/@me/applications/{application_id}/entitlements` — get_current_user_application_entitlements
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetCurrentUserApplicationEntitlements {
        pub application_id: Snowflake,
        pub sku_ids: Option<models::StringOrSnowflakeList>,
        pub exclude_consumed: Option<bool>,
    }

    impl GetCurrentUserApplicationEntitlements {
        /// Construct a new `GetCurrentUserApplicationEntitlements` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                sku_ids: None,
                exclude_consumed: None,
            }
        }
        pub fn sku_ids(mut self, value: models::StringOrSnowflakeList) -> Self {
            self.sku_ids = Some(value);
            self
        }
        pub fn exclude_consumed(mut self, value: bool) -> Self {
            self.exclude_consumed = Some(value);
            self
        }
    }

    impl Request for GetCurrentUserApplicationEntitlements {
        const OPERATION_ID: &'static str = "get_current_user_application_entitlements";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/users/@me/applications/{application_id}/entitlements";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::OAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::EntitlementResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/users/@me/applications/{}/entitlements",
                self.application_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.sku_ids {
                query.push((Cow::Borrowed("sku_ids"), format_query_value(value)));
            }
            if let Some(ref value) = self.exclude_consumed {
                query.push((Cow::Borrowed("exclude_consumed"), format_query_value(value)));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/entitlements/{entitlement_id}` — get_entitlement
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetEntitlement {
        pub application_id: Snowflake,
        pub entitlement_id: Snowflake,
    }

    impl GetEntitlement {
        /// Construct a new `GetEntitlement` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            entitlement_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                entitlement_id: entitlement_id.into(),
            }
        }
    }

    impl Request for GetEntitlement {
        const OPERATION_ID: &'static str = "get_entitlement";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/entitlements/{entitlement_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EntitlementResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/entitlements/{}",
                self.application_id, self.entitlement_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/entitlements` — get_entitlements
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetEntitlements {
        pub application_id: Snowflake,
        pub user_id: Option<Snowflake>,
        pub sku_ids: Option<models::StringOrSnowflakeList>,
        pub guild_id: Option<Snowflake>,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
        pub limit: Option<i64>,
        pub exclude_ended: Option<bool>,
        pub exclude_deleted: Option<bool>,
        pub only_active: Option<bool>,
    }

    impl GetEntitlements {
        /// Construct a new `GetEntitlements` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                user_id: None,
                sku_ids: None,
                guild_id: None,
                before: None,
                after: None,
                limit: None,
                exclude_ended: None,
                exclude_deleted: None,
                only_active: None,
            }
        }
        pub fn user_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.user_id = Some(value.into());
            self
        }
        pub fn sku_ids(mut self, value: models::StringOrSnowflakeList) -> Self {
            self.sku_ids = Some(value);
            self
        }
        pub fn guild_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.guild_id = Some(value.into());
            self
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn exclude_ended(mut self, value: bool) -> Self {
            self.exclude_ended = Some(value);
            self
        }
        pub fn exclude_deleted(mut self, value: bool) -> Self {
            self.exclude_deleted = Some(value);
            self
        }
        pub fn only_active(mut self, value: bool) -> Self {
            self.only_active = Some(value);
            self
        }
    }

    impl Request for GetEntitlements {
        const OPERATION_ID: &'static str = "get_entitlements";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/entitlements";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::EntitlementResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/entitlements", self.application_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.user_id {
                query.push((Cow::Borrowed("user_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.sku_ids {
                query.push((Cow::Borrowed("sku_ids"), format_query_value(value)));
            }
            if let Some(ref value) = self.guild_id {
                query.push((Cow::Borrowed("guild_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.exclude_ended {
                query.push((Cow::Borrowed("exclude_ended"), format_query_value(value)));
            }
            if let Some(ref value) = self.exclude_deleted {
                query.push((Cow::Borrowed("exclude_deleted"), format_query_value(value)));
            }
            if let Some(ref value) = self.only_active {
                query.push((Cow::Borrowed("only_active"), format_query_value(value)));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/gateway` — get_gateway
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGateway {}

    impl GetGateway {
        /// Construct a new `GetGateway` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetGateway {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetGateway {
        const OPERATION_ID: &'static str = "get_gateway";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/gateway";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GatewayResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/gateway");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}` — get_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuild {
        pub guild_id: Snowflake,
        pub with_counts: Option<bool>,
    }

    impl GetGuild {
        /// Construct a new `GetGuild` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                with_counts: None,
            }
        }
        pub fn with_counts(mut self, value: bool) -> Self {
            self.with_counts = Some(value);
            self
        }
    }

    impl Request for GetGuild {
        const OPERATION_ID: &'static str = "get_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildWithCountsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.with_counts {
                query.push((Cow::Borrowed("with_counts"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/guilds/{guild_id}/commands/{command_id}` — get_guild_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildApplicationCommand {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub command_id: Snowflake,
    }

    impl GetGuildApplicationCommand {
        /// Construct a new `GetGuildApplicationCommand` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            guild_id: impl Into<Snowflake>,
            command_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                command_id: command_id.into(),
            }
        }
    }

    impl Request for GetGuildApplicationCommand {
        const OPERATION_ID: &'static str = "get_guild_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands/{command_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationCommandResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands/{}",
                self.application_id, self.guild_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/guilds/{guild_id}/commands/{command_id}/permissions` — get_guild_application_command_permissions
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildApplicationCommandPermissions {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub command_id: Snowflake,
    }

    impl GetGuildApplicationCommandPermissions {
        /// Construct a new `GetGuildApplicationCommandPermissions` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            guild_id: impl Into<Snowflake>,
            command_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                command_id: command_id.into(),
            }
        }
    }

    impl Request for GetGuildApplicationCommandPermissions {
        const OPERATION_ID: &'static str = "get_guild_application_command_permissions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands/{command_id}/permissions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::CommandPermissionsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands/{}/permissions",
                self.application_id, self.guild_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/bans/{user_id}` — get_guild_ban
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildBan {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
    }

    impl GetGuildBan {
        /// Construct a new `GetGuildBan` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
            }
        }
    }

    impl Request for GetGuildBan {
        const OPERATION_ID: &'static str = "get_guild_ban";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/bans/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildBanResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/bans/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/emojis/{emoji_id}` — get_guild_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildEmoji {
        pub guild_id: Snowflake,
        pub emoji_id: Snowflake,
    }

    impl GetGuildEmoji {
        /// Construct a new `GetGuildEmoji` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, emoji_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                emoji_id: emoji_id.into(),
            }
        }
    }

    impl Request for GetGuildEmoji {
        const OPERATION_ID: &'static str = "get_guild_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/emojis/{emoji_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EmojiResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/emojis/{}", self.guild_id, self.emoji_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/requests` — List join requests for guild, optionally filtered by application status
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildJoinRequests {
        pub guild_id: Snowflake,
        pub status: Option<models::GuildJoinRequestApplicationStatus>,
        pub limit: Option<i64>,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
    }

    impl GetGuildJoinRequests {
        /// Construct a new `GetGuildJoinRequests` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                status: None,
                limit: None,
                before: None,
                after: None,
            }
        }
        pub fn status(mut self, value: models::GuildJoinRequestApplicationStatus) -> Self {
            self.status = Some(value);
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
    }

    impl Request for GetGuildJoinRequests {
        const OPERATION_ID: &'static str = "get_guild_join_requests";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/requests";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildJoinRequestsListResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/requests", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.status {
                query.push((Cow::Borrowed("status"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/members/{user_id}` — get_guild_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildMember {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
    }

    impl GetGuildMember {
        /// Construct a new `GetGuildMember` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
            }
        }
    }

    impl Request for GetGuildMember {
        const OPERATION_ID: &'static str = "get_guild_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildMemberResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/members/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/permissions/member/{user_id}` — Returns the fully cascaded guild-level permissions for a member, applying all of their roles including @everyone's
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildMemberPermissions {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
    }

    impl GetGuildMemberPermissions {
        /// Construct a new `GetGuildMemberPermissions` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
            }
        }
    }

    impl Request for GetGuildMemberPermissions {
        const OPERATION_ID: &'static str = "get_guild_member_permissions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/permissions/member/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PermissionsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/permissions/member/{}",
                self.guild_id, self.user_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/new-member-welcome` — get_guild_new_member_welcome
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildNewMemberWelcome {
        pub guild_id: Snowflake,
    }

    impl GetGuildNewMemberWelcome {
        /// Construct a new `GetGuildNewMemberWelcome` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildNewMemberWelcome {
        const OPERATION_ID: &'static str = "get_guild_new_member_welcome";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/new-member-welcome";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::GuildHomeSettingsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/new-member-welcome", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/preview` — get_guild_preview
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildPreview {
        pub guild_id: Snowflake,
    }

    impl GetGuildPreview {
        /// Construct a new `GetGuildPreview` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildPreview {
        const OPERATION_ID: &'static str = "get_guild_preview";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/preview";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildPreviewResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/preview", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/roles/{role_id}` — get_guild_role
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildRole {
        pub guild_id: Snowflake,
        pub role_id: Snowflake,
    }

    impl GetGuildRole {
        /// Construct a new `GetGuildRole` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, role_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                role_id: role_id.into(),
            }
        }
    }

    impl Request for GetGuildRole {
        const OPERATION_ID: &'static str = "get_guild_role";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/roles/{role_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildRoleResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/roles/{}", self.guild_id, self.role_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/permissions/role/{role_id}` — Returns the permissions a role grants at the guild level, combining the role's own permissions with @everyone's.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildRolePermissions {
        pub guild_id: Snowflake,
        pub role_id: Snowflake,
    }

    impl GetGuildRolePermissions {
        /// Construct a new `GetGuildRolePermissions` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, role_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                role_id: role_id.into(),
            }
        }
    }

    impl Request for GetGuildRolePermissions {
        const OPERATION_ID: &'static str = "get_guild_role_permissions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/permissions/role/{role_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PermissionsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/permissions/role/{}",
                self.guild_id, self.role_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}` — get_guild_scheduled_event
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildScheduledEvent {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub with_user_count: Option<bool>,
    }

    impl GetGuildScheduledEvent {
        /// Construct a new `GetGuildScheduledEvent` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                with_user_count: None,
            }
        }
        pub fn with_user_count(mut self, value: bool) -> Self {
            self.with_user_count = Some(value);
            self
        }
    }

    impl Request for GetGuildScheduledEvent {
        const OPERATION_ID: &'static str = "get_guild_scheduled_event";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseGuildScheduledEventsItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}",
                self.guild_id, self.guild_scheduled_event_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.with_user_count {
                query.push((Cow::Borrowed("with_user_count"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/soundboard-sounds/{sound_id}` — get_guild_soundboard_sound
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildSoundboardSound {
        pub guild_id: Snowflake,
        pub sound_id: Snowflake,
    }

    impl GetGuildSoundboardSound {
        /// Construct a new `GetGuildSoundboardSound` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, sound_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                sound_id: sound_id.into(),
            }
        }
    }

    impl Request for GetGuildSoundboardSound {
        const OPERATION_ID: &'static str = "get_guild_soundboard_sound";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/soundboard-sounds/{sound_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::SoundboardSoundResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/soundboard-sounds/{}",
                self.guild_id, self.sound_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/stickers/{sticker_id}` — get_guild_sticker
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildSticker {
        pub guild_id: Snowflake,
        pub sticker_id: Snowflake,
    }

    impl GetGuildSticker {
        /// Construct a new `GetGuildSticker` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, sticker_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                sticker_id: sticker_id.into(),
            }
        }
    }

    impl Request for GetGuildSticker {
        const OPERATION_ID: &'static str = "get_guild_sticker";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/stickers/{sticker_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildStickerResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/stickers/{}", self.guild_id, self.sticker_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/templates/{code}` — get_guild_template
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildTemplate {
        pub code: String,
    }

    impl GetGuildTemplate {
        /// Construct a new `GetGuildTemplate` request.
        #[must_use]
        pub fn new(code: impl Into<String>) -> Self {
            Self { code: code.into() }
        }
    }

    impl Request for GetGuildTemplate {
        const OPERATION_ID: &'static str = "get_guild_template";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/templates/{code}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildTemplateResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/templates/{}", encode_path_segment(&self.code));
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/vanity-url` — get_guild_vanity_url
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildVanityUrl {
        pub guild_id: Snowflake,
    }

    impl GetGuildVanityUrl {
        /// Construct a new `GetGuildVanityUrl` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildVanityUrl {
        const OPERATION_ID: &'static str = "get_guild_vanity_url";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/vanity-url";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::VanityURLResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/vanity-url", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/webhooks` — get_guild_webhooks
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildWebhooks {
        pub guild_id: Snowflake,
    }

    impl GetGuildWebhooks {
        /// Construct a new `GetGuildWebhooks` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildWebhooks {
        const OPERATION_ID: &'static str = "get_guild_webhooks";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/webhooks";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::GuildAuditLogResponseWebhooksItemUnion>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/webhooks", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/welcome-screen` — get_guild_welcome_screen
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildWelcomeScreen {
        pub guild_id: Snowflake,
    }

    impl GetGuildWelcomeScreen {
        /// Construct a new `GetGuildWelcomeScreen` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildWelcomeScreen {
        const OPERATION_ID: &'static str = "get_guild_welcome_screen";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/welcome-screen";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildWelcomeScreenResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/welcome-screen", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/widget.json` — get_guild_widget
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildWidget {
        pub guild_id: Snowflake,
    }

    impl GetGuildWidget {
        /// Construct a new `GetGuildWidget` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildWidget {
        const OPERATION_ID: &'static str = "get_guild_widget";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/widget.json";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::WidgetResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/widget.json", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/widget.png` — get_guild_widget_png
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildWidgetPng {
        pub guild_id: Snowflake,
        pub style: Option<models::WidgetImageStyles>,
    }

    impl GetGuildWidgetPng {
        /// Construct a new `GetGuildWidgetPng` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                style: None,
            }
        }
        pub fn style(mut self, value: models::WidgetImageStyles) -> Self {
            self.style = Some(value);
            self
        }
    }

    impl Request for GetGuildWidgetPng {
        const OPERATION_ID: &'static str = "get_guild_widget_png";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/widget.png";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Bytes;
        type Output = RawBytes;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/widget.png", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.style {
                query.push((Cow::Borrowed("style"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/widget` — get_guild_widget_settings
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildWidgetSettings {
        pub guild_id: Snowflake,
    }

    impl GetGuildWidgetSettings {
        /// Construct a new `GetGuildWidgetSettings` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildWidgetSettings {
        const OPERATION_ID: &'static str = "get_guild_widget_settings";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/widget";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::WidgetSettingsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/widget", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/onboarding` — get_guilds_onboarding
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetGuildsOnboarding {
        pub guild_id: Snowflake,
    }

    impl GetGuildsOnboarding {
        /// Construct a new `GetGuildsOnboarding` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetGuildsOnboarding {
        const OPERATION_ID: &'static str = "get_guilds_onboarding";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/onboarding";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::UserGuildOnboardingResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/onboarding", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/invites/{code}/target-users` — Get the target users for an invite.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetInviteTargetUsers {
        pub code: String,
    }

    impl GetInviteTargetUsers {
        /// Construct a new `GetInviteTargetUsers` request.
        #[must_use]
        pub fn new(code: impl Into<String>) -> Self {
            Self { code: code.into() }
        }
    }

    impl Request for GetInviteTargetUsers {
        const OPERATION_ID: &'static str = "get_invite_target_users";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}/target-users";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Text;
        type Output = RawText;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/invites/{}/target-users", encode_path_segment(&self.code));
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/invites/{code}/target-users/job-status` — Get the target users job status for an invite.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetInviteTargetUsersJobStatus {
        pub code: String,
    }

    impl GetInviteTargetUsersJobStatus {
        /// Construct a new `GetInviteTargetUsersJobStatus` request.
        #[must_use]
        pub fn new(code: impl Into<String>) -> Self {
            Self { code: code.into() }
        }
    }

    impl Request for GetInviteTargetUsersJobStatus {
        const OPERATION_ID: &'static str = "get_invite_target_users_job_status";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}/target-users/job-status";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::TargetUsersJobStatusResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/invites/{}/target-users/job-status",
                encode_path_segment(&self.code)
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/lobbies/{lobby_id}` — get_lobby
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetLobby {
        pub lobby_id: Snowflake,
    }

    impl GetLobby {
        /// Construct a new `GetLobby` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
            }
        }
    }

    impl Request for GetLobby {
        const OPERATION_ID: &'static str = "get_lobby";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::LobbyResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/lobbies/{lobby_id}/messages` — get_lobby_messages
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetLobbyMessages {
        pub lobby_id: Snowflake,
        pub limit: Option<i64>,
    }

    impl GetLobbyMessages {
        /// Construct a new `GetLobbyMessages` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                limit: None,
            }
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for GetLobbyMessages {
        const OPERATION_ID: &'static str = "get_lobby_messages";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/messages";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::LobbyMessageResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/messages", self.lobby_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/messages/{message_id}` — get_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetMessage {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
    }

    impl GetMessage {
        /// Construct a new `GetMessage` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
            }
        }
    }

    impl Request for GetMessage {
        const OPERATION_ID: &'static str = "get_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/messages/{}", self.channel_id, self.message_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/@me` — get_my_application
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetMyApplication {}

    impl GetMyApplication {
        /// Construct a new `GetMyApplication` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetMyApplication {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetMyApplication {
        const OPERATION_ID: &'static str = "get_my_application";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/applications/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PrivateApplicationResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/applications/@me");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/users/@me/guilds/{guild_id}/member` — get_my_guild_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetMyGuildMember {
        pub guild_id: Snowflake,
    }

    impl GetMyGuildMember {
        /// Construct a new `GetMyGuildMember` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetMyGuildMember {
        const OPERATION_ID: &'static str = "get_my_guild_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/users/@me/guilds/{guild_id}/member";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::OAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PrivateGuildMemberResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/users/@me/guilds/{}/member", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/oauth2/applications/@me` — get_my_oauth2_application
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetMyOauth2Application {}

    impl GetMyOauth2Application {
        /// Construct a new `GetMyOauth2Application` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetMyOauth2Application {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetMyOauth2Application {
        const OPERATION_ID: &'static str = "get_my_oauth2_application";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/oauth2/applications/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PrivateApplicationResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/oauth2/applications/@me");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/oauth2/@me` — get_my_oauth2_authorization
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetMyOauth2Authorization {}

    impl GetMyOauth2Authorization {
        /// Construct a new `GetMyOauth2Authorization` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetMyOauth2Authorization {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetMyOauth2Authorization {
        const OPERATION_ID: &'static str = "get_my_oauth2_authorization";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/oauth2/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::OAuth2GetAuthorizationResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/oauth2/@me");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/users/@me` — get_my_user
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetMyUser {}

    impl GetMyUser {
        /// Construct a new `GetMyUser` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetMyUser {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetMyUser {
        const OPERATION_ID: &'static str = "get_my_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/users/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::UserPIIResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/users/@me");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/oauth2/userinfo` — get_openid_connect_userinfo
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetOpenidConnectUserinfo {}

    impl GetOpenidConnectUserinfo {
        /// Construct a new `GetOpenidConnectUserinfo` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetOpenidConnectUserinfo {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetOpenidConnectUserinfo {
        const OPERATION_ID: &'static str = "get_openid_connect_userinfo";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/oauth2/userinfo";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::OAuth2GetOpenIDConnectUserInfoResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/oauth2/userinfo");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/webhooks/{webhook_id}/{webhook_token}/messages/@original` — get_original_webhook_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetOriginalWebhookMessage {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub thread_id: Option<Snowflake>,
    }

    impl GetOriginalWebhookMessage {
        /// Construct a new `GetOriginalWebhookMessage` request.
        #[must_use]
        pub fn new(webhook_id: impl Into<Snowflake>, webhook_token: impl Into<String>) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                thread_id: None,
            }
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
    }

    impl Request for GetOriginalWebhookMessage {
        const OPERATION_ID: &'static str = "get_original_webhook_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/webhooks/{webhook_id}/{webhook_token}/messages/@original";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/messages/@original",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/oauth2/keys` — get_public_keys
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetPublicKeys {}

    impl GetPublicKeys {
        /// Construct a new `GetPublicKeys` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetPublicKeys {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetPublicKeys {
        const OPERATION_ID: &'static str = "get_public_keys";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/oauth2/keys";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::OAuth2GetKeys>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/oauth2/keys");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/voice-states/@me` — get_self_voice_state
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetSelfVoiceState {
        pub guild_id: Snowflake,
    }

    impl GetSelfVoiceState {
        /// Construct a new `GetSelfVoiceState` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GetSelfVoiceState {
        const OPERATION_ID: &'static str = "get_self_voice_state";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/voice-states/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::VoiceStateResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/voice-states/@me", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/skus/{sku_id}/subscriptions/{subscription_id}` — Get a subscription by its ID.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetSkuSubscription {
        pub sku_id: Snowflake,
        pub subscription_id: Snowflake,
        pub user_id: Option<Snowflake>,
    }

    impl GetSkuSubscription {
        /// Construct a new `GetSkuSubscription` request.
        #[must_use]
        pub fn new(sku_id: impl Into<Snowflake>, subscription_id: impl Into<Snowflake>) -> Self {
            Self {
                sku_id: sku_id.into(),
                subscription_id: subscription_id.into(),
                user_id: None,
            }
        }
        pub fn user_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.user_id = Some(value.into());
            self
        }
    }

    impl Request for GetSkuSubscription {
        const OPERATION_ID: &'static str = "get_sku_subscription";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/skus/{sku_id}/subscriptions/{subscription_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::SubscriptionResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/skus/{}/subscriptions/{}",
                self.sku_id, self.subscription_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.user_id {
                query.push((Cow::Borrowed("user_id"), format_query_value(value)));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/skus/{sku_id}/subscriptions` — Returns all subscriptions containing the SKU, filtered by user.
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetSkuSubscriptions {
        pub sku_id: Snowflake,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
        pub limit: Option<i64>,
        pub user_id: Option<Snowflake>,
    }

    impl GetSkuSubscriptions {
        /// Construct a new `GetSkuSubscriptions` request.
        #[must_use]
        pub fn new(sku_id: impl Into<Snowflake>) -> Self {
            Self {
                sku_id: sku_id.into(),
                before: None,
                after: None,
                limit: None,
                user_id: None,
            }
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn user_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.user_id = Some(value.into());
            self
        }
    }

    impl Request for GetSkuSubscriptions {
        const OPERATION_ID: &'static str = "get_sku_subscriptions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/skus/{sku_id}/subscriptions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::SubscriptionResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/skus/{}/subscriptions", self.sku_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.user_id {
                query.push((Cow::Borrowed("user_id"), format_query_value(value)));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/soundboard-default-sounds` — get_soundboard_default_sounds
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetSoundboardDefaultSounds {}

    impl GetSoundboardDefaultSounds {
        /// Construct a new `GetSoundboardDefaultSounds` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for GetSoundboardDefaultSounds {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for GetSoundboardDefaultSounds {
        const OPERATION_ID: &'static str = "get_soundboard_default_sounds";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/soundboard-default-sounds";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::SoundboardSoundResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/soundboard-default-sounds");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/stage-instances/{channel_id}` — get_stage_instance
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetStageInstance {
        pub channel_id: Snowflake,
    }

    impl GetStageInstance {
        /// Construct a new `GetStageInstance` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
            }
        }
    }

    impl Request for GetStageInstance {
        const OPERATION_ID: &'static str = "get_stage_instance";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/stage-instances/{channel_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::StageInstanceResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/stage-instances/{}", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/stickers/{sticker_id}` — get_sticker
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetSticker {
        pub sticker_id: Snowflake,
    }

    impl GetSticker {
        /// Construct a new `GetSticker` request.
        #[must_use]
        pub fn new(sticker_id: impl Into<Snowflake>) -> Self {
            Self {
                sticker_id: sticker_id.into(),
            }
        }
    }

    impl Request for GetSticker {
        const OPERATION_ID: &'static str = "get_sticker";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/stickers/{sticker_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::BasicMessageResponseStickersItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/stickers/{}", self.sticker_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/sticker-packs/{pack_id}` — get_sticker_pack
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetStickerPack {
        pub pack_id: Snowflake,
    }

    impl GetStickerPack {
        /// Construct a new `GetStickerPack` request.
        #[must_use]
        pub fn new(pack_id: impl Into<Snowflake>) -> Self {
            Self {
                pack_id: pack_id.into(),
            }
        }
    }

    impl Request for GetStickerPack {
        const OPERATION_ID: &'static str = "get_sticker_pack";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/sticker-packs/{pack_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::StickerPackResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/sticker-packs/{}", self.pack_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/thread-members/{user_id}` — get_thread_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetThreadMember {
        pub channel_id: Snowflake,
        pub user_id: Snowflake,
        pub with_member: Option<bool>,
    }

    impl GetThreadMember {
        /// Construct a new `GetThreadMember` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                user_id: user_id.into(),
                with_member: None,
            }
        }
        pub fn with_member(mut self, value: bool) -> Self {
            self.with_member = Some(value);
            self
        }
    }

    impl Request for GetThreadMember {
        const OPERATION_ID: &'static str = "get_thread_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/thread-members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ThreadMemberResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/thread-members/{}",
                self.channel_id, self.user_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.with_member {
                query.push((Cow::Borrowed("with_member"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/users/{user_id}` — get_user
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetUser {
        pub user_id: Snowflake,
    }

    impl GetUser {
        /// Construct a new `GetUser` request.
        #[must_use]
        pub fn new(user_id: impl Into<Snowflake>) -> Self {
            Self {
                user_id: user_id.into(),
            }
        }
    }

    impl Request for GetUser {
        const OPERATION_ID: &'static str = "get_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/users/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::UserResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/users/{}", self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/voice-states/{user_id}` — get_voice_state
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetVoiceState {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
    }

    impl GetVoiceState {
        /// Construct a new `GetVoiceState` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
            }
        }
    }

    impl Request for GetVoiceState {
        const OPERATION_ID: &'static str = "get_voice_state";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/voice-states/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::VoiceStateResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/voice-states/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/webhooks/{webhook_id}` — get_webhook
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetWebhook {
        pub webhook_id: Snowflake,
    }

    impl GetWebhook {
        /// Construct a new `GetWebhook` request.
        #[must_use]
        pub fn new(webhook_id: impl Into<Snowflake>) -> Self {
            Self {
                webhook_id: webhook_id.into(),
            }
        }
    }

    impl Request for GetWebhook {
        const OPERATION_ID: &'static str = "get_webhook";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseWebhooksItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/webhooks/{}", self.webhook_id);
            let query = Vec::new();
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: None,
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/webhooks/{webhook_id}/{webhook_token}` — get_webhook_by_token
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetWebhookByToken {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
    }

    impl GetWebhookByToken {
        /// Construct a new `GetWebhookByToken` request.
        #[must_use]
        pub fn new(webhook_id: impl Into<Snowflake>, webhook_token: impl Into<String>) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
            }
        }
    }

    impl Request for GetWebhookByToken {
        const OPERATION_ID: &'static str = "get_webhook_by_token";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}/{webhook_token}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseWebhooksItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let query = Vec::new();
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/webhooks/{webhook_id}/{webhook_token}/messages/{message_id}` — get_webhook_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct GetWebhookMessage {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub message_id: Snowflake,
        pub thread_id: Option<Snowflake>,
    }

    impl GetWebhookMessage {
        /// Construct a new `GetWebhookMessage` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            message_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                message_id: message_id.into(),
                thread_id: None,
            }
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
    }

    impl Request for GetWebhookMessage {
        const OPERATION_ID: &'static str = "get_webhook_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/webhooks/{webhook_id}/{webhook_token}/messages/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/messages/{}",
                self.webhook_id,
                encode_path_segment(&self.webhook_token),
                self.message_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/roles/member-counts` — guild_role_member_counts
    #[derive(Clone, Debug, PartialEq)]
    pub struct GuildRoleMemberCounts {
        pub guild_id: Snowflake,
    }

    impl GuildRoleMemberCounts {
        /// Construct a new `GuildRoleMemberCounts` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for GuildRoleMemberCounts {
        const OPERATION_ID: &'static str = "guild_role_member_counts";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/roles/member-counts";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<BTreeMap<String, i64>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/roles/member-counts", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/messages/search` — guild_search
    #[derive(Clone, Debug, PartialEq)]
    pub struct GuildSearch {
        pub guild_id: Snowflake,
        pub sort_by: Option<models::SortingMode>,
        pub sort_order: Option<models::SortingOrder>,
        pub content: Option<String>,
        pub slop: Option<i64>,
        pub author_id: Option<Vec<Snowflake>>,
        pub author_type: Option<Vec<models::AuthorType>>,
        pub mentions: Option<Vec<Snowflake>>,
        pub mentions_role_id: Option<Vec<Snowflake>>,
        pub replied_to_user_id: Option<Vec<Snowflake>>,
        pub replied_to_message_id: Option<Vec<Snowflake>>,
        pub mention_everyone: Option<bool>,
        pub min_id: Option<Snowflake>,
        pub max_id: Option<Snowflake>,
        pub limit: Option<i64>,
        pub offset: Option<i64>,
        pub has: Option<Vec<models::HasOption>>,
        pub link_hostname: Option<Vec<String>>,
        pub embed_provider: Option<Vec<String>>,
        pub embed_type: Option<Vec<models::SearchableEmbedType>>,
        pub attachment_extension: Option<Vec<String>>,
        pub attachment_filename: Option<Vec<String>>,
        pub pinned: Option<bool>,
        pub include_nsfw: Option<bool>,
        pub channel_id: Option<Vec<Snowflake>>,
    }

    impl GuildSearch {
        /// Construct a new `GuildSearch` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                sort_by: None,
                sort_order: None,
                content: None,
                slop: None,
                author_id: None,
                author_type: None,
                mentions: None,
                mentions_role_id: None,
                replied_to_user_id: None,
                replied_to_message_id: None,
                mention_everyone: None,
                min_id: None,
                max_id: None,
                limit: None,
                offset: None,
                has: None,
                link_hostname: None,
                embed_provider: None,
                embed_type: None,
                attachment_extension: None,
                attachment_filename: None,
                pinned: None,
                include_nsfw: None,
                channel_id: None,
            }
        }
        pub fn sort_by(mut self, value: models::SortingMode) -> Self {
            self.sort_by = Some(value);
            self
        }
        pub fn sort_order(mut self, value: models::SortingOrder) -> Self {
            self.sort_order = Some(value);
            self
        }
        pub fn content(mut self, value: impl Into<String>) -> Self {
            self.content = Some(value.into());
            self
        }
        pub fn slop(mut self, value: i64) -> Self {
            self.slop = Some(value);
            self
        }
        pub fn author_id(mut self, value: Vec<Snowflake>) -> Self {
            self.author_id = Some(value);
            self
        }
        pub fn author_type(mut self, value: Vec<models::AuthorType>) -> Self {
            self.author_type = Some(value);
            self
        }
        pub fn mentions(mut self, value: Vec<Snowflake>) -> Self {
            self.mentions = Some(value);
            self
        }
        pub fn mentions_role_id(mut self, value: Vec<Snowflake>) -> Self {
            self.mentions_role_id = Some(value);
            self
        }
        pub fn replied_to_user_id(mut self, value: Vec<Snowflake>) -> Self {
            self.replied_to_user_id = Some(value);
            self
        }
        pub fn replied_to_message_id(mut self, value: Vec<Snowflake>) -> Self {
            self.replied_to_message_id = Some(value);
            self
        }
        pub fn mention_everyone(mut self, value: bool) -> Self {
            self.mention_everyone = Some(value);
            self
        }
        pub fn min_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.min_id = Some(value.into());
            self
        }
        pub fn max_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.max_id = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn offset(mut self, value: i64) -> Self {
            self.offset = Some(value);
            self
        }
        pub fn has(mut self, value: Vec<models::HasOption>) -> Self {
            self.has = Some(value);
            self
        }
        pub fn link_hostname(mut self, value: Vec<String>) -> Self {
            self.link_hostname = Some(value);
            self
        }
        pub fn embed_provider(mut self, value: Vec<String>) -> Self {
            self.embed_provider = Some(value);
            self
        }
        pub fn embed_type(mut self, value: Vec<models::SearchableEmbedType>) -> Self {
            self.embed_type = Some(value);
            self
        }
        pub fn attachment_extension(mut self, value: Vec<String>) -> Self {
            self.attachment_extension = Some(value);
            self
        }
        pub fn attachment_filename(mut self, value: Vec<String>) -> Self {
            self.attachment_filename = Some(value);
            self
        }
        pub fn pinned(mut self, value: bool) -> Self {
            self.pinned = Some(value);
            self
        }
        pub fn include_nsfw(mut self, value: bool) -> Self {
            self.include_nsfw = Some(value);
            self
        }
        pub fn channel_id(mut self, value: Vec<Snowflake>) -> Self {
            self.channel_id = Some(value);
            self
        }
    }

    impl Request for GuildSearch {
        const OPERATION_ID: &'static str = "guild_search";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/messages/search";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildSearchResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/messages/search", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.sort_by {
                query.push((Cow::Borrowed("sort_by"), format_query_value(value)));
            }
            if let Some(ref value) = self.sort_order {
                query.push((Cow::Borrowed("sort_order"), format_query_value(value)));
            }
            if let Some(ref value) = self.content {
                query.push((Cow::Borrowed("content"), format_query_value(value)));
            }
            if let Some(ref value) = self.slop {
                query.push((Cow::Borrowed("slop"), format_query_value(value)));
            }
            if let Some(ref items) = self.author_id {
                for item in items {
                    query.push((Cow::Borrowed("author_id"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.author_type {
                for item in items {
                    query.push((Cow::Borrowed("author_type"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.mentions {
                for item in items {
                    query.push((Cow::Borrowed("mentions"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.mentions_role_id {
                for item in items {
                    query.push((Cow::Borrowed("mentions_role_id"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.replied_to_user_id {
                for item in items {
                    query.push((
                        Cow::Borrowed("replied_to_user_id"),
                        format_query_value(item),
                    ));
                }
            }
            if let Some(ref items) = self.replied_to_message_id {
                for item in items {
                    query.push((
                        Cow::Borrowed("replied_to_message_id"),
                        format_query_value(item),
                    ));
                }
            }
            if let Some(ref value) = self.mention_everyone {
                query.push((Cow::Borrowed("mention_everyone"), format_query_value(value)));
            }
            if let Some(ref value) = self.min_id {
                query.push((Cow::Borrowed("min_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.max_id {
                query.push((Cow::Borrowed("max_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.offset {
                query.push((Cow::Borrowed("offset"), format_query_value(value)));
            }
            if let Some(ref items) = self.has {
                for item in items {
                    query.push((Cow::Borrowed("has"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.link_hostname {
                for item in items {
                    query.push((Cow::Borrowed("link_hostname"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.embed_provider {
                for item in items {
                    query.push((Cow::Borrowed("embed_provider"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.embed_type {
                for item in items {
                    query.push((Cow::Borrowed("embed_type"), format_query_value(item)));
                }
            }
            if let Some(ref items) = self.attachment_extension {
                for item in items {
                    query.push((
                        Cow::Borrowed("attachment_extension"),
                        format_query_value(item),
                    ));
                }
            }
            if let Some(ref items) = self.attachment_filename {
                for item in items {
                    query.push((
                        Cow::Borrowed("attachment_filename"),
                        format_query_value(item),
                    ));
                }
            }
            if let Some(ref value) = self.pinned {
                query.push((Cow::Borrowed("pinned"), format_query_value(value)));
            }
            if let Some(ref value) = self.include_nsfw {
                query.push((Cow::Borrowed("include_nsfw"), format_query_value(value)));
            }
            if let Some(ref items) = self.channel_id {
                for item in items {
                    query.push((Cow::Borrowed("channel_id"), format_query_value(item)));
                }
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/invites/{code}` — invite_resolve
    #[derive(Clone, Debug, PartialEq)]
    pub struct InviteResolve {
        pub code: String,
        pub with_counts: Option<bool>,
        pub guild_scheduled_event_id: Option<Snowflake>,
        pub target_channel_id: Option<Snowflake>,
        pub target_message_id: Option<Snowflake>,
    }

    impl InviteResolve {
        /// Construct a new `InviteResolve` request.
        #[must_use]
        pub fn new(code: impl Into<String>) -> Self {
            Self {
                code: code.into(),
                with_counts: None,
                guild_scheduled_event_id: None,
                target_channel_id: None,
                target_message_id: None,
            }
        }
        pub fn with_counts(mut self, value: bool) -> Self {
            self.with_counts = Some(value);
            self
        }
        pub fn guild_scheduled_event_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.guild_scheduled_event_id = Some(value.into());
            self
        }
        pub fn target_channel_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.target_channel_id = Some(value.into());
            self
        }
        pub fn target_message_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.target_message_id = Some(value.into());
            self
        }
    }

    impl Request for InviteResolve {
        const OPERATION_ID: &'static str = "invite_resolve";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ListChannelInvitesResponseItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/invites/{}", encode_path_segment(&self.code));
            let mut query = Vec::new();
            if let Some(ref value) = self.with_counts {
                query.push((Cow::Borrowed("with_counts"), format_query_value(value)));
            }
            if let Some(ref value) = self.guild_scheduled_event_id {
                query.push((
                    Cow::Borrowed("guild_scheduled_event_id"),
                    format_query_value(value),
                ));
            }
            if let Some(ref value) = self.target_channel_id {
                query.push((
                    Cow::Borrowed("target_channel_id"),
                    format_query_value(value),
                ));
            }
            if let Some(ref value) = self.target_message_id {
                query.push((
                    Cow::Borrowed("target_message_id"),
                    format_query_value(value),
                ));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `DELETE` `/invites/{code}` — invite_revoke
    #[derive(Clone, Debug, PartialEq)]
    pub struct InviteRevoke {
        pub code: String,
        pub audit_log_reason: Option<String>,
    }

    impl InviteRevoke {
        /// Construct a new `InviteRevoke` request.
        #[must_use]
        pub fn new(code: impl Into<String>) -> Self {
            Self {
                code: code.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for InviteRevoke {
        const OPERATION_ID: &'static str = "invite_revoke";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ListChannelInvitesResponseItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/invites/{}", encode_path_segment(&self.code));
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/channels/{channel_id}/thread-members/@me` — join_thread
    #[derive(Clone, Debug, PartialEq)]
    pub struct JoinThread {
        pub channel_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl JoinThread {
        /// Construct a new `JoinThread` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for JoinThread {
        const OPERATION_ID: &'static str = "join_thread";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/thread-members/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/thread-members/@me", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/users/@me/guilds/{guild_id}` — leave_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct LeaveGuild {
        pub guild_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl LeaveGuild {
        /// Construct a new `LeaveGuild` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for LeaveGuild {
        const OPERATION_ID: &'static str = "leave_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/users/@me/guilds/{guild_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/users/@me/guilds/{}", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/lobbies/{lobby_id}/members/@me` — leave_lobby
    #[derive(Clone, Debug, PartialEq)]
    pub struct LeaveLobby {
        pub lobby_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl LeaveLobby {
        /// Construct a new `LeaveLobby` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for LeaveLobby {
        const OPERATION_ID: &'static str = "leave_lobby";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/lobbies/{lobby_id}/members/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/lobbies/{}/members/@me", self.lobby_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/channels/{channel_id}/thread-members/@me` — leave_thread
    #[derive(Clone, Debug, PartialEq)]
    pub struct LeaveThread {
        pub channel_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl LeaveThread {
        /// Construct a new `LeaveThread` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for LeaveThread {
        const OPERATION_ID: &'static str = "leave_thread";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/thread-members/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/thread-members/@me", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/commands` — list_application_commands
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListApplicationCommands {
        pub application_id: Snowflake,
        pub with_localizations: Option<bool>,
    }

    impl ListApplicationCommands {
        /// Construct a new `ListApplicationCommands` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                with_localizations: None,
            }
        }
        pub fn with_localizations(mut self, value: bool) -> Self {
            self.with_localizations = Some(value);
            self
        }
    }

    impl Request for ListApplicationCommands {
        const OPERATION_ID: &'static str = "list_application_commands";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/commands";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ApplicationCommandResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/commands", self.application_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.with_localizations {
                query.push((
                    Cow::Borrowed("with_localizations"),
                    format_query_value(value),
                ));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/emojis` — list_application_emojis
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListApplicationEmojis {
        pub application_id: Snowflake,
    }

    impl ListApplicationEmojis {
        /// Construct a new `ListApplicationEmojis` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
            }
        }
    }

    impl Request for ListApplicationEmojis {
        const OPERATION_ID: &'static str = "list_application_emojis";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/emojis";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ListApplicationEmojisResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/emojis", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/auto-moderation/rules` — list_auto_moderation_rules
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListAutoModerationRules {
        pub guild_id: Snowflake,
    }

    impl ListAutoModerationRules {
        /// Construct a new `ListAutoModerationRules` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListAutoModerationRules {
        const OPERATION_ID: &'static str = "list_auto_moderation_rules";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/auto-moderation/rules";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<
            Option<Vec<Option<models::GuildAuditLogResponseAutoModerationRulesItemUnion>>>,
        >;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/auto-moderation/rules", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/invites` — list_channel_invites
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListChannelInvites {
        pub channel_id: Snowflake,
    }

    impl ListChannelInvites {
        /// Construct a new `ListChannelInvites` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
            }
        }
    }

    impl Request for ListChannelInvites {
        const OPERATION_ID: &'static str = "list_channel_invites";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/invites";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<Option<models::ListChannelInvitesResponseItemUnion>>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/invites", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/webhooks` — list_channel_webhooks
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListChannelWebhooks {
        pub channel_id: Snowflake,
    }

    impl ListChannelWebhooks {
        /// Construct a new `ListChannelWebhooks` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
            }
        }
    }

    impl Request for ListChannelWebhooks {
        const OPERATION_ID: &'static str = "list_channel_webhooks";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/webhooks";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::GuildAuditLogResponseWebhooksItemUnion>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/webhooks", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/guilds/{guild_id}/commands/permissions` — list_guild_application_command_permissions
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildApplicationCommandPermissions {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
    }

    impl ListGuildApplicationCommandPermissions {
        /// Construct a new `ListGuildApplicationCommandPermissions` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, guild_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildApplicationCommandPermissions {
        const OPERATION_ID: &'static str = "list_guild_application_command_permissions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands/permissions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::CommandPermissionsResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands/permissions",
                self.application_id, self.guild_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/applications/{application_id}/guilds/{guild_id}/commands` — list_guild_application_commands
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildApplicationCommands {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub with_localizations: Option<bool>,
    }

    impl ListGuildApplicationCommands {
        /// Construct a new `ListGuildApplicationCommands` request.
        #[must_use]
        pub fn new(application_id: impl Into<Snowflake>, guild_id: impl Into<Snowflake>) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                with_localizations: None,
            }
        }
        pub fn with_localizations(mut self, value: bool) -> Self {
            self.with_localizations = Some(value);
            self
        }
    }

    impl Request for ListGuildApplicationCommands {
        const OPERATION_ID: &'static str = "list_guild_application_commands";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ApplicationCommandResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands",
                self.application_id, self.guild_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.with_localizations {
                query.push((
                    Cow::Borrowed("with_localizations"),
                    format_query_value(value),
                ));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/audit-logs` — list_guild_audit_log_entries
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildAuditLogEntries {
        pub guild_id: Snowflake,
        pub user_id: Option<Snowflake>,
        pub target_id: Option<Snowflake>,
        pub action_type: Option<models::AuditLogActionTypes>,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
        pub limit: Option<i64>,
    }

    impl ListGuildAuditLogEntries {
        /// Construct a new `ListGuildAuditLogEntries` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: None,
                target_id: None,
                action_type: None,
                before: None,
                after: None,
                limit: None,
            }
        }
        pub fn user_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.user_id = Some(value.into());
            self
        }
        pub fn target_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.target_id = Some(value.into());
            self
        }
        pub fn action_type(mut self, value: models::AuditLogActionTypes) -> Self {
            self.action_type = Some(value);
            self
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for ListGuildAuditLogEntries {
        const OPERATION_ID: &'static str = "list_guild_audit_log_entries";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/audit-logs";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/audit-logs", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.user_id {
                query.push((Cow::Borrowed("user_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.target_id {
                query.push((Cow::Borrowed("target_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.action_type {
                query.push((Cow::Borrowed("action_type"), format_query_value(value)));
            }
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/bans` — list_guild_bans
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildBans {
        pub guild_id: Snowflake,
        pub limit: Option<i64>,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
    }

    impl ListGuildBans {
        /// Construct a new `ListGuildBans` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                limit: None,
                before: None,
                after: None,
            }
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
    }

    impl Request for ListGuildBans {
        const OPERATION_ID: &'static str = "list_guild_bans";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/bans";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::GuildBanResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/bans", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/channels` — list_guild_channels
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildChannels {
        pub guild_id: Snowflake,
    }

    impl ListGuildChannels {
        /// Construct a new `ListGuildChannels` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildChannels {
        const OPERATION_ID: &'static str = "list_guild_channels";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/channels";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ResolvedObjectsResponseChannelsValueUnion>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/channels", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/emojis` — list_guild_emojis
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildEmojis {
        pub guild_id: Snowflake,
    }

    impl ListGuildEmojis {
        /// Construct a new `ListGuildEmojis` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildEmojis {
        const OPERATION_ID: &'static str = "list_guild_emojis";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/emojis";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::EmojiResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/emojis", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/integrations` — list_guild_integrations
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildIntegrations {
        pub guild_id: Snowflake,
    }

    impl ListGuildIntegrations {
        /// Construct a new `ListGuildIntegrations` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildIntegrations {
        const OPERATION_ID: &'static str = "list_guild_integrations";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/integrations";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ListGuildIntegrationsResponseItemUnion>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/integrations", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/invites` — list_guild_invites
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildInvites {
        pub guild_id: Snowflake,
    }

    impl ListGuildInvites {
        /// Construct a new `ListGuildInvites` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildInvites {
        const OPERATION_ID: &'static str = "list_guild_invites";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/invites";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<Option<models::ListChannelInvitesResponseItemUnion>>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/invites", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/members` — list_guild_members
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildMembers {
        pub guild_id: Snowflake,
        pub limit: Option<i64>,
        pub after: Option<Snowflake>,
    }

    impl ListGuildMembers {
        /// Construct a new `ListGuildMembers` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                limit: None,
                after: None,
            }
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
    }

    impl Request for ListGuildMembers {
        const OPERATION_ID: &'static str = "list_guild_members";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::GuildMemberResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/members", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/roles` — list_guild_roles
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildRoles {
        pub guild_id: Snowflake,
    }

    impl ListGuildRoles {
        /// Construct a new `ListGuildRoles` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildRoles {
        const OPERATION_ID: &'static str = "list_guild_roles";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/roles";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::GuildRoleResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/roles", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/{guild_scheduled_event_exception_id}/users` — Get a list of users subscribed to a guild scheduled event exception
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildScheduledEventExceptionUsers {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub guild_scheduled_event_exception_id: Snowflake,
        pub with_member: Option<bool>,
        pub limit: Option<i64>,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
    }

    impl ListGuildScheduledEventExceptionUsers {
        /// Construct a new `ListGuildScheduledEventExceptionUsers` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
            guild_scheduled_event_exception_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                guild_scheduled_event_exception_id: guild_scheduled_event_exception_id.into(),
                with_member: None,
                limit: None,
                before: None,
                after: None,
            }
        }
        pub fn with_member(mut self, value: bool) -> Self {
            self.with_member = Some(value);
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
    }

    impl Request for ListGuildScheduledEventExceptionUsers {
        const OPERATION_ID: &'static str = "list_guild_scheduled_event_exception_users";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/{guild_scheduled_event_exception_id}/users";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ScheduledEventUserResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}/{}/users",
                self.guild_id,
                self.guild_scheduled_event_id,
                self.guild_scheduled_event_exception_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.with_member {
                query.push((Cow::Borrowed("with_member"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/users` — list_guild_scheduled_event_users
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildScheduledEventUsers {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub with_member: Option<bool>,
        pub limit: Option<i64>,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
    }

    impl ListGuildScheduledEventUsers {
        /// Construct a new `ListGuildScheduledEventUsers` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                with_member: None,
                limit: None,
                before: None,
                after: None,
            }
        }
        pub fn with_member(mut self, value: bool) -> Self {
            self.with_member = Some(value);
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
    }

    impl Request for ListGuildScheduledEventUsers {
        const OPERATION_ID: &'static str = "list_guild_scheduled_event_users";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/users";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ScheduledEventUserResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}/users",
                self.guild_id, self.guild_scheduled_event_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.with_member {
                query.push((Cow::Borrowed("with_member"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/scheduled-events` — list_guild_scheduled_events
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildScheduledEvents {
        pub guild_id: Snowflake,
        pub with_user_count: Option<bool>,
    }

    impl ListGuildScheduledEvents {
        /// Construct a new `ListGuildScheduledEvents` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                with_user_count: None,
            }
        }
        pub fn with_user_count(mut self, value: bool) -> Self {
            self.with_user_count = Some(value);
            self
        }
    }

    impl Request for ListGuildScheduledEvents {
        const OPERATION_ID: &'static str = "list_guild_scheduled_events";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/scheduled-events";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output =
            JsonOutput<Option<Vec<models::GuildAuditLogResponseGuildScheduledEventsItemUnion>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/scheduled-events", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.with_user_count {
                query.push((Cow::Borrowed("with_user_count"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/soundboard-sounds` — list_guild_soundboard_sounds
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildSoundboardSounds {
        pub guild_id: Snowflake,
    }

    impl ListGuildSoundboardSounds {
        /// Construct a new `ListGuildSoundboardSounds` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildSoundboardSounds {
        const OPERATION_ID: &'static str = "list_guild_soundboard_sounds";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/soundboard-sounds";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ListGuildSoundboardSoundsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/soundboard-sounds", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/stickers` — list_guild_stickers
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildStickers {
        pub guild_id: Snowflake,
    }

    impl ListGuildStickers {
        /// Construct a new `ListGuildStickers` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildStickers {
        const OPERATION_ID: &'static str = "list_guild_stickers";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/stickers";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::GuildStickerResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/stickers", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/templates` — list_guild_templates
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildTemplates {
        pub guild_id: Snowflake,
    }

    impl ListGuildTemplates {
        /// Construct a new `ListGuildTemplates` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildTemplates {
        const OPERATION_ID: &'static str = "list_guild_templates";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/templates";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::GuildTemplateResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/templates", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/regions` — list_guild_voice_regions
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListGuildVoiceRegions {
        pub guild_id: Snowflake,
    }

    impl ListGuildVoiceRegions {
        /// Construct a new `ListGuildVoiceRegions` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
            }
        }
    }

    impl Request for ListGuildVoiceRegions {
        const OPERATION_ID: &'static str = "list_guild_voice_regions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/regions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::VoiceRegionResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/regions", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}` — list_message_reactions_by_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListMessageReactionsByEmoji {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub emoji_name: String,
        pub after: Option<Snowflake>,
        pub limit: Option<i64>,
        pub r#type: Option<models::ReactionTypes>,
    }

    impl ListMessageReactionsByEmoji {
        /// Construct a new `ListMessageReactionsByEmoji` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            emoji_name: impl Into<String>,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                emoji_name: emoji_name.into(),
                after: None,
                limit: None,
                r#type: None,
            }
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn r#type(mut self, value: models::ReactionTypes) -> Self {
            self.r#type = Some(value);
            self
        }
    }

    impl Request for ListMessageReactionsByEmoji {
        const OPERATION_ID: &'static str = "list_message_reactions_by_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/messages/{message_id}/reactions/{emoji_name}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::UserResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/messages/{}/reactions/{}",
                self.channel_id,
                self.message_id,
                encode_path_segment(&self.emoji_name)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.r#type {
                query.push((Cow::Borrowed("type"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/messages` — list_messages
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListMessages {
        pub channel_id: Snowflake,
        pub around: Option<Snowflake>,
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
        pub limit: Option<i64>,
    }

    impl ListMessages {
        /// Construct a new `ListMessages` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                around: None,
                before: None,
                after: None,
                limit: None,
            }
        }
        pub fn around(mut self, value: impl Into<Snowflake>) -> Self {
            self.around = Some(value.into());
            self
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for ListMessages {
        const OPERATION_ID: &'static str = "list_messages";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::MessageResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/messages", self.channel_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.around {
                query.push((Cow::Borrowed("around"), format_query_value(value)));
            }
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/users/@me/connections` — list_my_connections
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListMyConnections {}

    impl ListMyConnections {
        /// Construct a new `ListMyConnections` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for ListMyConnections {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for ListMyConnections {
        const OPERATION_ID: &'static str = "list_my_connections";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/users/@me/connections";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::ConnectedAccountResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/users/@me/connections");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/users/@me/guilds` — list_my_guilds
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListMyGuilds {
        pub before: Option<Snowflake>,
        pub after: Option<Snowflake>,
        pub limit: Option<i64>,
        pub shard: Option<i64>,
        pub with_counts: Option<bool>,
    }

    impl ListMyGuilds {
        /// Construct a new `ListMyGuilds` request.
        #[must_use]
        pub fn new() -> Self {
            Self {
                before: None,
                after: None,
                limit: None,
                shard: None,
                with_counts: None,
            }
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn shard(mut self, value: i64) -> Self {
            self.shard = Some(value);
            self
        }
        pub fn with_counts(mut self, value: bool) -> Self {
            self.with_counts = Some(value);
            self
        }
    }

    impl Default for ListMyGuilds {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for ListMyGuilds {
        const OPERATION_ID: &'static str = "list_my_guilds";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/users/@me/guilds";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::MyGuildResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/users/@me/guilds");
            let mut query = Vec::new();
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.shard {
                query.push((Cow::Borrowed("shard"), format_query_value(value)));
            }
            if let Some(ref value) = self.with_counts {
                query.push((Cow::Borrowed("with_counts"), format_query_value(value)));
            }
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/users/@me/threads/archived/private` — list_my_private_archived_threads
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListMyPrivateArchivedThreads {
        pub channel_id: Snowflake,
        pub before: Option<Snowflake>,
        pub limit: Option<i64>,
    }

    impl ListMyPrivateArchivedThreads {
        /// Construct a new `ListMyPrivateArchivedThreads` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                before: None,
                limit: None,
            }
        }
        pub fn before(mut self, value: impl Into<Snowflake>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for ListMyPrivateArchivedThreads {
        const OPERATION_ID: &'static str = "list_my_private_archived_threads";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str =
            "/channels/{channel_id}/users/@me/threads/archived/private";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ThreadsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/users/@me/threads/archived/private",
                self.channel_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/messages/pins` — list_pins
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListPins {
        pub channel_id: Snowflake,
        pub before: Option<String>,
        pub limit: Option<i64>,
    }

    impl ListPins {
        /// Construct a new `ListPins` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                before: None,
                limit: None,
            }
        }
        pub fn before(mut self, value: impl Into<String>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for ListPins {
        const OPERATION_ID: &'static str = "list_pins";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/pins";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PinnedMessagesResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/messages/pins", self.channel_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/threads/archived/private` — list_private_archived_threads
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListPrivateArchivedThreads {
        pub channel_id: Snowflake,
        pub before: Option<String>,
        pub limit: Option<i64>,
    }

    impl ListPrivateArchivedThreads {
        /// Construct a new `ListPrivateArchivedThreads` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                before: None,
                limit: None,
            }
        }
        pub fn before(mut self, value: impl Into<String>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for ListPrivateArchivedThreads {
        const OPERATION_ID: &'static str = "list_private_archived_threads";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/threads/archived/private";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ThreadsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/threads/archived/private", self.channel_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/threads/archived/public` — list_public_archived_threads
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListPublicArchivedThreads {
        pub channel_id: Snowflake,
        pub before: Option<String>,
        pub limit: Option<i64>,
    }

    impl ListPublicArchivedThreads {
        /// Construct a new `ListPublicArchivedThreads` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                before: None,
                limit: None,
            }
        }
        pub fn before(mut self, value: impl Into<String>) -> Self {
            self.before = Some(value.into());
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for ListPublicArchivedThreads {
        const OPERATION_ID: &'static str = "list_public_archived_threads";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/threads/archived/public";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ThreadsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/threads/archived/public", self.channel_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.before {
                query.push((Cow::Borrowed("before"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/sticker-packs` — list_sticker_packs
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListStickerPacks {}

    impl ListStickerPacks {
        /// Construct a new `ListStickerPacks` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for ListStickerPacks {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for ListStickerPacks {
        const OPERATION_ID: &'static str = "list_sticker_packs";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/sticker-packs";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::StickerPackCollectionResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/sticker-packs");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/thread-members` — list_thread_members
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListThreadMembers {
        pub channel_id: Snowflake,
        pub with_member: Option<bool>,
        pub limit: Option<i64>,
        pub after: Option<Snowflake>,
    }

    impl ListThreadMembers {
        /// Construct a new `ListThreadMembers` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                with_member: None,
                limit: None,
                after: None,
            }
        }
        pub fn with_member(mut self, value: bool) -> Self {
            self.with_member = Some(value);
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn after(mut self, value: impl Into<Snowflake>) -> Self {
            self.after = Some(value.into());
            self
        }
    }

    impl Request for ListThreadMembers {
        const OPERATION_ID: &'static str = "list_thread_members";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/thread-members";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::ThreadMemberResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/thread-members", self.channel_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.with_member {
                query.push((Cow::Borrowed("with_member"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.after {
                query.push((Cow::Borrowed("after"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `GET` `/voice/regions` — list_voice_regions
    #[derive(Clone, Debug, PartialEq)]
    pub struct ListVoiceRegions {}

    impl ListVoiceRegions {
        /// Construct a new `ListVoiceRegions` request.
        #[must_use]
        pub fn new() -> Self {
            Self {}
        }
    }

    impl Default for ListVoiceRegions {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Request for ListVoiceRegions {
        const OPERATION_ID: &'static str = "list_voice_regions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/voice/regions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Option<Vec<models::VoiceRegionResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/voice/regions");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// Request body for [`PartnerSdkToken`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct PartnerSdkTokenBody {
        pub client_id: Snowflake,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub client_secret: Option<String>,
        pub external_auth_token: String,
        pub external_auth_type: models::ApplicationIdentityProviderAuthType,
    }

    /// `POST` `/partner-sdk/token` — partner_sdk_token
    #[derive(Clone, Debug, PartialEq)]
    pub struct PartnerSdkToken {
        pub body: PartnerSdkTokenBody,
        pub audit_log_reason: Option<String>,
    }

    impl PartnerSdkToken {
        /// Construct a new `PartnerSdkToken` request.
        #[must_use]
        pub fn new(body: PartnerSdkTokenBody) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for PartnerSdkToken {
        const OPERATION_ID: &'static str = "partner_sdk_token";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/partner-sdk/token";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ProvisionalTokenResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/partner-sdk/token");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`PartnerSdkUnmergeProvisionalAccount`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct PartnerSdkUnmergeProvisionalAccountBody {
        pub client_id: Snowflake,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub client_secret: Option<String>,
        pub external_auth_token: String,
        pub external_auth_type: models::ApplicationIdentityProviderAuthType,
    }

    /// `POST` `/partner-sdk/provisional-accounts/unmerge` — partner_sdk_unmerge_provisional_account
    #[derive(Clone, Debug, PartialEq)]
    pub struct PartnerSdkUnmergeProvisionalAccount {
        pub body: PartnerSdkUnmergeProvisionalAccountBody,
        pub audit_log_reason: Option<String>,
    }

    impl PartnerSdkUnmergeProvisionalAccount {
        /// Construct a new `PartnerSdkUnmergeProvisionalAccount` request.
        #[must_use]
        pub fn new(body: PartnerSdkUnmergeProvisionalAccountBody) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for PartnerSdkUnmergeProvisionalAccount {
        const OPERATION_ID: &'static str = "partner_sdk_unmerge_provisional_account";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/partner-sdk/provisional-accounts/unmerge";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/partner-sdk/provisional-accounts/unmerge");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/polls/{message_id}/expire` — poll_expire
    #[derive(Clone, Debug, PartialEq)]
    pub struct PollExpire {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl PollExpire {
        /// Construct a new `PollExpire` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for PollExpire {
        const OPERATION_ID: &'static str = "poll_expire";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/polls/{message_id}/expire";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/polls/{}/expire",
                self.channel_id, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/prune` — preview_prune_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct PreviewPruneGuild {
        pub guild_id: Snowflake,
        pub days: Option<i64>,
        pub include_roles: Option<models::StringOrSnowflakeList>,
    }

    impl PreviewPruneGuild {
        /// Construct a new `PreviewPruneGuild` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>) -> Self {
            Self {
                guild_id: guild_id.into(),
                days: None,
                include_roles: None,
            }
        }
        pub fn days(mut self, value: i64) -> Self {
            self.days = Some(value);
            self
        }
        pub fn include_roles(mut self, value: models::StringOrSnowflakeList) -> Self {
            self.include_roles = Some(value);
            self
        }
    }

    impl Request for PreviewPruneGuild {
        const OPERATION_ID: &'static str = "preview_prune_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/prune";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildPruneResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/prune", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.days {
                query.push((Cow::Borrowed("days"), format_query_value(value)));
            }
            if let Some(ref value) = self.include_roles {
                query.push((Cow::Borrowed("include_roles"), format_query_value(value)));
            }
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `POST` `/guilds/{guild_id}/prune` — prune_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct PruneGuild {
        pub guild_id: Snowflake,
        pub body: models::PruneGuildRequest,
        pub audit_log_reason: Option<String>,
    }

    impl PruneGuild {
        /// Construct a new `PruneGuild` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: models::PruneGuildRequest) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for PruneGuild {
        const OPERATION_ID: &'static str = "prune_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/prune";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildPruneResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/prune", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/guilds/{guild_id}/onboarding` — put_guilds_onboarding
    #[derive(Clone, Debug, PartialEq)]
    pub struct PutGuildsOnboarding {
        pub guild_id: Snowflake,
        pub body: models::UpdateGuildOnboardingRequest,
        pub audit_log_reason: Option<String>,
    }

    impl PutGuildsOnboarding {
        /// Construct a new `PutGuildsOnboarding` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: models::UpdateGuildOnboardingRequest,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for PutGuildsOnboarding {
        const OPERATION_ID: &'static str = "put_guilds_onboarding";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/onboarding";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildOnboardingResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/onboarding", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/invites/{code}/target-users/{user_id}` — Remove a target user from an existing invite.
    #[derive(Clone, Debug, PartialEq)]
    pub struct RemoveInviteTargetUser {
        pub code: String,
        pub user_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl RemoveInviteTargetUser {
        /// Construct a new `RemoveInviteTargetUser` request.
        #[must_use]
        pub fn new(code: impl Into<String>, user_id: impl Into<Snowflake>) -> Self {
            Self {
                code: code.into(),
                user_id: user_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for RemoveInviteTargetUser {
        const OPERATION_ID: &'static str = "remove_invite_target_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}/target-users/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/invites/{}/target-users/{}",
                encode_path_segment(&self.code),
                self.user_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/guilds/{guild_id}/members/search` — search_guild_members
    #[derive(Clone, Debug, PartialEq)]
    pub struct SearchGuildMembers {
        pub guild_id: Snowflake,
        pub limit: Option<i64>,
        pub query: String,
    }

    impl SearchGuildMembers {
        /// Construct a new `SearchGuildMembers` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, query: impl Into<String>) -> Self {
            Self {
                guild_id: guild_id.into(),
                limit: None,
                query: query.into(),
            }
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
    }

    impl Request for SearchGuildMembers {
        const OPERATION_ID: &'static str = "search_guild_members";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/search";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<Vec<models::GuildMemberResponse>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/members/search", self.guild_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            query.push((Cow::Borrowed("query"), format_query_value(&self.query)));
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/send-soundboard-sound` — send_soundboard_sound
    #[derive(Clone, Debug, PartialEq)]
    pub struct SendSoundboardSound {
        pub channel_id: Snowflake,
        pub body: models::SoundboardSoundSendRequest,
        pub audit_log_reason: Option<String>,
    }

    impl SendSoundboardSound {
        /// Construct a new `SendSoundboardSound` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            body: models::SoundboardSoundSendRequest,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for SendSoundboardSound {
        const OPERATION_ID: &'static str = "send_soundboard_sound";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/send-soundboard-sound";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/send-soundboard-sound", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`SetChannelPermissionOverwrite`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct SetChannelPermissionOverwriteBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub allow: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub deny: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub r#type: Option<models::ChannelPermissionOverwrites>,
    }

    /// `PUT` `/channels/{channel_id}/permissions/{overwrite_id}` — set_channel_permission_overwrite
    #[derive(Clone, Debug, PartialEq)]
    pub struct SetChannelPermissionOverwrite {
        pub channel_id: Snowflake,
        pub overwrite_id: Snowflake,
        pub body: SetChannelPermissionOverwriteBody,
        pub audit_log_reason: Option<String>,
    }

    impl SetChannelPermissionOverwrite {
        /// Construct a new `SetChannelPermissionOverwrite` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            overwrite_id: impl Into<Snowflake>,
            body: SetChannelPermissionOverwriteBody,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                overwrite_id: overwrite_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for SetChannelPermissionOverwrite {
        const OPERATION_ID: &'static str = "set_channel_permission_overwrite";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/permissions/{overwrite_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/channels/{}/permissions/{}",
                self.channel_id, self.overwrite_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`SetGuildApplicationCommandPermissions`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct SetGuildApplicationCommandPermissionsBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub permissions: Option<Vec<models::ApplicationCommandPermission>>,
    }

    /// `PUT` `/applications/{application_id}/guilds/{guild_id}/commands/{command_id}/permissions` — set_guild_application_command_permissions
    #[derive(Clone, Debug, PartialEq)]
    pub struct SetGuildApplicationCommandPermissions {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub command_id: Snowflake,
        pub body: SetGuildApplicationCommandPermissionsBody,
        pub audit_log_reason: Option<String>,
    }

    impl SetGuildApplicationCommandPermissions {
        /// Construct a new `SetGuildApplicationCommandPermissions` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            guild_id: impl Into<Snowflake>,
            command_id: impl Into<Snowflake>,
            body: SetGuildApplicationCommandPermissionsBody,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                command_id: command_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for SetGuildApplicationCommandPermissions {
        const OPERATION_ID: &'static str = "set_guild_application_command_permissions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands/{command_id}/permissions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::CommandPermissionsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands/{}/permissions",
                self.application_id, self.guild_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/guilds/{guild_id}/templates/{code}` — sync_guild_template
    #[derive(Clone, Debug, PartialEq)]
    pub struct SyncGuildTemplate {
        pub guild_id: Snowflake,
        pub code: String,
        pub audit_log_reason: Option<String>,
    }

    impl SyncGuildTemplate {
        /// Construct a new `SyncGuildTemplate` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, code: impl Into<String>) -> Self {
            Self {
                guild_id: guild_id.into(),
                code: code.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for SyncGuildTemplate {
        const OPERATION_ID: &'static str = "sync_guild_template";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/templates/{code}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildTemplateResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/templates/{}",
                self.guild_id,
                encode_path_segment(&self.code)
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `GET` `/channels/{channel_id}/threads/search` — thread_search
    #[derive(Clone, Debug, PartialEq)]
    pub struct ThreadSearch {
        pub channel_id: Snowflake,
        pub name: Option<String>,
        pub slop: Option<i64>,
        pub min_id: Option<Snowflake>,
        pub max_id: Option<Snowflake>,
        pub tag: Option<models::StringOrSnowflakeList>,
        pub tag_setting: Option<models::ThreadSearchTagSetting>,
        pub archived: Option<bool>,
        pub sort_by: Option<models::ThreadSortingMode>,
        pub sort_order: Option<models::SortingOrder>,
        pub limit: Option<i64>,
        pub offset: Option<i64>,
    }

    impl ThreadSearch {
        /// Construct a new `ThreadSearch` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                name: None,
                slop: None,
                min_id: None,
                max_id: None,
                tag: None,
                tag_setting: None,
                archived: None,
                sort_by: None,
                sort_order: None,
                limit: None,
                offset: None,
            }
        }
        pub fn name(mut self, value: impl Into<String>) -> Self {
            self.name = Some(value.into());
            self
        }
        pub fn slop(mut self, value: i64) -> Self {
            self.slop = Some(value);
            self
        }
        pub fn min_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.min_id = Some(value.into());
            self
        }
        pub fn max_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.max_id = Some(value.into());
            self
        }
        pub fn tag(mut self, value: models::StringOrSnowflakeList) -> Self {
            self.tag = Some(value);
            self
        }
        pub fn tag_setting(mut self, value: models::ThreadSearchTagSetting) -> Self {
            self.tag_setting = Some(value);
            self
        }
        pub fn archived(mut self, value: bool) -> Self {
            self.archived = Some(value);
            self
        }
        pub fn sort_by(mut self, value: models::ThreadSortingMode) -> Self {
            self.sort_by = Some(value);
            self
        }
        pub fn sort_order(mut self, value: models::SortingOrder) -> Self {
            self.sort_order = Some(value);
            self
        }
        pub fn limit(mut self, value: i64) -> Self {
            self.limit = Some(value);
            self
        }
        pub fn offset(mut self, value: i64) -> Self {
            self.offset = Some(value);
            self
        }
    }

    impl Request for ThreadSearch {
        const OPERATION_ID: &'static str = "thread_search";
        const HTTP_METHOD: HttpMethod = HttpMethod::Get;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/threads/search";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ThreadSearchResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/threads/search", self.channel_id);
            let mut query = Vec::new();
            if let Some(ref value) = self.name {
                query.push((Cow::Borrowed("name"), format_query_value(value)));
            }
            if let Some(ref value) = self.slop {
                query.push((Cow::Borrowed("slop"), format_query_value(value)));
            }
            if let Some(ref value) = self.min_id {
                query.push((Cow::Borrowed("min_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.max_id {
                query.push((Cow::Borrowed("max_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.tag {
                query.push((Cow::Borrowed("tag"), format_query_value(value)));
            }
            if let Some(ref value) = self.tag_setting {
                query.push((Cow::Borrowed("tag_setting"), format_query_value(value)));
            }
            if let Some(ref value) = self.archived {
                query.push((Cow::Borrowed("archived"), format_query_value(value)));
            }
            if let Some(ref value) = self.sort_by {
                query.push((Cow::Borrowed("sort_by"), format_query_value(value)));
            }
            if let Some(ref value) = self.sort_order {
                query.push((Cow::Borrowed("sort_order"), format_query_value(value)));
            }
            if let Some(ref value) = self.limit {
                query.push((Cow::Borrowed("limit"), format_query_value(value)));
            }
            if let Some(ref value) = self.offset {
                query.push((Cow::Borrowed("offset"), format_query_value(value)));
            }
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: None,
                body,
            })
        }
    }

    /// `POST` `/channels/{channel_id}/typing` — trigger_typing_indicator
    #[derive(Clone, Debug, PartialEq)]
    pub struct TriggerTypingIndicator {
        pub channel_id: Snowflake,
        pub audit_log_reason: Option<String>,
    }

    impl TriggerTypingIndicator {
        /// Construct a new `TriggerTypingIndicator` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>) -> Self {
            Self {
                channel_id: channel_id.into(),
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for TriggerTypingIndicator {
        const OPERATION_ID: &'static str = "trigger_typing_indicator";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/typing";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::TypingIndicatorResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/typing", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Empty;
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `DELETE` `/guilds/{guild_id}/bans/{user_id}` — unban_user_from_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct UnbanUserFromGuild {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub body: models::UnbanUserFromGuildRequest,
        pub audit_log_reason: Option<String>,
    }

    impl UnbanUserFromGuild {
        /// Construct a new `UnbanUserFromGuild` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            body: models::UnbanUserFromGuildRequest,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UnbanUserFromGuild {
        const OPERATION_ID: &'static str = "unban_user_from_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Delete;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/bans/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/bans/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/applications/{application_id}` — update_application
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateApplication {
        pub application_id: Snowflake,
        pub body: models::ApplicationUpdateFormPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateApplication {
        /// Construct a new `UpdateApplication` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            body: models::ApplicationUpdateFormPartial,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateApplication {
        const OPERATION_ID: &'static str = "update_application";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PrivateApplicationResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/applications/{application_id}/commands/{command_id}` — update_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateApplicationCommand {
        pub application_id: Snowflake,
        pub command_id: Snowflake,
        pub body: models::ApplicationCommandPatchRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateApplicationCommand {
        /// Construct a new `UpdateApplicationCommand` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            command_id: impl Into<Snowflake>,
            body: models::ApplicationCommandPatchRequestPartial,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                command_id: command_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateApplicationCommand {
        const OPERATION_ID: &'static str = "update_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/commands/{command_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationCommandResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/commands/{}",
                self.application_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateApplicationEmoji`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateApplicationEmojiBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
    }

    /// `PATCH` `/applications/{application_id}/emojis/{emoji_id}` — update_application_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateApplicationEmoji {
        pub application_id: Snowflake,
        pub emoji_id: Snowflake,
        pub body: UpdateApplicationEmojiBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateApplicationEmoji {
        /// Construct a new `UpdateApplicationEmoji` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            emoji_id: impl Into<Snowflake>,
            body: UpdateApplicationEmojiBody,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                emoji_id: emoji_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateApplicationEmoji {
        const OPERATION_ID: &'static str = "update_application_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/emojis/{emoji_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EmojiResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/emojis/{}",
                self.application_id, self.emoji_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/applications/{application_id}/role-connections/metadata` — update_application_role_connections_metadata
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateApplicationRoleConnectionsMetadata {
        pub application_id: Snowflake,
        pub body: Vec<models::ApplicationRoleConnectionsMetadataItemRequest>,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateApplicationRoleConnectionsMetadata {
        /// Construct a new `UpdateApplicationRoleConnectionsMetadata` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            body: Vec<models::ApplicationRoleConnectionsMetadataItemRequest>,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateApplicationRoleConnectionsMetadata {
        const OPERATION_ID: &'static str = "update_application_role_connections_metadata";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/role-connections/metadata";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output =
            JsonOutput<Option<Vec<models::ApplicationRoleConnectionsMetadataItemResponse>>>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/role-connections/metadata",
                self.application_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/users/@me/applications/{application_id}/role-connection` — update_application_user_role_connection
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateApplicationUserRoleConnection {
        pub application_id: Snowflake,
        pub body: models::UpdateApplicationUserRoleConnectionRequest,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateApplicationUserRoleConnection {
        /// Construct a new `UpdateApplicationUserRoleConnection` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            body: models::UpdateApplicationUserRoleConnectionRequest,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateApplicationUserRoleConnection {
        const OPERATION_ID: &'static str = "update_application_user_role_connection";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str =
            "/users/@me/applications/{application_id}/role-connection";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::OAuth2;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationUserRoleConnectionResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/users/@me/applications/{}/role-connection",
                self.application_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/auto-moderation/rules/{rule_id}` — update_auto_moderation_rule
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateAutoModerationRule {
        pub guild_id: Snowflake,
        pub rule_id: Snowflake,
        pub body: models::UpdateAutoModerationRuleBodyUnion,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateAutoModerationRule {
        /// Construct a new `UpdateAutoModerationRule` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            rule_id: impl Into<Snowflake>,
            body: models::UpdateAutoModerationRuleBodyUnion,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                rule_id: rule_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateAutoModerationRule {
        const OPERATION_ID: &'static str = "update_auto_moderation_rule";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/auto-moderation/rules/{rule_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseAutoModerationRulesItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/auto-moderation/rules/{}",
                self.guild_id, self.rule_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/channels/{channel_id}` — update_channel
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateChannel {
        pub channel_id: Snowflake,
        pub body: models::UpdateChannelBodyUnion,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateChannel {
        /// Construct a new `UpdateChannel` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: models::UpdateChannelBodyUnion) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateChannel {
        const OPERATION_ID: &'static str = "update_channel";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ResolvedObjectsResponseChannelsValueUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}` — update_guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuild {
        pub guild_id: Snowflake,
        pub body: models::GuildPatchRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuild {
        /// Construct a new `UpdateGuild` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: models::GuildPatchRequestPartial) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuild {
        const OPERATION_ID: &'static str = "update_guild";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/applications/{application_id}/guilds/{guild_id}/commands/{command_id}` — update_guild_application_command
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildApplicationCommand {
        pub application_id: Snowflake,
        pub guild_id: Snowflake,
        pub command_id: Snowflake,
        pub body: models::ApplicationCommandPatchRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildApplicationCommand {
        /// Construct a new `UpdateGuildApplicationCommand` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            guild_id: impl Into<Snowflake>,
            command_id: impl Into<Snowflake>,
            body: models::ApplicationCommandPatchRequestPartial,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                guild_id: guild_id.into(),
                command_id: command_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildApplicationCommand {
        const OPERATION_ID: &'static str = "update_guild_application_command";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str =
            "/applications/{application_id}/guilds/{guild_id}/commands/{command_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ApplicationCommandResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/applications/{}/guilds/{}/commands/{}",
                self.application_id, self.guild_id, self.command_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateGuildEmoji`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateGuildEmojiBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub roles: Option<Vec<Option<Snowflake>>>,
    }

    /// `PATCH` `/guilds/{guild_id}/emojis/{emoji_id}` — update_guild_emoji
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildEmoji {
        pub guild_id: Snowflake,
        pub emoji_id: Snowflake,
        pub body: UpdateGuildEmojiBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildEmoji {
        /// Construct a new `UpdateGuildEmoji` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            emoji_id: impl Into<Snowflake>,
            body: UpdateGuildEmojiBody,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                emoji_id: emoji_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildEmoji {
        const OPERATION_ID: &'static str = "update_guild_emoji";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/emojis/{emoji_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::EmojiResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/emojis/{}", self.guild_id, self.emoji_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/guilds/{guild_id}/incident-actions` — Modifies the incident actions of the guild
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildIncidentActions {
        pub guild_id: Snowflake,
        pub body: models::GuildIncidentActionsRequest,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildIncidentActions {
        /// Construct a new `UpdateGuildIncidentActions` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: models::GuildIncidentActionsRequest,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildIncidentActions {
        const OPERATION_ID: &'static str = "update_guild_incident_actions";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/incident-actions";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildIncidentsDataResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/incident-actions", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateGuildMember`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateGuildMemberBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub channel_id: Option<Snowflake>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub communication_disabled_until: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub deaf: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub flags: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mute: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub nick: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub roles: Option<Vec<Option<Snowflake>>>,
    }

    /// `PATCH` `/guilds/{guild_id}/members/{user_id}` — update_guild_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildMember {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub body: UpdateGuildMemberBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildMember {
        /// Construct a new `UpdateGuildMember` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            body: UpdateGuildMemberBody,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildMember {
        const OPERATION_ID: &'static str = "update_guild_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = OptionalJsonOutput<models::GuildMemberResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/members/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/roles/{role_id}` — update_guild_role
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildRole {
        pub guild_id: Snowflake,
        pub role_id: Snowflake,
        pub body: models::UpdateRoleRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildRole {
        /// Construct a new `UpdateGuildRole` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            role_id: impl Into<Snowflake>,
            body: models::UpdateRoleRequestPartial,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                role_id: role_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildRole {
        const OPERATION_ID: &'static str = "update_guild_role";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/roles/{role_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildRoleResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/roles/{}", self.guild_id, self.role_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}` — update_guild_scheduled_event
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildScheduledEvent {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub body: models::UpdateGuildScheduledEventBodyUnion,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildScheduledEvent {
        /// Construct a new `UpdateGuildScheduledEvent` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
            body: models::UpdateGuildScheduledEventBodyUnion,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildScheduledEvent {
        const OPERATION_ID: &'static str = "update_guild_scheduled_event";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str =
            "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseGuildScheduledEventsItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}",
                self.guild_id, self.guild_scheduled_event_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/exceptions/{exception_id}` — Modify an exception to a recurring guild scheduled event
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildScheduledEventException {
        pub guild_id: Snowflake,
        pub guild_scheduled_event_id: Snowflake,
        pub exception_id: Snowflake,
        pub body: models::GuildScheduledEventExceptionPatchRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildScheduledEventException {
        /// Construct a new `UpdateGuildScheduledEventException` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            guild_scheduled_event_id: impl Into<Snowflake>,
            exception_id: impl Into<Snowflake>,
            body: models::GuildScheduledEventExceptionPatchRequestPartial,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                guild_scheduled_event_id: guild_scheduled_event_id.into(),
                exception_id: exception_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildScheduledEventException {
        const OPERATION_ID: &'static str = "update_guild_scheduled_event_exception";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/scheduled-events/{guild_scheduled_event_id}/exceptions/{exception_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildScheduledEventExceptionResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/scheduled-events/{}/exceptions/{}",
                self.guild_id, self.guild_scheduled_event_id, self.exception_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/soundboard-sounds/{sound_id}` — update_guild_soundboard_sound
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildSoundboardSound {
        pub guild_id: Snowflake,
        pub sound_id: Snowflake,
        pub body: models::SoundboardPatchRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildSoundboardSound {
        /// Construct a new `UpdateGuildSoundboardSound` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            sound_id: impl Into<Snowflake>,
            body: models::SoundboardPatchRequestPartial,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                sound_id: sound_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildSoundboardSound {
        const OPERATION_ID: &'static str = "update_guild_soundboard_sound";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/soundboard-sounds/{sound_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::SoundboardSoundResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/soundboard-sounds/{}",
                self.guild_id, self.sound_id
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateGuildSticker`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateGuildStickerBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub tags: Option<String>,
    }

    /// `PATCH` `/guilds/{guild_id}/stickers/{sticker_id}` — update_guild_sticker
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildSticker {
        pub guild_id: Snowflake,
        pub sticker_id: Snowflake,
        pub body: UpdateGuildStickerBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildSticker {
        /// Construct a new `UpdateGuildSticker` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            sticker_id: impl Into<Snowflake>,
            body: UpdateGuildStickerBody,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                sticker_id: sticker_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildSticker {
        const OPERATION_ID: &'static str = "update_guild_sticker";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/stickers/{sticker_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildStickerResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/stickers/{}", self.guild_id, self.sticker_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateGuildTemplate`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateGuildTemplateBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
    }

    /// `PATCH` `/guilds/{guild_id}/templates/{code}` — update_guild_template
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildTemplate {
        pub guild_id: Snowflake,
        pub code: String,
        pub body: UpdateGuildTemplateBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildTemplate {
        /// Construct a new `UpdateGuildTemplate` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            code: impl Into<String>,
            body: UpdateGuildTemplateBody,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                code: code.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildTemplate {
        const OPERATION_ID: &'static str = "update_guild_template";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/templates/{code}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildTemplateResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/guilds/{}/templates/{}",
                self.guild_id,
                encode_path_segment(&self.code)
            );
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/welcome-screen` — update_guild_welcome_screen
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildWelcomeScreen {
        pub guild_id: Snowflake,
        pub body: models::WelcomeScreenPatchRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildWelcomeScreen {
        /// Construct a new `UpdateGuildWelcomeScreen` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: models::WelcomeScreenPatchRequestPartial,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildWelcomeScreen {
        const OPERATION_ID: &'static str = "update_guild_welcome_screen";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/welcome-screen";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildWelcomeScreenResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/welcome-screen", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateGuildWidgetSettings`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateGuildWidgetSettingsBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub channel_id: Option<Snowflake>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub enabled: Option<bool>,
    }

    /// `PATCH` `/guilds/{guild_id}/widget` — update_guild_widget_settings
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateGuildWidgetSettings {
        pub guild_id: Snowflake,
        pub body: UpdateGuildWidgetSettingsBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateGuildWidgetSettings {
        /// Construct a new `UpdateGuildWidgetSettings` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: UpdateGuildWidgetSettingsBody) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateGuildWidgetSettings {
        const OPERATION_ID: &'static str = "update_guild_widget_settings";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/widget";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::WidgetSettingsResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/widget", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateInviteTargetUsers`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateInviteTargetUsersBody {
        pub target_users_file: String,
    }

    /// `PUT` `/invites/{code}/target-users` — Update the target users for an existing invite.
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateInviteTargetUsers {
        pub code: String,
        pub body: UpdateInviteTargetUsersBody,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateInviteTargetUsers {
        /// Construct a new `UpdateInviteTargetUsers` request.
        #[must_use]
        pub fn new(code: impl Into<String>, body: UpdateInviteTargetUsersBody) -> Self {
            Self {
                code: code.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateInviteTargetUsers {
        const OPERATION_ID: &'static str = "update_invite_target_users";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/invites/{code}/target-users";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/invites/{}/target-users", encode_path_segment(&self.code));
            let query = Vec::new();
            let major_param = MajorParam::None;
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/lobbies/{lobby_id}/messages/{message_id}/moderation-metadata` — Update the external moderation metadata for a lobby message.
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateLobbyMessageExternalModerationMetadata {
        pub lobby_id: Snowflake,
        pub message_id: Snowflake,
        pub body: Option<BTreeMap<String, Value>>,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateLobbyMessageExternalModerationMetadata {
        /// Construct a new `UpdateLobbyMessageExternalModerationMetadata` request.
        #[must_use]
        pub fn new(lobby_id: impl Into<Snowflake>, message_id: impl Into<Snowflake>) -> Self {
            Self {
                lobby_id: lobby_id.into(),
                message_id: message_id.into(),
                body: None,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn body(mut self, body: BTreeMap<String, Value>) -> Self {
            self.body = Some(body);
            self
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateLobbyMessageExternalModerationMetadata {
        const OPERATION_ID: &'static str = "update_lobby_message_external_moderation_metadata";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str =
            "/lobbies/{lobby_id}/messages/{message_id}/moderation-metadata";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/lobbies/{}/messages/{}/moderation-metadata",
                self.lobby_id, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let payload = match &self.body {
                Some(b) => Some(to_vec(b)?),
                None => None,
            };
            let body = if !self.files.is_empty() {
                RequestBody::Multipart {
                    payload_json: payload,
                    files: self.files,
                }
            } else if let Some(bytes) = payload {
                RequestBody::Json(bytes)
            } else {
                RequestBody::Empty
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/channels/{channel_id}/messages/{message_id}` — update_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateMessage {
        pub channel_id: Snowflake,
        pub message_id: Snowflake,
        pub body: models::MessageEditRequestPartial,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateMessage {
        /// Construct a new `UpdateMessage` request.
        #[must_use]
        pub fn new(
            channel_id: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
            body: models::MessageEditRequestPartial,
        ) -> Self {
            Self {
                channel_id: channel_id.into(),
                message_id: message_id.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateMessage {
        const OPERATION_ID: &'static str = "update_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/messages/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/messages/{}", self.channel_id, self.message_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/applications/@me` — update_my_application
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateMyApplication {
        pub body: models::ApplicationUpdateFormPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateMyApplication {
        /// Construct a new `UpdateMyApplication` request.
        #[must_use]
        pub fn new(body: models::ApplicationUpdateFormPartial) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateMyApplication {
        const OPERATION_ID: &'static str = "update_my_application";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/applications/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PrivateApplicationResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/applications/@me");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateMyGuildMember`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateMyGuildMemberBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub avatar: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub banner: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub bio: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub nick: Option<String>,
    }

    /// `PATCH` `/guilds/{guild_id}/members/@me` — update_my_guild_member
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateMyGuildMember {
        pub guild_id: Snowflake,
        pub body: UpdateMyGuildMemberBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateMyGuildMember {
        /// Construct a new `UpdateMyGuildMember` request.
        #[must_use]
        pub fn new(guild_id: impl Into<Snowflake>, body: UpdateMyGuildMemberBody) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateMyGuildMember {
        const OPERATION_ID: &'static str = "update_my_guild_member";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/members/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::PrivateGuildMemberResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/members/@me", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/users/@me` — update_my_user
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateMyUser {
        pub body: models::BotAccountPatchRequest,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateMyUser {
        /// Construct a new `UpdateMyUser` request.
        #[must_use]
        pub fn new(body: models::BotAccountPatchRequest) -> Self {
            Self {
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateMyUser {
        const OPERATION_ID: &'static str = "update_my_user";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/users/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::UserPIIResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = String::from("/users/@me");
            let query = Vec::new();
            let major_param = MajorParam::None;
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/webhooks/{webhook_id}/{webhook_token}/messages/@original` — update_original_webhook_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateOriginalWebhookMessage {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub thread_id: Option<Snowflake>,
        pub with_components: Option<bool>,
        pub body: models::IncomingWebhookUpdateRequestPartial,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateOriginalWebhookMessage {
        /// Construct a new `UpdateOriginalWebhookMessage` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            body: models::IncomingWebhookUpdateRequestPartial,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                thread_id: None,
                with_components: None,
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
        pub fn with_components(mut self, value: bool) -> Self {
            self.with_components = Some(value);
            self
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateOriginalWebhookMessage {
        const OPERATION_ID: &'static str = "update_original_webhook_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str =
            "/webhooks/{webhook_id}/{webhook_token}/messages/@original";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/messages/@original",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.with_components {
                query.push((Cow::Borrowed("with_components"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/voice-states/@me` — update_self_voice_state
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateSelfVoiceState {
        pub guild_id: Snowflake,
        pub body: models::UpdateSelfVoiceStateRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateSelfVoiceState {
        /// Construct a new `UpdateSelfVoiceState` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            body: models::UpdateSelfVoiceStateRequestPartial,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateSelfVoiceState {
        const OPERATION_ID: &'static str = "update_self_voice_state";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/voice-states/@me";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/voice-states/@me", self.guild_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateStageInstance`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateStageInstanceBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub privacy_level: Option<models::StageInstancesPrivacyLevels>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub topic: Option<String>,
    }

    /// `PATCH` `/stage-instances/{channel_id}` — update_stage_instance
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateStageInstance {
        pub channel_id: Snowflake,
        pub body: UpdateStageInstanceBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateStageInstance {
        /// Construct a new `UpdateStageInstance` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: UpdateStageInstanceBody) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateStageInstance {
        const OPERATION_ID: &'static str = "update_stage_instance";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/stage-instances/{channel_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::StageInstanceResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/stage-instances/{}", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PUT` `/partner-sdk/dms/{user_id_1}/{user_id_2}/messages/{message_id}/moderation-metadata` — Update the external moderation metadata for a user message (DM).
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateUserMessageExternalModerationMetadata {
        pub user_id_1: Snowflake,
        pub user_id_2: Snowflake,
        pub message_id: Snowflake,
        pub body: Option<BTreeMap<String, Value>>,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateUserMessageExternalModerationMetadata {
        /// Construct a new `UpdateUserMessageExternalModerationMetadata` request.
        #[must_use]
        pub fn new(
            user_id_1: impl Into<Snowflake>,
            user_id_2: impl Into<Snowflake>,
            message_id: impl Into<Snowflake>,
        ) -> Self {
            Self {
                user_id_1: user_id_1.into(),
                user_id_2: user_id_2.into(),
                message_id: message_id.into(),
                body: None,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn body(mut self, body: BTreeMap<String, Value>) -> Self {
            self.body = Some(body);
            self
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateUserMessageExternalModerationMetadata {
        const OPERATION_ID: &'static str = "update_user_message_external_moderation_metadata";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str =
            "/partner-sdk/dms/{user_id_1}/{user_id_2}/messages/{message_id}/moderation-metadata";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/partner-sdk/dms/{}/{}/messages/{}/moderation-metadata",
                self.user_id_1, self.user_id_2, self.message_id
            );
            let query = Vec::new();
            let major_param = MajorParam::None;
            let payload = match &self.body {
                Some(b) => Some(to_vec(b)?),
                None => None,
            };
            let body = if !self.files.is_empty() {
                RequestBody::Multipart {
                    payload_json: payload,
                    files: self.files,
                }
            } else if let Some(bytes) = payload {
                RequestBody::Json(bytes)
            } else {
                RequestBody::Empty
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateVoiceChannelStatus`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateVoiceChannelStatusBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub status: Option<String>,
    }

    /// `PUT` `/channels/{channel_id}/voice-status` — Set a voice channel's status.
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateVoiceChannelStatus {
        pub channel_id: Snowflake,
        pub body: UpdateVoiceChannelStatusBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateVoiceChannelStatus {
        /// Construct a new `UpdateVoiceChannelStatus` request.
        #[must_use]
        pub fn new(channel_id: impl Into<Snowflake>, body: UpdateVoiceChannelStatusBody) -> Self {
            Self {
                channel_id: channel_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateVoiceChannelStatus {
        const OPERATION_ID: &'static str = "update_voice_channel_status";
        const HTTP_METHOD: HttpMethod = HttpMethod::Put;
        const ROUTE_TEMPLATE: &'static str = "/channels/{channel_id}/voice-status";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::ChannelId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = true;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/channels/{}/voice-status", self.channel_id);
            let query = Vec::new();
            let major_param = MajorParam::Channel(self.channel_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/guilds/{guild_id}/voice-states/{user_id}` — update_voice_state
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateVoiceState {
        pub guild_id: Snowflake,
        pub user_id: Snowflake,
        pub body: models::UpdateVoiceStateRequestPartial,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateVoiceState {
        /// Construct a new `UpdateVoiceState` request.
        #[must_use]
        pub fn new(
            guild_id: impl Into<Snowflake>,
            user_id: impl Into<Snowflake>,
            body: models::UpdateVoiceStateRequestPartial,
        ) -> Self {
            Self {
                guild_id: guild_id.into(),
                user_id: user_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateVoiceState {
        const OPERATION_ID: &'static str = "update_voice_state";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/guilds/{guild_id}/voice-states/{user_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::GuildId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Empty;
        type Output = ();

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/guilds/{}/voice-states/{}", self.guild_id, self.user_id);
            let query = Vec::new();
            let major_param = MajorParam::Guild(self.guild_id);
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateWebhook`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateWebhookBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub avatar: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub channel_id: Option<Snowflake>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
    }

    /// `PATCH` `/webhooks/{webhook_id}` — update_webhook
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateWebhook {
        pub webhook_id: Snowflake,
        pub body: UpdateWebhookBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateWebhook {
        /// Construct a new `UpdateWebhook` request.
        #[must_use]
        pub fn new(webhook_id: impl Into<Snowflake>, body: UpdateWebhookBody) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateWebhook {
        const OPERATION_ID: &'static str = "update_webhook";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseWebhooksItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/webhooks/{}", self.webhook_id);
            let query = Vec::new();
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: None,
            };
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UpdateWebhookByToken`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UpdateWebhookByTokenBody {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub avatar: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub name: Option<String>,
    }

    /// `PATCH` `/webhooks/{webhook_id}/{webhook_token}` — update_webhook_by_token
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateWebhookByToken {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub body: UpdateWebhookByTokenBody,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateWebhookByToken {
        /// Construct a new `UpdateWebhookByToken` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            body: UpdateWebhookByTokenBody,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                body,
                audit_log_reason: None,
            }
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateWebhookByToken {
        const OPERATION_ID: &'static str = "update_webhook_by_token";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str = "/webhooks/{webhook_id}/{webhook_token}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::GuildAuditLogResponseWebhooksItemUnion>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}",
                self.webhook_id,
                encode_path_segment(&self.webhook_token)
            );
            let query = Vec::new();
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let body = RequestBody::Json(to_vec(&self.body)?);
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// `PATCH` `/webhooks/{webhook_id}/{webhook_token}/messages/{message_id}` — update_webhook_message
    #[derive(Clone, Debug, PartialEq)]
    pub struct UpdateWebhookMessage {
        pub webhook_id: Snowflake,
        pub webhook_token: String,
        pub message_id: Snowflake,
        pub thread_id: Option<Snowflake>,
        pub with_components: Option<bool>,
        pub body: models::IncomingWebhookUpdateRequestPartial,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl UpdateWebhookMessage {
        /// Construct a new `UpdateWebhookMessage` request.
        #[must_use]
        pub fn new(
            webhook_id: impl Into<Snowflake>,
            webhook_token: impl Into<String>,
            message_id: impl Into<Snowflake>,
            body: models::IncomingWebhookUpdateRequestPartial,
        ) -> Self {
            Self {
                webhook_id: webhook_id.into(),
                webhook_token: webhook_token.into(),
                message_id: message_id.into(),
                thread_id: None,
                with_components: None,
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn thread_id(mut self, value: impl Into<Snowflake>) -> Self {
            self.thread_id = Some(value.into());
            self
        }
        pub fn with_components(mut self, value: bool) -> Self {
            self.with_components = Some(value);
            self
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UpdateWebhookMessage {
        const OPERATION_ID: &'static str = "update_webhook_message";
        const HTTP_METHOD: HttpMethod = HttpMethod::Patch;
        const ROUTE_TEMPLATE: &'static str =
            "/webhooks/{webhook_id}/{webhook_token}/messages/{message_id}";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::WebhookId;
        const AUTH: AuthMode = AuthMode::Bot;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::MessageResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!(
                "/webhooks/{}/{}/messages/{}",
                self.webhook_id,
                encode_path_segment(&self.webhook_token),
                self.message_id
            );
            let mut query = Vec::new();
            if let Some(ref value) = self.thread_id {
                query.push((Cow::Borrowed("thread_id"), format_query_value(value)));
            }
            if let Some(ref value) = self.with_components {
                query.push((Cow::Borrowed("with_components"), format_query_value(value)));
            }
            let major_param = MajorParam::Webhook {
                id: self.webhook_id,
                token: Some(self.webhook_token.clone()),
            };
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    /// Request body for [`UploadApplicationAttachment`].
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct UploadApplicationAttachmentBody {
        pub file: String,
    }

    /// `POST` `/applications/{application_id}/attachment` — upload_application_attachment
    #[derive(Clone, Debug, PartialEq)]
    pub struct UploadApplicationAttachment {
        pub application_id: Snowflake,
        pub body: UploadApplicationAttachmentBody,
        pub files: Vec<DiscordFile>,
        pub audit_log_reason: Option<String>,
    }

    impl UploadApplicationAttachment {
        /// Construct a new `UploadApplicationAttachment` request.
        #[must_use]
        pub fn new(
            application_id: impl Into<Snowflake>,
            body: UploadApplicationAttachmentBody,
        ) -> Self {
            Self {
                application_id: application_id.into(),
                body,
                files: Vec::new(),
                audit_log_reason: None,
            }
        }
        pub fn file(mut self, file: DiscordFile) -> Self {
            self.files.push(file);
            self
        }
        pub fn files(mut self, files: Vec<DiscordFile>) -> Self {
            self.files = files;
            self
        }
        pub fn audit_log_reason(mut self, reason: impl Into<String>) -> Self {
            self.audit_log_reason = Some(reason.into());
            self
        }
    }

    impl Request for UploadApplicationAttachment {
        const OPERATION_ID: &'static str = "upload_application_attachment";
        const HTTP_METHOD: HttpMethod = HttpMethod::Post;
        const ROUTE_TEMPLATE: &'static str = "/applications/{application_id}/attachment";
        const MAJOR_PARAM_KIND: MajorParamKind = MajorParamKind::None;
        const AUTH: AuthMode = AuthMode::BotOrOAuth2;
        const IS_IDEMPOTENT: bool = false;
        const RESPONSE_KIND: ResponseKind = ResponseKind::Json;
        type Output = JsonOutput<models::ActivitiesAttachmentResponse>;

        fn prepare(self) -> Result<PreparedRequest, JsonError> {
            let path = format!("/applications/{}/attachment", self.application_id);
            let query = Vec::new();
            let major_param = MajorParam::None;
            let payload = to_vec(&self.body)?;
            let body = if self.files.is_empty() {
                RequestBody::Json(payload)
            } else {
                RequestBody::Multipart {
                    payload_json: Some(payload),
                    files: self.files,
                }
            };
            Ok(PreparedRequest {
                operation_id: Self::OPERATION_ID,
                method: Self::HTTP_METHOD,
                route_template: Cow::Borrowed(Self::ROUTE_TEMPLATE),
                path,
                query,
                major_param,
                auth: Self::AUTH,
                is_idempotent: Self::IS_IDEMPOTENT,
                audit_log_reason: self.audit_log_reason,
                body,
            })
        }
    }

    fn format_query_value<T: Serialize>(value: &T) -> String {
        match to_value(value) {
            Ok(Value::String(s)) => s,
            Ok(Value::Bool(b)) => {
                if b {
                    String::from("true")
                } else {
                    String::from("false")
                }
            }
            Ok(Value::Number(n)) => n.to_string(),
            Ok(other) => other.to_string(),
            Err(_) => String::new(),
        }
    }
}

use crate::Request as _;

/// All 250 generated operation IDs in sorted order.
pub const GENERATED_OPERATION_IDS: &[&str] = &[
    requests::ActionGuildJoinRequest::OPERATION_ID,
    requests::AddGroupDmUser::OPERATION_ID,
    requests::AddGuildMember::OPERATION_ID,
    requests::AddGuildMemberRole::OPERATION_ID,
    requests::AddInviteTargetUser::OPERATION_ID,
    requests::AddLobbyMember::OPERATION_ID,
    requests::AddMyMessageReaction::OPERATION_ID,
    requests::AddThreadMember::OPERATION_ID,
    requests::ApplicationsGetActivityInstance::OPERATION_ID,
    requests::BanUserFromGuild::OPERATION_ID,
    requests::BotPartnerSdkToken::OPERATION_ID,
    requests::BotPartnerSdkUnmergeProvisionalAccount::OPERATION_ID,
    requests::BulkAddInviteTargetUsers::OPERATION_ID,
    requests::BulkBanUsersFromGuild::OPERATION_ID,
    requests::BulkDeleteMessages::OPERATION_ID,
    requests::BulkRemoveInviteTargetUsers::OPERATION_ID,
    requests::BulkSetApplicationCommands::OPERATION_ID,
    requests::BulkSetGuildApplicationCommands::OPERATION_ID,
    requests::BulkUpdateGuildChannels::OPERATION_ID,
    requests::BulkUpdateGuildRoles::OPERATION_ID,
    requests::BulkUpdateLobbyMembers::OPERATION_ID,
    requests::ConsumeEntitlement::OPERATION_ID,
    requests::CountGuildScheduledEventUsers::OPERATION_ID,
    requests::CreateApplicationCommand::OPERATION_ID,
    requests::CreateApplicationEmoji::OPERATION_ID,
    requests::CreateAutoModerationRule::OPERATION_ID,
    requests::CreateChannelInvite::OPERATION_ID,
    requests::CreateDm::OPERATION_ID,
    requests::CreateEntitlement::OPERATION_ID,
    requests::CreateGuildApplicationCommand::OPERATION_ID,
    requests::CreateGuildChannel::OPERATION_ID,
    requests::CreateGuildEmoji::OPERATION_ID,
    requests::CreateGuildRole::OPERATION_ID,
    requests::CreateGuildScheduledEvent::OPERATION_ID,
    requests::CreateGuildScheduledEventException::OPERATION_ID,
    requests::CreateGuildSoundboardSound::OPERATION_ID,
    requests::CreateGuildSticker::OPERATION_ID,
    requests::CreateGuildTemplate::OPERATION_ID,
    requests::CreateInteractionResponse::OPERATION_ID,
    requests::CreateLinkedLobbyGuildInviteForSelf::OPERATION_ID,
    requests::CreateLinkedLobbyGuildInviteForUser::OPERATION_ID,
    requests::CreateLobby::OPERATION_ID,
    requests::CreateLobbyMessage::OPERATION_ID,
    requests::CreateMessage::OPERATION_ID,
    requests::CreateOrJoinLobby::OPERATION_ID,
    requests::CreatePin::OPERATION_ID,
    requests::CreateStageInstance::OPERATION_ID,
    requests::CreateThread::OPERATION_ID,
    requests::CreateThreadFromMessage::OPERATION_ID,
    requests::CreateWebhook::OPERATION_ID,
    requests::CrosspostMessage::OPERATION_ID,
    requests::DeleteAllMessageReactions::OPERATION_ID,
    requests::DeleteAllMessageReactionsByEmoji::OPERATION_ID,
    requests::DeleteApplicationCommand::OPERATION_ID,
    requests::DeleteApplicationEmoji::OPERATION_ID,
    requests::DeleteApplicationUserRoleConnection::OPERATION_ID,
    requests::DeleteAutoModerationRule::OPERATION_ID,
    requests::DeleteChannel::OPERATION_ID,
    requests::DeleteChannelPermissionOverwrite::OPERATION_ID,
    requests::DeleteEntitlement::OPERATION_ID,
    requests::DeleteGroupDmUser::OPERATION_ID,
    requests::DeleteGuildApplicationCommand::OPERATION_ID,
    requests::DeleteGuildEmoji::OPERATION_ID,
    requests::DeleteGuildIntegration::OPERATION_ID,
    requests::DeleteGuildMember::OPERATION_ID,
    requests::DeleteGuildMemberRole::OPERATION_ID,
    requests::DeleteGuildRole::OPERATION_ID,
    requests::DeleteGuildScheduledEvent::OPERATION_ID,
    requests::DeleteGuildScheduledEventException::OPERATION_ID,
    requests::DeleteGuildSoundboardSound::OPERATION_ID,
    requests::DeleteGuildSticker::OPERATION_ID,
    requests::DeleteGuildTemplate::OPERATION_ID,
    requests::DeleteLobby::OPERATION_ID,
    requests::DeleteLobbyMember::OPERATION_ID,
    requests::DeleteMessage::OPERATION_ID,
    requests::DeleteMyMessageReaction::OPERATION_ID,
    requests::DeleteOriginalWebhookMessage::OPERATION_ID,
    requests::DeletePin::OPERATION_ID,
    requests::DeleteStageInstance::OPERATION_ID,
    requests::DeleteThreadMember::OPERATION_ID,
    requests::DeleteUserMessageReaction::OPERATION_ID,
    requests::DeleteWebhook::OPERATION_ID,
    requests::DeleteWebhookByToken::OPERATION_ID,
    requests::DeleteWebhookMessage::OPERATION_ID,
    requests::DeprecatedCreatePin::OPERATION_ID,
    requests::DeprecatedDeletePin::OPERATION_ID,
    requests::DeprecatedListPins::OPERATION_ID,
    requests::EditLobby::OPERATION_ID,
    requests::EditLobbyChannelLink::OPERATION_ID,
    requests::ExecuteGithubCompatibleWebhook::OPERATION_ID,
    requests::ExecuteSlackCompatibleWebhook::OPERATION_ID,
    requests::ExecuteWebhook::OPERATION_ID,
    requests::FollowChannel::OPERATION_ID,
    requests::GetActiveGuildThreads::OPERATION_ID,
    requests::GetAnswerVoters::OPERATION_ID,
    requests::GetApplication::OPERATION_ID,
    requests::GetApplicationCommand::OPERATION_ID,
    requests::GetApplicationEmoji::OPERATION_ID,
    requests::GetApplicationRoleConnectionsMetadata::OPERATION_ID,
    requests::GetApplicationUserRoleConnection::OPERATION_ID,
    requests::GetAutoModerationRule::OPERATION_ID,
    requests::GetBotGateway::OPERATION_ID,
    requests::GetChannel::OPERATION_ID,
    requests::GetChannelMemberPermissions::OPERATION_ID,
    requests::GetChannelRolePermissions::OPERATION_ID,
    requests::GetCurrentUserApplicationEntitlements::OPERATION_ID,
    requests::GetEntitlement::OPERATION_ID,
    requests::GetEntitlements::OPERATION_ID,
    requests::GetGateway::OPERATION_ID,
    requests::GetGuild::OPERATION_ID,
    requests::GetGuildApplicationCommand::OPERATION_ID,
    requests::GetGuildApplicationCommandPermissions::OPERATION_ID,
    requests::GetGuildBan::OPERATION_ID,
    requests::GetGuildEmoji::OPERATION_ID,
    requests::GetGuildJoinRequests::OPERATION_ID,
    requests::GetGuildMember::OPERATION_ID,
    requests::GetGuildMemberPermissions::OPERATION_ID,
    requests::GetGuildNewMemberWelcome::OPERATION_ID,
    requests::GetGuildPreview::OPERATION_ID,
    requests::GetGuildRole::OPERATION_ID,
    requests::GetGuildRolePermissions::OPERATION_ID,
    requests::GetGuildScheduledEvent::OPERATION_ID,
    requests::GetGuildSoundboardSound::OPERATION_ID,
    requests::GetGuildSticker::OPERATION_ID,
    requests::GetGuildTemplate::OPERATION_ID,
    requests::GetGuildVanityUrl::OPERATION_ID,
    requests::GetGuildWebhooks::OPERATION_ID,
    requests::GetGuildWelcomeScreen::OPERATION_ID,
    requests::GetGuildWidget::OPERATION_ID,
    requests::GetGuildWidgetPng::OPERATION_ID,
    requests::GetGuildWidgetSettings::OPERATION_ID,
    requests::GetGuildsOnboarding::OPERATION_ID,
    requests::GetInviteTargetUsers::OPERATION_ID,
    requests::GetInviteTargetUsersJobStatus::OPERATION_ID,
    requests::GetLobby::OPERATION_ID,
    requests::GetLobbyMessages::OPERATION_ID,
    requests::GetMessage::OPERATION_ID,
    requests::GetMyApplication::OPERATION_ID,
    requests::GetMyGuildMember::OPERATION_ID,
    requests::GetMyOauth2Application::OPERATION_ID,
    requests::GetMyOauth2Authorization::OPERATION_ID,
    requests::GetMyUser::OPERATION_ID,
    requests::GetOpenidConnectUserinfo::OPERATION_ID,
    requests::GetOriginalWebhookMessage::OPERATION_ID,
    requests::GetPublicKeys::OPERATION_ID,
    requests::GetSelfVoiceState::OPERATION_ID,
    requests::GetSkuSubscription::OPERATION_ID,
    requests::GetSkuSubscriptions::OPERATION_ID,
    requests::GetSoundboardDefaultSounds::OPERATION_ID,
    requests::GetStageInstance::OPERATION_ID,
    requests::GetSticker::OPERATION_ID,
    requests::GetStickerPack::OPERATION_ID,
    requests::GetThreadMember::OPERATION_ID,
    requests::GetUser::OPERATION_ID,
    requests::GetVoiceState::OPERATION_ID,
    requests::GetWebhook::OPERATION_ID,
    requests::GetWebhookByToken::OPERATION_ID,
    requests::GetWebhookMessage::OPERATION_ID,
    requests::GuildRoleMemberCounts::OPERATION_ID,
    requests::GuildSearch::OPERATION_ID,
    requests::InviteResolve::OPERATION_ID,
    requests::InviteRevoke::OPERATION_ID,
    requests::JoinThread::OPERATION_ID,
    requests::LeaveGuild::OPERATION_ID,
    requests::LeaveLobby::OPERATION_ID,
    requests::LeaveThread::OPERATION_ID,
    requests::ListApplicationCommands::OPERATION_ID,
    requests::ListApplicationEmojis::OPERATION_ID,
    requests::ListAutoModerationRules::OPERATION_ID,
    requests::ListChannelInvites::OPERATION_ID,
    requests::ListChannelWebhooks::OPERATION_ID,
    requests::ListGuildApplicationCommandPermissions::OPERATION_ID,
    requests::ListGuildApplicationCommands::OPERATION_ID,
    requests::ListGuildAuditLogEntries::OPERATION_ID,
    requests::ListGuildBans::OPERATION_ID,
    requests::ListGuildChannels::OPERATION_ID,
    requests::ListGuildEmojis::OPERATION_ID,
    requests::ListGuildIntegrations::OPERATION_ID,
    requests::ListGuildInvites::OPERATION_ID,
    requests::ListGuildMembers::OPERATION_ID,
    requests::ListGuildRoles::OPERATION_ID,
    requests::ListGuildScheduledEventExceptionUsers::OPERATION_ID,
    requests::ListGuildScheduledEventUsers::OPERATION_ID,
    requests::ListGuildScheduledEvents::OPERATION_ID,
    requests::ListGuildSoundboardSounds::OPERATION_ID,
    requests::ListGuildStickers::OPERATION_ID,
    requests::ListGuildTemplates::OPERATION_ID,
    requests::ListGuildVoiceRegions::OPERATION_ID,
    requests::ListMessageReactionsByEmoji::OPERATION_ID,
    requests::ListMessages::OPERATION_ID,
    requests::ListMyConnections::OPERATION_ID,
    requests::ListMyGuilds::OPERATION_ID,
    requests::ListMyPrivateArchivedThreads::OPERATION_ID,
    requests::ListPins::OPERATION_ID,
    requests::ListPrivateArchivedThreads::OPERATION_ID,
    requests::ListPublicArchivedThreads::OPERATION_ID,
    requests::ListStickerPacks::OPERATION_ID,
    requests::ListThreadMembers::OPERATION_ID,
    requests::ListVoiceRegions::OPERATION_ID,
    requests::PartnerSdkToken::OPERATION_ID,
    requests::PartnerSdkUnmergeProvisionalAccount::OPERATION_ID,
    requests::PollExpire::OPERATION_ID,
    requests::PreviewPruneGuild::OPERATION_ID,
    requests::PruneGuild::OPERATION_ID,
    requests::PutGuildsOnboarding::OPERATION_ID,
    requests::RemoveInviteTargetUser::OPERATION_ID,
    requests::SearchGuildMembers::OPERATION_ID,
    requests::SendSoundboardSound::OPERATION_ID,
    requests::SetChannelPermissionOverwrite::OPERATION_ID,
    requests::SetGuildApplicationCommandPermissions::OPERATION_ID,
    requests::SyncGuildTemplate::OPERATION_ID,
    requests::ThreadSearch::OPERATION_ID,
    requests::TriggerTypingIndicator::OPERATION_ID,
    requests::UnbanUserFromGuild::OPERATION_ID,
    requests::UpdateApplication::OPERATION_ID,
    requests::UpdateApplicationCommand::OPERATION_ID,
    requests::UpdateApplicationEmoji::OPERATION_ID,
    requests::UpdateApplicationRoleConnectionsMetadata::OPERATION_ID,
    requests::UpdateApplicationUserRoleConnection::OPERATION_ID,
    requests::UpdateAutoModerationRule::OPERATION_ID,
    requests::UpdateChannel::OPERATION_ID,
    requests::UpdateGuild::OPERATION_ID,
    requests::UpdateGuildApplicationCommand::OPERATION_ID,
    requests::UpdateGuildEmoji::OPERATION_ID,
    requests::UpdateGuildIncidentActions::OPERATION_ID,
    requests::UpdateGuildMember::OPERATION_ID,
    requests::UpdateGuildRole::OPERATION_ID,
    requests::UpdateGuildScheduledEvent::OPERATION_ID,
    requests::UpdateGuildScheduledEventException::OPERATION_ID,
    requests::UpdateGuildSoundboardSound::OPERATION_ID,
    requests::UpdateGuildSticker::OPERATION_ID,
    requests::UpdateGuildTemplate::OPERATION_ID,
    requests::UpdateGuildWelcomeScreen::OPERATION_ID,
    requests::UpdateGuildWidgetSettings::OPERATION_ID,
    requests::UpdateInviteTargetUsers::OPERATION_ID,
    requests::UpdateLobbyMessageExternalModerationMetadata::OPERATION_ID,
    requests::UpdateMessage::OPERATION_ID,
    requests::UpdateMyApplication::OPERATION_ID,
    requests::UpdateMyGuildMember::OPERATION_ID,
    requests::UpdateMyUser::OPERATION_ID,
    requests::UpdateOriginalWebhookMessage::OPERATION_ID,
    requests::UpdateSelfVoiceState::OPERATION_ID,
    requests::UpdateStageInstance::OPERATION_ID,
    requests::UpdateUserMessageExternalModerationMetadata::OPERATION_ID,
    requests::UpdateVoiceChannelStatus::OPERATION_ID,
    requests::UpdateVoiceState::OPERATION_ID,
    requests::UpdateWebhook::OPERATION_ID,
    requests::UpdateWebhookByToken::OPERATION_ID,
    requests::UpdateWebhookMessage::OPERATION_ID,
    requests::UploadApplicationAttachment::OPERATION_ID,
];
