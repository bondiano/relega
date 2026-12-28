//! Telegram Business connection cache, typed rights checks, and passive cache plugin.
//!
//! Store [`BusinessConnections`] in your application dependencies (`Provides<BusinessConnections>`)
//! and install [`BusinessConnectionsPlugin`] early in your [`crate::bot::Bot`] plugin chain so
//! every `business_connection` update automatically keeps the cache up to date while passing
//! through to downstream handlers.

use std::collections::HashMap;
use std::fmt;
use std::future::ready;
use std::sync::{Arc, PoisonError, RwLock};

use relega_telegram_types::model::{BusinessBotRights, BusinessConnection, Update, User};
use relega_telegram_types::update_info::UpdateKind;

use crate::bot::{Change, Context, Plugin};
use crate::metadata::PluginMeta;

/// Thread-safe in-memory cache of Telegram [`BusinessConnection`] records keyed by `id`.
#[derive(Clone, Default)]
pub struct BusinessConnections {
    inner: Arc<RwLock<HashMap<String, BusinessConnection>>>,
}

impl fmt::Debug for BusinessConnections {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BusinessConnections")
            .field("len", &self.len())
            .finish()
    }
}

impl BusinessConnections {
    /// Create an empty business-connection cache.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert or replace a [`BusinessConnection`] by its `id`.
    pub fn upsert(&self, connection: BusinessConnection) {
        self.inner
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(connection.id.clone(), connection);
    }

    /// Look up a cached [`BusinessConnection`] by `id`.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<BusinessConnection> {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    /// Look up a cached [`Business`] wrapper for `id`.
    #[must_use]
    pub fn get_business(&self, id: &str) -> Option<Business> {
        self.get(id).map(Business::new)
    }

    /// Remove and return a cached [`BusinessConnection`] by `id`.
    pub fn remove(&self, id: &str) -> Option<BusinessConnection> {
        self.inner
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id)
    }

    /// Number of currently cached business connections.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Returns `true` if zero business connections are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// High-level helper wrapping a [`BusinessConnection`] for owner and [`BusinessBotRights`] checks.
#[derive(Clone, Debug, PartialEq)]
pub struct Business {
    connection: BusinessConnection,
}

impl Business {
    /// Wrap a [`BusinessConnection`].
    #[must_use]
    pub const fn new(connection: BusinessConnection) -> Self {
        Self { connection }
    }

    /// Business connection identifier (`business_connection_id`).
    #[must_use]
    pub fn id(&self) -> &str {
        &self.connection.id
    }

    /// Borrow the underlying [`BusinessConnection`].
    #[must_use]
    pub const fn connection(&self) -> &BusinessConnection {
        &self.connection
    }

    /// Consume into the underlying [`BusinessConnection`].
    #[must_use]
    pub fn into_inner(self) -> BusinessConnection {
        self.connection
    }

    /// Business account owner [`User`].
    #[must_use]
    pub const fn owner(&self) -> &User {
        &self.connection.user
    }

    /// Returns `true` if `user_id` is the business account owner.
    #[must_use]
    pub const fn is_owner(&self, user_id: i64) -> bool {
        self.connection.user.id == user_id
    }

    /// Returns `true` if this business connection is currently enabled.
    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.connection.is_enabled
    }

    /// Check whether this connection is enabled and grants the permission tested by `check`.
    #[must_use]
    pub fn can(&self, check: impl FnOnce(&BusinessBotRights) -> Option<bool>) -> bool {
        self.connection.is_enabled
            && self
                .connection
                .rights
                .as_deref()
                .and_then(check)
                .unwrap_or(false)
    }

    /// Whether the bot may reply in connected business chats.
    #[must_use]
    pub fn can_reply(&self) -> bool {
        self.can(|r| r.can_reply)
    }

    /// Whether the bot may mark incoming business messages as read.
    #[must_use]
    pub fn can_read_messages(&self) -> bool {
        self.can(|r| r.can_read_messages)
    }

    /// Whether the bot may delete messages it sent on behalf of the business account.
    #[must_use]
    pub fn can_delete_sent_messages(&self) -> bool {
        self.can(|r| r.can_delete_sent_messages)
    }

    /// Whether the bot may delete any private message in managed business chats.
    #[must_use]
    pub fn can_delete_all_messages(&self) -> bool {
        self.can(|r| r.can_delete_all_messages)
    }

    /// Extract the `business_connection_id` carried by `update`, if any.
    #[must_use]
    pub fn connection_id_of(update: &Update) -> Option<&str> {
        if let Some(conn) = update.business_connection.as_deref() {
            return Some(conn.id.as_str());
        }
        if let Some(msg) = update
            .business_message
            .as_deref()
            .or(update.edited_business_message.as_deref())
            .or(update.message.as_deref())
            .or(update.edited_message.as_deref())
            && let Some(id) = msg.business_connection_id.as_deref()
        {
            return Some(id);
        }
        if let Some(deleted) = update.deleted_business_messages.as_deref() {
            return Some(deleted.business_connection_id.as_str());
        }
        None
    }
}

/// Passive [`Plugin`] that updates a shared [`BusinessConnections`] cache on every incoming
/// `business_connection` update and always returns [`Change::Pass`] so downstream routes run.
#[derive(Clone, Debug)]
pub struct BusinessConnectionsPlugin {
    connections: BusinessConnections,
}

impl BusinessConnectionsPlugin {
    /// Create a plugin populating `connections`.
    #[must_use]
    pub const fn new(connections: BusinessConnections) -> Self {
        Self { connections }
    }
}

impl<S: Send + Sync, E: Send, D: Sync> Plugin<S, E, D, Update> for BusinessConnectionsPlugin {
    fn handle(&self, ctx: Context<'_, S, D, Update>) -> impl Future<Output = Result<Change<S>, E>> {
        if let Some(conn) = ctx.update.business_connection.as_deref() {
            self.connections.upsert(conn.clone());
        }
        ready(Ok(Change::Pass))
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::BusinessConnection)
    }
}
