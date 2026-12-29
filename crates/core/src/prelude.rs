//! Strictly transport- and channel-neutral core prelude (`#![no_std]`-compatible).
//!
//! Import with `use relega_core::prelude::*;` (or `use relega::core::prelude::*;`)
//! for the portable actor, router, scene, command, and domain primitives with zero
//! Telegram or Discord leakage even when channel features are unified in a workspace.

pub use crate::bot::{Actor, Bot, Change, Context, Outcome, Plugin, Program, Provides};
pub use crate::command::{BotCommands, CommandArgsError, CommandOutcome, CommandTrigger};
pub use crate::domain::{Address, Aggregate, Entity, Envelope, Submission, SubmitError};
#[cfg(feature = "std")]
pub use crate::router::WaitHandle;
pub use crate::router::{
    Access, Condition, FromContext, Grant, Matcher, MatcherExt, Middleware, Next, Predicate,
    PredicateExt, Res, Routable, RouteMatch, Router, State,
};
pub use crate::scene::{Scene, Transition};
#[cfg(feature = "std")]
pub use crate::scope::TurnScope;
pub use crate::translate::TranslateSource;
pub use crate::{impl_scene, scene};
