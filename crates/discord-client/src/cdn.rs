//! Typed Discord CDN URL builder (`https://cdn.discordapp.com/...`).

use alloc::format;
use alloc::string::String;

use relega_discord_types::{
    ApplicationId, EmojiId, GuildId, RoleId, ScheduledEventId, SoundId, StickerId, UserId,
};

/// Base URL of Discord's public asset CDN.
pub const CDN_BASE: &str = "https://cdn.discordapp.com";

/// Image file format supported by Discord CDN endpoints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    /// PNG (`.png`).
    Png,
    /// JPEG (`.jpg`).
    Jpeg,
    /// WebP (`.webp`).
    Webp,
    /// Animated GIF (`.gif`).
    Gif,
}

impl ImageFormat {
    /// Lowercase file extension without leading dot.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
            Self::Gif => "gif",
        }
    }

    /// Pick `Gif` automatically when a Discord asset hash starts with `"a_"`, otherwise `Webp`.
    #[must_use]
    pub fn preferred_for_hash(hash: &str) -> Self {
        if hash.starts_with("a_") {
            Self::Gif
        } else {
            Self::Webp
        }
    }
}

/// Optional power-of-two image dimension (`16..=4096`) appended as `?size=...`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageSize(u16);

impl ImageSize {
    /// Validate that `size` is a power of two in `16..=4096`.
    #[must_use]
    pub const fn try_new(size: u16) -> Option<Self> {
        if size >= 16 && size <= 4096 && size.is_power_of_two() {
            Some(Self(size))
        } else {
            None
        }
    }

    /// Return the pixel dimension.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }
}

fn with_size(url: String, size: Option<ImageSize>) -> String {
    match size {
        Some(s) => format!("{url}?size={}", s.get()),
        None => url,
    }
}

/// Build a user avatar CDN URL.
#[must_use]
pub fn user_avatar(
    user_id: UserId,
    hash: &str,
    format: ImageFormat,
    size: Option<ImageSize>,
) -> String {
    with_size(
        format!("{CDN_BASE}/avatars/{user_id}/{hash}.{}", format.extension()),
        size,
    )
}

/// Build a default avatar CDN URL for a user (`(user_id >> 22) % 6`).
#[must_use]
pub fn default_user_avatar(user_id: UserId) -> String {
    let idx = (user_id.get() >> 22) % 6;
    format!("{CDN_BASE}/embed/avatars/{idx}.png")
}

/// Build a guild icon CDN URL.
#[must_use]
pub fn guild_icon(
    guild_id: GuildId,
    hash: &str,
    format: ImageFormat,
    size: Option<ImageSize>,
) -> String {
    with_size(
        format!("{CDN_BASE}/icons/{guild_id}/{hash}.{}", format.extension()),
        size,
    )
}

/// Build a guild banner CDN URL.
#[must_use]
pub fn guild_banner(
    guild_id: GuildId,
    hash: &str,
    format: ImageFormat,
    size: Option<ImageSize>,
) -> String {
    with_size(
        format!(
            "{CDN_BASE}/banners/{guild_id}/{hash}.{}",
            format.extension()
        ),
        size,
    )
}

/// Build a custom emoji CDN URL.
#[must_use]
pub fn custom_emoji(emoji_id: EmojiId, format: ImageFormat, size: Option<ImageSize>) -> String {
    with_size(
        format!("{CDN_BASE}/emojis/{emoji_id}.{}", format.extension()),
        size,
    )
}

/// Build a role icon CDN URL.
#[must_use]
pub fn role_icon(
    role_id: RoleId,
    hash: &str,
    format: ImageFormat,
    size: Option<ImageSize>,
) -> String {
    with_size(
        format!(
            "{CDN_BASE}/role-icons/{role_id}/{hash}.{}",
            format.extension()
        ),
        size,
    )
}

/// Build an application icon CDN URL.
#[must_use]
pub fn application_icon(
    app_id: ApplicationId,
    hash: &str,
    format: ImageFormat,
    size: Option<ImageSize>,
) -> String {
    with_size(
        format!(
            "{CDN_BASE}/app-icons/{app_id}/{hash}.{}",
            format.extension()
        ),
        size,
    )
}

/// Build a sticker PNG/GIF CDN URL.
#[must_use]
pub fn sticker(sticker_id: StickerId, format: ImageFormat) -> String {
    format!("{CDN_BASE}/stickers/{sticker_id}.{}", format.extension())
}

/// Build a guild scheduled event cover CDN URL.
#[must_use]
pub fn scheduled_event_cover(
    event_id: ScheduledEventId,
    hash: &str,
    format: ImageFormat,
    size: Option<ImageSize>,
) -> String {
    with_size(
        format!(
            "{CDN_BASE}/guild-events/{event_id}/{hash}.{}",
            format.extension()
        ),
        size,
    )
}

/// Build a soundboard sound OGG CDN URL.
#[must_use]
pub fn soundboard_sound(sound_id: SoundId) -> String {
    format!("{CDN_BASE}/soundboard-sounds/{sound_id}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn builds_expected_cdn_urls() {
        assert_eq!(
            user_avatar(
                UserId::new(42),
                "a_deadbeef",
                ImageFormat::preferred_for_hash("a_deadbeef"),
                ImageSize::try_new(256),
            ),
            "https://cdn.discordapp.com/avatars/42/a_deadbeef.gif?size=256"
        );
        assert_eq!(ImageSize::try_new(100), None);
        assert_eq!(
            soundboard_sound(SoundId::new(99)),
            "https://cdn.discordapp.com/soundboard-sounds/99"
        );
    }
}
