//! Proactive background live-dialog updater (`BgManager`) routing external/scheduled
//! mutations strictly through the target actor's FIFO mailbox.
//!
//! Because every background refresh, window switch, state patch, or close passes through
//! the actor's own serialized queue rather than mutating storage or calling HTTP APIs
//! out-of-band, background jobs can never race with user button taps and always advance
//! the `@<rev>` render fence monotonically.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Boxed `Send` future returned by [`BgMailboxTarget`].
pub type BgFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// How a background update should refresh the user's visible live dialog message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BgUpdateMode {
    /// Edit the tracked live dialog message in place (default).
    #[default]
    EditInPlace,
    /// Send a fresh message at the bottom of the chat and clean up the previous one.
    Resend,
}

/// One serialized proactive dialog operation delivered into an actor's FIFO mailbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum BgDialogOp {
    /// Re-run the active window's loader/renderer and refresh the live message.
    Refresh,
    /// Merge an RFC 7396 JSON patch into the active dialog state and re-render.
    PatchState {
        /// JSON merge patch applied to the serialized dialog state.
        patch: Value,
    },
    /// Transition the active dialog directly to `window_wire` and render it.
    SwitchWindow {
        /// Target window wire identifier.
        window_wire: String,
        /// Optional JSON merge patch applied before rendering the target window.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        patch: Option<Value>,
    },
    /// Close the active dialog cleanly, optionally sending a final notification text.
    Close {
        /// Optional final text emitted after closing the dialog.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        final_text: Option<String>,
    },
}

/// Complete proactive command queued into an actor mailbox by [`BgManager`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BgDialogCommand {
    /// Target actor/session key (e.g. Telegram `chat:user`, Discord `guild:ch:user`, or `OmniKey`).
    pub session_key: String,
    /// Optional expected dialog ID guard (`None` targets whichever dialog is currently open).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog_id: Option<String>,
    /// Operation to perform inside the actor's FIFO turn.
    pub op: BgDialogOp,
    /// Live message presentation strategy (`EditInPlace` vs `Resend`).
    pub mode: BgUpdateMode,
}

/// Outcome returned after the target actor finishes executing a [`BgDialogCommand`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BgDialogResult {
    /// Whether an active matching dialog was found and updated.
    pub applied: bool,
    /// Updated `@<rev>` render revision after the turn (when `applied == true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_revision: Option<u64>,
    /// Active window wire ID after the turn (`None` if closed or no active dialog).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_window: Option<String>,
}

/// Errors returned by [`BgManager`] operations.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum BgError {
    /// Target actor mailbox was full, closed, or unavailable.
    #[error("background dialog dispatch failed: {0}")]
    Dispatch(String),
    /// State patch or serialization failed inside the actor turn.
    #[error("background dialog state codec error: {0}")]
    Codec(String),
}

/// Object-safe FIFO mailbox bridge implemented by `Registry`, `OmniRuntime`, or test harnesses.
pub trait BgMailboxTarget: Send + Sync {
    /// Enqueue `cmd` into the target actor's FIFO mailbox and await completion of its turn.
    fn enqueue_bg_command(
        &self,
        cmd: BgDialogCommand,
    ) -> BgFuture<'_, Result<BgDialogResult, BgError>>;
}

/// Apply an RFC 7396 JSON merge patch recursively to `target`.
pub fn apply_json_merge_patch(target: &mut Value, patch: &Value) {
    if let Value::Object(patch_map) = patch {
        if !target.is_object() {
            *target = Value::Object(serde_json::Map::new());
        }
        if let Value::Object(target_map) = target {
            for (k, v) in patch_map {
                if v.is_null() {
                    target_map.remove(k);
                } else {
                    let entry = target_map.entry(k.clone()).or_insert(Value::Null);
                    apply_json_merge_patch(entry, v);
                }
            }
        }
    } else {
        *target = patch.clone();
    }
}

/// Proactive background dialog manager dispatching external updates strictly through
/// actor FIFO mailboxes (`EditInPlace` or `Resend`) with monotonic `@<rev>` advancement.
#[derive(Clone)]
pub struct BgManager<T = Arc<dyn BgMailboxTarget>> {
    target: T,
}

impl<T: BgMailboxTarget> BgManager<T> {
    /// Wrap a FIFO mailbox target in a [`BgManager`].
    #[must_use]
    pub const fn new(target: T) -> Self {
        Self { target }
    }

    /// Borrow the underlying mailbox target.
    #[must_use]
    pub const fn target(&self) -> &T {
        &self.target
    }

    /// Dispatch a raw [`BgDialogCommand`] through the target actor's FIFO mailbox.
    pub async fn send(&self, cmd: BgDialogCommand) -> Result<BgDialogResult, BgError> {
        self.target.enqueue_bg_command(cmd).await
    }

    /// Re-render the active dialog for `session_key` (optionally guarded by `dialog_id`).
    pub async fn refresh(
        &self,
        session_key: impl Into<String>,
        dialog_id: Option<&str>,
        mode: BgUpdateMode,
    ) -> Result<BgDialogResult, BgError> {
        self.send(BgDialogCommand {
            session_key: session_key.into(),
            dialog_id: dialog_id.map(str::to_owned),
            op: BgDialogOp::Refresh,
            mode,
        })
        .await
    }

