//! One set of registration rules for Telegram and WebSocket input.
use alloc::format;
use alloc::string::String;
use relega_core::impl_scene;
use relega_core::scene::Transition::{Go, Stay};

/// Registration state shared across adapters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Profile {
    /// No name requested yet.
    #[default]
    Idle,
    /// Awaiting a name.
    Name,
    /// Awaiting confirmation.
    Confirm {
        /// The supplied name.
        name: String,
    },
    /// Completed registration.
    Saved {
        /// The supplied name.
        name: String,
    },
}

impl_scene! {
    pub Profile on &str => String {
        Idle => {
            "/name" => Go(Profile::Name, "What is your name?".into()),
        },
        Name => {
            "/cancel" => Go(Profile::Idle, "Cancelled".into()),
            "" => Stay("Enter your name".into()),
            text if !text.starts_with('/') => Go(
                Profile::Confirm { name: text.into() }, format!("Save name {text}?")
            ),
        },
        Confirm { name } => {
            "/cancel" => Go(Profile::Idle, "Cancelled".into()),
            "yes" => Go(Profile::Saved { name: name.clone() }, "Done".into()),
            "no" => Go(Profile::Name, "Let's try again".into()),
        },
        Saved { name } => {
            "/name" => Stay(format!("Your name is {name}")),
        },
    }
}
