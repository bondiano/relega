//! Discord Embedded App iframe launch context and `discordsays.com` origin verification.

use std::collections::BTreeMap;

use relega_discord_types::{ApplicationId, ChannelId, GuildId};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Client platform reported by Discord's Embedded App SDK launch query parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActivityPlatform {
    /// Discord desktop or web browser client.
    Desktop,
    /// Discord iOS or Android mobile client.
    Mobile,
}

/// Errors produced when parsing or verifying an Embedded App launch context.
#[derive(Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum ActivityContextError {
    /// Required iframe launch query parameter was missing.
    #[error("missing required Embedded App parameter `{0}`")]
    MissingParam(&'static str),
    /// A Snowflake ID parameter could not be parsed.
    #[error("invalid Snowflake `{field}`: `{value}`")]
    InvalidSnowflake {
        /// Parameter name.
        field: &'static str,
        /// Raw value.
        value: String,
    },
    /// Unknown `platform` parameter value.
    #[error("unknown Embedded App platform `{0}`")]
    InvalidPlatform(String),
    /// Request `Origin` header did not match `https://<application_id>.discordsays.com`.
    #[error("origin `{origin}` does not match expected `{expected}`")]
    OriginMismatch {
        /// Observed HTTP `Origin` header.
        origin: String,
        /// Expected Discord Activity proxy origin.
        expected: String,
    },
}

/// Typed launch context extracted from Discord's Embedded App SDK iframe query parameters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmbeddedAppContext {
    /// Unique iframe instance identifier from the Discord client.
    pub frame_id: String,
    /// Shared multiplayer Activity instance ID.
    pub instance_id: String,
    /// Client platform (`desktop` or `mobile`).
    pub platform: ActivityPlatform,
    /// Guild hosting the Activity, or `None` in DM / Group DM channels.
    pub guild_id: Option<GuildId>,
    /// Channel hosting the Activity, if present.
    pub channel_id: Option<ChannelId>,
    /// Optional custom launch argument passed via deep link / Activity invite.
    pub custom_id: Option<String>,
    /// Optional referring user ID from an Activity invite link.
    pub referrer_id: Option<String>,
}

impl EmbeddedAppContext {
    /// Parse an [`EmbeddedAppContext`] from URL query string parameters (`"frame_id=...&instance_id=..."`).
    pub fn from_query_str(query: &str) -> Result<Self, ActivityContextError> {
        let mut params = BTreeMap::<String, String>::new();
        for pair in query.trim_start_matches('?').split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            params.insert(percent_decode(k), percent_decode(v));
        }

        let frame_id = params
            .get("frame_id")
            .filter(|s| !s.is_empty())
            .cloned()
            .ok_or(ActivityContextError::MissingParam("frame_id"))?;
        let instance_id = params
            .get("instance_id")
            .filter(|s| !s.is_empty())
            .cloned()
            .ok_or(ActivityContextError::MissingParam("instance_id"))?;
        let platform = match params.get("platform").map_or("desktop", String::as_str) {
            "desktop" => ActivityPlatform::Desktop,
            "mobile" => ActivityPlatform::Mobile,
            other => return Err(ActivityContextError::InvalidPlatform(other.to_owned())),
        };
        let guild_id = parse_opt_u64(&params, "guild_id")?.map(GuildId::new);
        let channel_id = parse_opt_u64(&params, "channel_id")?.map(ChannelId::new);

        Ok(Self {
            frame_id,
            instance_id,
            platform,
            guild_id,
            channel_id,
            custom_id: params.get("custom_id").filter(|s| !s.is_empty()).cloned(),
            referrer_id: params.get("referrer_id").filter(|s| !s.is_empty()).cloned(),
        })
    }
}

/// Verify that an incoming backend HTTP request `Origin` matches Discord's official
/// Activity proxy origin `https://<application_id>.discordsays.com`.
pub fn verify_embedded_origin(
    application_id: ApplicationId,
    origin: &str,
) -> Result<(), ActivityContextError> {
    let expected = format!("https://{application_id}.discordsays.com");
    if origin.trim().eq_ignore_ascii_case(&expected) {
        Ok(())
    } else {
        Err(ActivityContextError::OriginMismatch {
            origin: origin.to_owned(),
            expected,
        })
    }
}

fn parse_opt_u64(
    params: &BTreeMap<String, String>,
    field: &'static str,
) -> Result<Option<u64>, ActivityContextError> {
    let Some(raw) = params.get(field).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let val = raw
        .parse::<u64>()
        .map_err(|_| ActivityContextError::InvalidSnowflake {
            field,
            value: raw.clone(),
        })?;
    Ok(Some(val))
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
