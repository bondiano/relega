//! Telegram Business connection resolution and action helpers.
//!
//! Re-exports [`relega_core::business`] (`BusinessConnections`, `Business`,
//! `BusinessConnectionsPlugin`) and adds async client helpers backed by
//! `getBusinessConnection`, `readBusinessMessage`, and `deleteBusinessMessages`.

use alloc::vec::Vec;

pub use relega_core::business::{Business, BusinessConnections, BusinessConnectionsPlugin};
use relega_telegram_client::Execute;
use relega_telegram_client::requests::{
    DeleteBusinessMessages, GetBusinessConnection, ReadBusinessMessage,
};
use relega_telegram_types::model::Update;

/// Resolve the [`Business`] context for `update` using `cache` first, falling back to
/// `getBusinessConnection` on cache miss and populating `cache` on success.
///
/// Returns `Ok(None)` when `update` does not carry a `business_connection_id`.
pub async fn resolve<A>(
    cache: &BusinessConnections,
    api: &A,
    update: &Update,
) -> Result<Option<Business>, A::Error>
where
    A: Execute<GetBusinessConnection>,
{
    if let Some(conn) = update.business_connection.as_deref() {
        cache.upsert(conn.clone());
        return Ok(Some(Business::new(conn.clone())));
    }
    let Some(id) = Business::connection_id_of(update) else {
        return Ok(None);
    };
    if let Some(cached) = cache.get_business(id) {
        return Ok(Some(cached));
    }
    let fetched = api.execute(GetBusinessConnection::new(id)).await?;
    cache.upsert(fetched.clone());
    Ok(Some(Business::new(fetched)))
}

/// Mark `message_id` in `chat_id` as read on behalf of `business`.
pub async fn read_message<A>(
    api: &A,
    business: &Business,
    chat_id: i64,
    message_id: i64,
) -> Result<bool, A::Error>
where
    A: Execute<ReadBusinessMessage>,
{
    api.execute(ReadBusinessMessage::new(business.id(), chat_id, message_id))
        .await
}

/// Delete `message_ids` on behalf of `business`.
pub async fn delete_messages<A>(
    api: &A,
    business: &Business,
    message_ids: impl IntoIterator<Item = i64>,
) -> Result<bool, A::Error>
where
    A: Execute<DeleteBusinessMessages>,
{
    let ids: Vec<i64> = message_ids.into_iter().collect();
    api.execute(DeleteBusinessMessages::new(business.id(), ids))
        .await
}
