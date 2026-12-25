//! Offline conversation tests for Relega programs.
//!
//! Use [`conversation()`] for a script, [`factory::Factory`] for individual
//! updates, and [`mock`] for an isolated recording Bot API client.
//!
//! ```
//! use relega_core::bot::{Bot, Outcome};
//! use relega_testing::conversation;
//!
//! // Even an empty program has the same typed boundary as a bot with plugins.
//! conversation()
//!     .send("/unknown")
//!     .expect_outcome(Outcome::Unmatched)
//!     .expect_no_calls()
//!     .run(Bot::<(), (), _>::new, || ());
//! ```

mod check;
mod conversation;
pub mod factory;
pub mod mock;

use std::pin::pin;
use std::task::{Context, Poll, Waker};

pub use conversation::{Conversation, Failure, Report, conversation};

/// Poll an immediate test future once. For effects that can wait, drive
/// [`Conversation::try_run_with`] on your application's async runtime.
#[track_caller]
pub fn complete<T>(future: impl Future<Output = T>) -> T {
    let Poll::Ready(value) = pin!(future).poll(&mut Context::from_waker(Waker::noop())) else {
        panic!("test future returned Pending, use try_run_with(...).await on an async runtime");
    };
    value
}
