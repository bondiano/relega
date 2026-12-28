//! Transport- and storage-agnostic framework core for Relega.
//!
//! [`bot`] composes plugins and owns a single session per actor. [`router`]
//! and [`impl_scene!`] group handlers by stage and define typed transitions.
//! Disable default features to use application events without a Telegram dependency.
//! Applications supply their own runtime, transport and storage.
//!
//! Use a [domain aggregate](domain::Aggregate) for a decision shared by several
//! hosts. A local [entity](domain::Entity) adds one in-memory receipt and one
//! pending fact per address. An [actor](bot::Actor) runs a program directly
//! without automatically assigning command IDs or deduplicating events.
//!
//! Concrete HTTP clients, webhook frameworks, and database drivers are forbidden here and
//! enforced automatically by `cargo relega graph`.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

#[cfg(feature = "telegram")]
pub mod album;
pub mod bot;
#[cfg(all(feature = "telegram", feature = "std"))]
pub mod business;
#[cfg(feature = "cbor")]
pub mod cbor;
#[cfg(feature = "telegram")]
pub mod command;
#[cfg(feature = "telegram")]
pub mod deep_link;
pub mod domain;
#[cfg(feature = "telegram")]
pub mod extensions;
#[cfg(feature = "telegram")]
pub mod format;
#[cfg(feature = "telegram")]
pub mod keyboard;
pub mod messaging;
pub mod metadata;
pub mod middleware;
pub mod rate_limit;
#[cfg(feature = "telegram")]
pub mod reactions;
#[cfg(feature = "telegram")]
pub mod rich;
#[cfg(feature = "telegram")]
pub mod roles;
pub mod router;
pub mod scene;
#[cfg(feature = "std")]
pub mod scope;
#[cfg(feature = "telegram")]
pub mod session;
pub mod translate;
#[cfg(feature = "telegram")]
pub mod update;
pub mod wait;

#[cfg(feature = "telegram")]
mod telegram;
#[cfg(feature = "telegram")]
pub use telegram::{Error, parse_allowed_updates};
