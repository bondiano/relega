//! Ergonomic extension traits for Telegram [`User`], [`Chat`], and [`Message`] models.
//!
//! Works under `#![no_std]` with `alloc` when `feature = "telegram"` is enabled.

use alloc::format;
use alloc::string::{String, ToString};

use relega_telegram_types::model::{Chat, Message, User};

use crate::format::escape_html;

/// Convenience accessors on Telegram [`User`].
pub trait UserExt {
    /// Full display name (`"First Last"` when `last_name` is non-empty, otherwise `first_name`).
    fn full_name(&self) -> String;

    /// HTML inline mention `<a href="tg://user?id=...">...</a>` with escaped display name.
    fn mention_html(&self) -> String;
}

impl UserExt for User {
    fn full_name(&self) -> String {
        match self.last_name.as_deref() {
            Some(last) if !last.is_empty() => format!("{} {last}", self.first_name),
            _ => self.first_name.clone(),
        }
    }

    fn mention_html(&self) -> String {
        let label = escape_html(&self.full_name());
        format!(r#"<a href="tg://user?id={}">{label}</a>"#, self.id)
    }
}

/// Convenience accessors on Telegram [`Chat`].
pub trait ChatExt {
    /// Best human-readable display label for this chat:
    /// `title`, then `first_name [+ last_name]`, then `@username`, then numeric `id`.
    fn title_or_name(&self) -> String;

    /// Returns `true` for `"private"` chats.
    fn is_private(&self) -> bool;

    /// Returns `true` for legacy `"group"` chats.
    fn is_group(&self) -> bool;

    /// Returns `true` for `"supergroup"` chats.
    fn is_supergroup(&self) -> bool;

    /// Returns `true` for `"channel"` chats.
    fn is_channel(&self) -> bool;
}

impl ChatExt for Chat {
    fn title_or_name(&self) -> String {
        if let Some(title) = self.title.as_deref()
            && !title.is_empty()
        {
            return title.to_string();
        }
        if let Some(first) = self.first_name.as_deref()
            && !first.is_empty()
        {
            return match self.last_name.as_deref() {
                Some(last) if !last.is_empty() => format!("{first} {last}"),
                _ => first.to_string(),
            };
        }
        if let Some(username) = self.username.as_deref()
            && !username.is_empty()
        {
            return format!("@{username}");
        }
        self.id.to_string()
    }

    fn is_private(&self) -> bool {
        self.kind == "private"
    }

    fn is_group(&self) -> bool {
        self.kind == "group"
    }

    fn is_supergroup(&self) -> bool {
        self.kind == "supergroup"
    }

    fn is_channel(&self) -> bool {
        self.kind == "channel"
    }
}

/// Structured membership / community service event carried on a Telegram [`Message`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommunityEvent<'a> {
    /// A single user joined the group themselves (`new_chat_members == [from]`).
    ChatJoined {
        /// User who joined.
        member: &'a User,
    },
    /// One or more members were added to the chat.
    ChatAdded {
        /// Newly added users.
        members: &'a [User],
    },
    /// A user left or was removed from the chat (`left_chat_member`).
    ChatRemoved {
        /// Departed or removed user.
        member: &'a User,
    },
    /// The chat title was updated (`new_chat_title`).
    ChatTitleChanged(&'a str),
    /// A legacy group migrated into a supergroup (`migrate_to_chat_id`).
    GroupMigrated {
        /// Replacement supergroup `chat_id`.
        to_chat_id: i64,
    },
}

const SUPERGROUP_CHANNEL_PREFIX: i64 = 1_000_000_000_000;

/// Convenience helpers on Telegram [`Message`].
pub trait MessageExt {
    /// Build a deep link (`https://t.me/...`) pointing to this message when addressable.
    ///
    /// - Public chats (`chat.username`): `https://t.me/<username>/<message_id>` (or
    ///   `https://t.me/<username>/<thread_id>/<message_id>` for forum topic messages).
    /// - Private supergroups and channels (`chat.id < -1_000_000_000_000`):
    ///   `https://t.me/c/<internal_id>/<message_id>` (or `/c/<internal_id>/<thread_id>/<message_id>`).
    /// - Private 1:1 chats and legacy small groups return `None`.
    fn link(&self) -> Option<String>;

    /// Classify membership/community service messages (`new_chat_members`, `left_chat_member`,
    /// `new_chat_title`, `migrate_to_chat_id`).
    fn community_event(&self) -> Option<CommunityEvent<'_>>;
}

impl MessageExt for Message {
    fn link(&self) -> Option<String> {
        let topic = self
            .is_topic_message
            .filter(|&is_topic| is_topic)
            .and(self.message_thread_id);

        if let Some(username) = self.chat.username.as_deref()
            && !username.is_empty()
        {
            return Some(match topic {
                Some(thread_id) => {
                    format!("https://t.me/{username}/{thread_id}/{}", self.message_id)
                }
                None => format!("https://t.me/{username}/{}", self.message_id),
            });
        }

        if self.chat.id < -SUPERGROUP_CHANNEL_PREFIX {
            let internal = self
                .chat
                .id
                .checked_neg()
                .and_then(|abs| abs.checked_sub(SUPERGROUP_CHANNEL_PREFIX))?;
            if internal > 0 {
                return Some(match topic {
                    Some(thread_id) => {
                        format!("https://t.me/c/{internal}/{thread_id}/{}", self.message_id)
                    }
                    None => format!("https://t.me/c/{internal}/{}", self.message_id),
                });
            }
        }

        None
    }

    fn community_event(&self) -> Option<CommunityEvent<'_>> {
        if let Some(members) = self.new_chat_members.as_deref()
            && !members.is_empty()
        {
            if let [single] = members
                && self
                    .from
                    .as_deref()
                    .is_some_and(|sender| sender.id == single.id)
            {
                return Some(CommunityEvent::ChatJoined { member: single });
            }
            return Some(CommunityEvent::ChatAdded { members });
        }
        if let Some(member) = self.left_chat_member.as_deref() {
            return Some(CommunityEvent::ChatRemoved { member });
        }
        if let Some(title) = self.new_chat_title.as_deref() {
            return Some(CommunityEvent::ChatTitleChanged(title));
        }
        if let Some(to_chat_id) = self.migrate_to_chat_id {
            return Some(CommunityEvent::GroupMigrated { to_chat_id });
        }
        None
    }
}
