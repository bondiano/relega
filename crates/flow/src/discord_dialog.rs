//! Persistent live-message Discord dialogs built on Components V2 and Modals V2.
//!
//! Provides:
//! - Revision-fenced [`DiscordDialogSession`] (`@<rev>` stale-button protection)
//! - [`DiscordDialogScreen`] rendering directly into Components V2 (`IS_COMPONENTS_V2`)
//!   with `ephemeral` / `public` visibility
//! - [`DiscordDialogTransition`] supporting in-place message updates, native Modals V2
//!   `ShowModal`, and dialog completion
//! - Persistent checkpointing to any `relega-storage::KeyValueStore`

use relega_discord_types::components::{MessageComponent, validate_v2_tree};
use relega_discord_types::models::ModalInteractionCallbackRequest;
use relega_discord_types::{MessageFlags, MessageId};
use relega_storage::{KeyValueStore, StorageError};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Serialized live-message Discord dialog session stored in a [`KeyValueStore`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscordDialogSession<Step, State> {
    /// Dialog identifier prefix (matches `discord_dialog!` `id`).
    pub dialog_id: String,
    /// Current active step.
    pub step: Step,
    /// User-defined serializable dialog state.
    pub state: State,
    /// Monotonic revision number embedded as `@<rev>` in every rendered button `custom_id`.
    pub rev: u64,
    /// Whether messages for this session are ephemeral (`MessageFlags::EPHEMERAL`).
    pub ephemeral: bool,
    /// Active live message ID being edited in place (once sent).
    pub message_id: Option<MessageId>,
}

impl<Step, State> DiscordDialogSession<Step, State> {
    /// Start a new revision-1 dialog session.
    #[must_use]
    pub fn start(
        dialog_id: impl Into<String>,
        initial_step: Step,
        initial_state: State,
        ephemeral: bool,
    ) -> Self {
        Self {
            dialog_id: dialog_id.into(),
            step: initial_step,
            state: initial_state,
            rev: 1,
            ephemeral,
            message_id: None,
        }
    }

    /// Verify that an incoming button revision matches the current live screen.
    #[must_use]
    pub const fn check_revision(&self, incoming_rev: u64) -> bool {
        incoming_rev == self.rev
    }

    /// Advance the session to `next_step`, bumping `@<rev>` so previous buttons become stale.
    pub fn transition_to(&mut self, next_step: Step) {
        self.step = next_step;
        self.rev = self.rev.saturating_add(1);
    }

    /// Compute the [`MessageFlags`] for this session (`IS_COMPONENTS_V2` plus optional `EPHEMERAL`).
    #[must_use]
    pub const fn message_flags(&self) -> MessageFlags {
        if self.ephemeral {
            MessageFlags::IS_COMPONENTS_V2.union(MessageFlags::EPHEMERAL)
        } else {
            MessageFlags::IS_COMPONENTS_V2
        }
    }
}

/// Rendered Discord Components V2 screen produced by a dialog step.
#[derive(Clone, Debug, PartialEq)]
pub struct DiscordDialogScreen {
    /// Components V2 layout tree (`Container` / `Section` / `ActionRow` / `TextDisplay`).
    pub components: Vec<MessageComponent>,
    /// Message flags (`IS_COMPONENTS_V2` and optionally `EPHEMERAL`).
    pub flags: MessageFlags,
}

impl DiscordDialogScreen {
    /// Build a validated Components V2 screen for `session`.
    pub fn new<Step, State>(
        session: &DiscordDialogSession<Step, State>,
        components: Vec<MessageComponent>,
    ) -> Result<Self, DiscordDialogError> {
        let _ =
            validate_v2_tree(&components).map_err(|_| DiscordDialogError::InvalidComponentTree)?;
        Ok(Self {
            components,
            flags: session.message_flags(),
        })
    }
}

/// Outcome of stepping a live-message Discord dialog.
#[derive(Clone, Debug, PartialEq)]
pub enum DiscordDialogTransition<Output> {
    /// Update the live message in place with a freshly rendered Components V2 screen.
    Render(DiscordDialogScreen),
    /// Open a native Discord Modals V2 form (`modal_step`) without abandoning the live message.
    ShowModal(ModalInteractionCallbackRequest),
    /// Reject a stale button click (`incoming_rev != session.rev`) and re-render current screen.
    StaleRevision {
        /// Expected live revision.
        expected: u64,
        /// Stale revision carried by the clicked component.
        got: u64,
    },
    /// Finish the dialog and emit final screen + typed output.
    Complete {
        /// Final Components V2 summary screen.
        screen: DiscordDialogScreen,
        /// Completed typed dialog output.
        output: Output,
    },
}

/// Errors returned by [`DiscordDialogStore`] or screen validation.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DiscordDialogError {
    /// Components V2 tree violated Discord limits (>40 components, >4000 chars, etc.).
    #[error("Discord dialog screen violated Components V2 limits")]
    InvalidComponentTree,
    /// Underlying key-value persistence error.
    #[error(transparent)]
    Storage(#[from] StorageError),
    /// Session JSON encoding/decoding failed.
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// Persistent session store for live Discord dialogs over any [`KeyValueStore`].
#[derive(Clone, Debug)]
pub struct DiscordDialogStore<S> {
    store: S,
    prefix: String,
}

impl<S: KeyValueStore> DiscordDialogStore<S> {
    /// Wrap a [`KeyValueStore`] under a namespace prefix (e.g. `"discord:dialog"`).
    #[must_use]
    pub fn new(store: S, prefix: impl Into<String>) -> Self {
        Self {
            store,
            prefix: prefix.into(),
        }
    }

    fn key(&self, session_key: &str) -> String {
        format!("{}:{session_key}", self.prefix)
    }

    /// Save a [`DiscordDialogSession`] checkpoint.
    pub async fn save<Step: Serialize, State: Serialize>(
        &self,
        session_key: &str,
        session: &DiscordDialogSession<Step, State>,
    ) -> Result<(), DiscordDialogError> {
        let bytes = serde_json::to_vec(session)?;
        let _ = self.store.set(&self.key(session_key), &bytes, None).await?;
        Ok(())
    }

    /// Load a previously saved [`DiscordDialogSession`].
    pub async fn load<Step: DeserializeOwned, State: DeserializeOwned>(
        &self,
        session_key: &str,
    ) -> Result<Option<DiscordDialogSession<Step, State>>, DiscordDialogError> {
        let Some(bytes) = self.store.get(&self.key(session_key)).await? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    /// Delete a completed or cancelled dialog session.
    pub async fn delete(&self, session_key: &str) -> Result<bool, DiscordDialogError> {
        Ok(self.store.delete(&self.key(session_key)).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use relega_discord_types::components::{ContainerChild, container, text_display};
    use relega_storage::MemoryStore;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    enum Step {
        Choose,
        Confirm,
    }

    #[tokio::test]
    async fn session_fences_revisions_and_persists_across_reloads() {
        let store = DiscordDialogStore::new(MemoryStore::default(), "test:dd");
        let mut sess =
            DiscordDialogSession::start("order", Step::Choose, String::from("latte"), true);
        assert!(sess.check_revision(1));
        assert!(!sess.check_revision(2));
        assert!(
            sess.message_flags()
                .contains(MessageFlags::IS_COMPONENTS_V2)
        );
        assert!(sess.message_flags().contains(MessageFlags::EPHEMERAL));

        sess.transition_to(Step::Confirm);
        assert_eq!(sess.rev, 2);
        assert!(!sess.check_revision(1));
        assert!(sess.check_revision(2));

        let screen = DiscordDialogScreen::new(
            &sess,
            vec![MessageComponent::Container(container(
                vec![ContainerChild::TextDisplay(text_display("Confirm latte?"))],
                Some(0x58_65F2),
            ))],
        )
        .expect("valid v2 screen");
        assert_eq!(screen.components.len(), 1);

        store.save("guild:1:user:2", &sess).await.expect("save");
        let loaded: DiscordDialogSession<Step, String> = store
            .load("guild:1:user:2")
            .await
            .expect("load")
            .expect("present");
        assert_eq!(loaded, sess);
    }
}
