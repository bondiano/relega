//! Startup command-menu synchronization (`setMyCommands` / `deleteMyCommands`).

use relega_core::metadata::{
    CommandCatalog, CommandLocalizer, CommandMetaError, CommandSyncConfig, CommandSyncOp,
};
use relega_telegram_client::Execute;
use relega_telegram_client::requests::{DeleteMyCommands, SetMyCommands};
use thiserror::Error;

/// Failure returned when startup command publication fails before `on_start`.
#[derive(Debug, Error)]
pub enum CommandSyncError<E> {
    /// Command menu plan violated Telegram validation rules (invalid name, >256-char description, or >100 commands).
    #[error("invalid command menu plan: {0}")]
    InvalidPlan(#[from] CommandMetaError),
    /// Telegram `setMyCommands` or `deleteMyCommands` call returned an error.
    #[error("command menu sync failed: {0}")]
    Api(#[source] E),
    /// Telegram returned `ok: true, result: false` for a command sync call.
    #[error("Telegram rejected {method} (returned false)")]
    Rejected {
        /// Bot API method that returned `false`.
        method: &'static str,
    },
}

/// Publish a planned command catalog to Telegram across configured scopes and locales.
///
/// Validates the plan first and stops on the first error so startup fails before `on_start` runs.
pub async fn publish_commands<A, E>(
    api: &A,
    catalog: &CommandCatalog,
    config: &CommandSyncConfig,
    localizer: Option<&dyn CommandLocalizer>,
) -> Result<usize, CommandSyncError<E>>
where
    A: Execute<SetMyCommands, Error = E> + Execute<DeleteMyCommands, Error = E>,
{
    let ops = config.try_plan(catalog, localizer)?;
    let mut published = 0_usize;
    for op in ops {
        match op {
            CommandSyncOp::Set {
                commands,
                scope,
                language_code,
            } => {
                let mut req = SetMyCommands::new(commands);
                if let Some(scope) = scope {
                    req = req.scope(scope);
                }
                if let Some(lang) = language_code {
                    req = req.language_code(lang);
                }
                let ok = api.execute(req).await.map_err(CommandSyncError::Api)?;
                if !ok {
                    return Err(CommandSyncError::Rejected {
                        method: "setMyCommands",
                    });
                }
                published += 1;
            }
            CommandSyncOp::Delete {
                scope,
                language_code,
            } => {
                let mut req = DeleteMyCommands::new();
                if let Some(scope) = scope {
                    req = req.scope(scope);
                }
                if let Some(lang) = language_code {
                    req = req.language_code(lang);
                }
                let ok = api.execute(req).await.map_err(CommandSyncError::Api)?;
                if !ok {
                    return Err(CommandSyncError::Rejected {
                        method: "deleteMyCommands",
                    });
                }
                published += 1;
            }
        }
    }
    Ok(published)
}
