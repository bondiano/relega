//! Strictly transport- and channel-neutral Relega core facade (`#![no_std]`-compatible).
//!
//! Exposes the portable actor, router, scene, command, middleware, rate-limiting,
//! metadata, translation, wait, and domain-aggregate modules without leaking any
//! Telegram or Discord bindings even when channel features are enabled in the workspace.
//!
//! Import `use relega::core::prelude::*;` for a concise, channel-neutral starter set.

pub use relega_core::command::{self, BotCommands, CommandOutcome, CommandTrigger};
pub use relega_core::scene::Scene;
#[cfg(feature = "std")]
pub use relega_core::scope;
pub use relega_core::{
    bot, domain, impl_scene, messaging, metadata, middleware, rate_limit, scene, translate, wait,
};
pub use relega_macros::{BotCommands, Scene, actor, t, t_plural};

/// Channel-neutral routing primitives (strictly excluding Telegram-specific matchers).
pub mod router {
    #[cfg(feature = "std")]
    pub use relega_core::router::WaitHandle;
    pub use relega_core::router::{
        Access, AndPredicate, Condition, DirectHandler, FnPredicate, FromContext, Grant,
        GuardedMatcher, Handler, IndexedPlan, KeyedTable, MatchContext, Matcher, MatcherExt,
        Middleware, Next, NotPredicate, OrMatcher, OrPredicate, PathParams, PathPatternError,
        PathRouter, PathTable, Predicate, PredicateExt, PrefixTable, PrefixTree, Proceed, Res,
        Routable, RouteHandler, RouteLayer, RouteMatch, Router, State, UnwrapHandler, and, not, or,
        predicate,
    };
    #[doc(hidden)]
    pub use relega_core::router::{ClosureMatcherMarker, ZeroArgMatcherMarker, plan};
}

/// Strictly transport- and channel-neutral core prelude (`#![no_std]`-compatible).
///
/// Mirrors [`relega_core::prelude`] and adds the channel-neutral Relega derive and
/// attribute macros (`BotCommands`, `Scene`, `actor`, `t`, `t_plural`).
pub mod prelude {
    pub use relega_core::prelude::*;
    pub use relega_macros::{BotCommands, Scene, actor, t, t_plural};
}
