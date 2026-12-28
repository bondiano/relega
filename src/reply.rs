//! Turn-scoped Telegram callback answering helpers integrating [`relega_core::scope::TurnScope`]
//! with [`relega_client::reply`].
//!
//! Every helper claims the per-turn `answerCallbackQuery` slot in [`TurnScope`] before issuing
//! the API call, guaranteeing each callback query is answered at most once across handlers,
//! dialog windows, and automatic fallbacks.

use alloc::string::String;

use relega_client::Execute;
use relega_client::reply::{answer_alert, answer_quietly, answer_toast};
use relega_client::requests::AnswerCallbackQuery;
use relega_core::scope::TurnScope;

/// Answer `callback_query_id` with a toast notification, claiming the single per-turn answer slot
/// in `scope`.
///
/// Returns `Ok(false)` without issuing a duplicate API call if `callback_query_id` was already
/// claimed during this turn. If `answerCallbackQuery` fails or the future is dropped before
/// completing, the claim is released automatically so a retry or fallback can still answer.
pub async fn answer_toast_scoped<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let ok = answer_toast(api, callback_query_id, text).await?;
    claim.commit();
    Ok(ok)
}

/// Answer `callback_query_id` with a modal alert, claiming the single per-turn answer slot
/// in `scope`.
///
/// Returns `Ok(false)` without issuing a duplicate API call if `callback_query_id` was already
/// claimed during this turn. If `answerCallbackQuery` fails or the future is dropped before
/// completing, the claim is released automatically.
pub async fn answer_alert_scoped<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
    text: impl Into<String>,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let ok = answer_alert(api, callback_query_id, text).await?;
    claim.commit();
    Ok(ok)
}

/// Answer `callback_query_id` quietly, claiming the single per-turn answer slot in `scope`.
///
/// Returns `Ok(false)` without issuing a duplicate API call if `callback_query_id` was already
/// claimed during this turn. If `answerCallbackQuery` fails or the future is dropped before
/// completing, the claim is released automatically.
pub async fn answer_quietly_scoped<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let ok = answer_quietly(api, callback_query_id).await?;
    claim.commit();
    Ok(ok)
}

/// Answer `callback_query_id` quietly only if no manual toast, alert, or quiet answer already ran
/// during this turn (including inside dialog callbacks and nested subdialogs).
///
/// Returns `Ok(true)` if an automatic answer was sent, or `Ok(false)` if suppressed because
/// the query had already been claimed. If `answerCallbackQuery` fails or the future is dropped
/// before completing, the claim is released automatically.
pub async fn answer_callback_once<A>(
    api: &A,
    scope: &TurnScope,
    callback_query_id: &str,
) -> Result<bool, A::Error>
where
    A: Execute<AnswerCallbackQuery>,
{
    let Some(claim) = scope.try_claim_callback_answer_guard(callback_query_id) else {
        return Ok(false);
    };
    let _ = answer_quietly(api, callback_query_id).await?;
    claim.commit();
    Ok(true)
}