    /// Merge `patch` into the active dialog state and re-render its live screen.
    pub async fn patch_state(
        &self,
        session_key: impl Into<String>,
        dialog_id: Option<&str>,
        patch: Value,
        mode: BgUpdateMode,
    ) -> Result<BgDialogResult, BgError> {
        self.send(BgDialogCommand {
            session_key: session_key.into(),
            dialog_id: dialog_id.map(str::to_owned),
            op: BgDialogOp::PatchState { patch },
            mode,
        })
        .await
    }

    /// Switch the active dialog to `window_wire` (optionally merging `patch`) and render it.
    pub async fn switch_window(
        &self,
        session_key: impl Into<String>,
        dialog_id: Option<&str>,
        window_wire: impl Into<String>,
        patch: Option<Value>,
        mode: BgUpdateMode,
    ) -> Result<BgDialogResult, BgError> {
        self.send(BgDialogCommand {
            session_key: session_key.into(),
            dialog_id: dialog_id.map(str::to_owned),
            op: BgDialogOp::SwitchWindow {
                window_wire: window_wire.into(),
                patch,
            },
            mode,
        })
        .await
    }

    /// Close the active dialog cleanly and optionally send `final_text`.
    pub async fn close(
        &self,
        session_key: impl Into<String>,
        dialog_id: Option<&str>,
        final_text: Option<String>,
        mode: BgUpdateMode,
    ) -> Result<BgDialogResult, BgError> {
        self.send(BgDialogCommand {
            session_key: session_key.into(),
            dialog_id: dialog_id.map(str::to_owned),
            op: BgDialogOp::Close { final_text },
            mode,
        })
        .await
    }
}

impl<T: BgMailboxTarget + 'static> BgManager<T> {
    /// Erase the concrete target type into a cloneable `BgManager<Arc<dyn BgMailboxTarget>>`.
    #[must_use]
    pub fn into_dyn(self) -> BgManager<Arc<dyn BgMailboxTarget>> {
        BgManager {
            target: Arc::new(self.target),
        }
    }
}

impl<T: BgMailboxTarget + ?Sized> BgMailboxTarget for Arc<T> {
    fn enqueue_bg_command(
        &self,
        cmd: BgDialogCommand,
    ) -> BgFuture<'_, Result<BgDialogResult, BgError>> {
        (**self).enqueue_bg_command(cmd)
    }
}

impl<T> fmt::Debug for BgManager<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BgManager").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use serde_json::json;

    use super::*;

    struct MockMailbox {
        rev: Mutex<u64>,
        state: Mutex<Value>,
        window: Mutex<Option<String>>,
    }

    impl BgMailboxTarget for MockMailbox {
        fn enqueue_bg_command(
            &self,
            cmd: BgDialogCommand,
        ) -> BgFuture<'_, Result<BgDialogResult, BgError>> {
            Box::pin(async move {
                let mut rev = self.rev.lock().expect("rev lock");
                let mut state = self.state.lock().expect("state lock");
                let mut win = self.window.lock().expect("win lock");
                match cmd.op {
                    BgDialogOp::Refresh => {
                        *rev += 1;
                    }
                    BgDialogOp::PatchState { patch } => {
                        apply_json_merge_patch(&mut state, &patch);
                        *rev += 1;
                    }
                    BgDialogOp::SwitchWindow { window_wire, patch } => {
                        if let Some(p) = patch {
                            apply_json_merge_patch(&mut state, &p);
                        }
                        *win = Some(window_wire);
                        *rev += 1;
                    }
                    BgDialogOp::Close { .. } => {
                        *win = None;
                        *rev += 1;
                    }
                }
                Ok(BgDialogResult {
                    applied: true,
                    new_revision: Some(*rev),
                    active_window: win.clone(),
                })
            })
        }
    }

    #[tokio::test]
    async fn bg_manager_routes_mutations_and_advances_revision() {
        let target = Arc::new(MockMailbox {
            rev: Mutex::new(1),
            state: Mutex::new(json!({ "status": "pending", "note": "old" })),
            window: Mutex::new(Some(String::from("confirm"))),
        });
        let bg = BgManager::new(target.clone());

        let r1 = bg
            .patch_state(
                "chat:1",
                Some("booking"),
                json!({ "status": "paid", "note": null }),
                BgUpdateMode::EditInPlace,
            )
            .await
            .expect("patch");
        assert!(r1.applied);
        assert_eq!(r1.new_revision, Some(2));
        assert_eq!(
            *target.state.lock().expect("st"),
            json!({ "status": "paid" })
        );

        let r2 = bg
            .switch_window(
                "chat:1",
                Some("booking"),
                "receipt",
                None,
                BgUpdateMode::Resend,
            )
            .await
            .expect("switch");
        assert_eq!(r2.new_revision, Some(3));
        assert_eq!(r2.active_window.as_deref(), Some("receipt"));

        let r3 = bg
            .close(
                "chat:1",
                Some("booking"),
                Some(String::from("Done")),
                BgUpdateMode::EditInPlace,
            )
            .await
            .expect("close");
        assert_eq!(r3.new_revision, Some(4));
        assert_eq!(r3.active_window, None);
    }
}
