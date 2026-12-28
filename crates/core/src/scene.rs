//! A scene is ordinary Rust data plus a synchronous decision for one event.

use crate::bot::Change;

/// A scene separates the active step from the data it carries.
/// Derive it on a session enum with `#[derive(Scene)]` from the Relega facade.
pub trait Scene {
    /// Default diagnostic group name for this scene (`#[scene(name = "...")]` or the enum name).
    ///
    /// An empty string omits the scene-level group segment from [`crate::router::RouteMatch`].
    const NAME: &'static str = "";

    /// A lightweight key for selecting the current group of routes.
    type Stage: Copy + Eq + Send + Sync;

    /// Read the active step without cloning its data.
    fn stage(&self) -> Self::Stage;

    /// Static diagnostic name of the active stage (derived automatically by `#[derive(Scene)]`).
    fn stage_name(&self) -> &'static str {
        ""
    }
}

/// A pure decision. The effect executes before the actor accepts a new state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Transition<S, F> {
    /// Leave the scene untouched and try the next plugin.
    Pass,
    /// Handle the event and keep waiting in the same state.
    Stay(F),
    /// Handle the event and move to the supplied state.
    Go(S, F),
}

impl<S, F> Transition<S, F> {
    /// Embed the changed part in a wider session. Pass and stay skip the mapper.
    pub fn map_state<T>(self, replace: impl FnOnce(S) -> T) -> Transition<T, F> {
        match self {
            Self::Pass => Transition::Pass,
            Self::Stay(effect) => Transition::Stay(effect),
            Self::Go(next, effect) => Transition::Go(replace(next), effect),
        }
    }

    /// Run the effect once. An unmatched event does not invoke `perform`.
    ///
    /// # Errors
    /// An effect failure is propagated without producing a session change.
    pub async fn apply<E, Fut>(self, perform: impl FnOnce(F) -> Fut) -> Result<Change<S>, E>
    where
        Fut: Future<Output = Result<(), E>>,
    {
        match self {
            Self::Pass => Ok(Change::Pass),
            Self::Stay(effect) => perform(effect).await.map(|()| Change::Handled),
            Self::Go(next, effect) => perform(effect).await.map(|()| Change::Set(next)),
        }
    }
}

/// Define an enum and a typed `step` method together. For a separately declared
/// session enum use [`impl_scene!`](crate::impl_scene) instead. Rules run in source order.
/// Unmatched pairs produce [`Transition::Pass`]. Match state data by reference.
///
/// ```
/// use relega_core::{scene, scene::Transition::{Go, Pass, Stay}};
/// scene! {
///     #[derive(Debug, PartialEq)]
///     enum Name { Idle, Waiting, Known { name: String } }
///     on &str => &'static str {
///         Idle, "/name" => Go(Name::Waiting, "Your name?"),
///         Waiting, "" => Stay("Please enter a name"),
///         Waiting, text => Go(Name::Known { name: text.into() }, "Saved"),
///         Known { name }, value if value == name => Stay("Already saved"),
///     }
/// }
/// assert_eq!(Name::Idle.step("/name"), Go(Name::Waiting, "Your name?"));
/// assert_eq!(Name::Idle.step("other"), Pass);
/// ```
///
/// Unknown states are checked as Rust enum variants at the rule site.
///
/// ```compile_fail,E0599
/// use relega_core::{scene, scene::Transition::Stay};
/// scene! {
///     enum Form { Idle }
///     on &str => () {
///         Idel, "/start" => Stay(()),
///     }
/// }
/// ```
#[macro_export]
macro_rules! scene {
    (
        $(#[$attr:meta])*
        $vis:vis enum $state:ident { $($variants:tt)* }
        on $event:ty => $effect:ty {
            $( $source:ident $({ $($fields:tt)* })?, $pattern:pat $(if $guard:expr)? => $step:expr ),+ $(,)?
        }
    ) => {
        $(#[$attr])*
        $vis enum $state { $($variants)* }
        impl $state {
            /// Decide what to do with one input, without performing any I/O.
            $vis fn step(&self, input: $event) -> $crate::scene::Transition<Self, $effect> {
                $crate::impl_scene!(@match (self, input) {
                    $( (Self::$source $({ $($fields)* })?, $pattern) $(if $guard)? => $step, )+
                })
            }
        }
    };
    ($($invalid:tt)*) => {
        compile_error!("scene! expects `enum State { ... } on Event => Effect { State, pattern => transition, ... }`");
    };
}

/// Define transitions or build a router for an existing scene enum.
///
/// `impl_scene! { Form on Event => Effect { ... } }` defines a pure `step`
/// method. Each block groups input patterns by state. Fields are borrowed.
/// Use one block per state. The first matching input rule wins within that
/// block. Missing states and unmatched inputs pass to the next plugin.
/// Prefix the enum name with `pub` to expose the method outside its module.
///
/// ```
/// use relega_core::{impl_scene, scene::Transition::{Go, Pass, Stay}};
/// #[derive(Debug, PartialEq)]
/// enum Form { Idle, Known(String) }
///
/// impl_scene! {
///     Form on &str => &'static str {
///         Idle => {
///             "" => Stay("Try again"),
///             text => Go(Form::Known(text.into()), "Saved"),
///         },
///         Known(name) => { text if text == name => Stay("Already saved") },
///     }
/// }
/// assert_eq!(Form::Idle.step(""), Stay("Try again"));
/// assert_eq!(Form::Known("A".into()).step("B"), Pass);
/// ```
///
/// ```compile_fail,E0599
/// use relega_core::{impl_scene, scene::Transition::Stay};
/// enum Form { Idle }
/// impl_scene! {
///     Form on &str => () {
///         Idel => { "/start" => Stay(()) },
///     }
/// }
/// ```
///
/// `impl_scene! { Form { ... } }` is a router expression for an enum with
/// `#[derive(Scene)]`. Each stage block is active only in that stage and
/// automatically adds its stage name to [`crate::router::RouteMatch`] (for
/// example `admin_media/ConfirmClear`). The outer scene group name defaults to
/// [`Scene::NAME`] (from `#[scene(name = "...")]` or the enum name) and can be
/// overridden inline with `impl_scene! { Form as "custom" { ... } }`.
///
/// Inside a stage block (or a stage-independent `_ => { ... }` block sharing the
/// same group [`crate::router::Grant`]):
/// - `matcher => handler` registers a regular route (`.on`).
/// - `matcher => ok_fn else err_handler` and
///   `matcher => { Ok => ok_handler, Err => err_handler }` register a fallible
///   route (`.on_result`, such as `command_args::<T>` + `usage_reply`).
///
/// Use `impl_scene! { Form on Input { ... } }` or
/// `impl_scene! { Form as "custom" on Input { ... } }` to route an
/// application-defined [event](crate::router::Routable). The shorter forms use
/// the default event.
#[macro_export]
macro_rules! impl_scene {
    ($state:ident { $($blocks:tt)+ }) => {
        $crate::impl_scene!(@router
            $state,
            <$state as $crate::scene::Scene>::NAME,
            $crate::bot::DefaultEvent,
            { $($blocks)+ }
        )
    };
    ($state:ident as $name:literal { $($blocks:tt)+ }) => {
        $crate::impl_scene!(@router
            $state,
            $name,
            $crate::bot::DefaultEvent,
            { $($blocks)+ }
        )
    };
    ($state:ident as $name:literal on $input:ty { $($blocks:tt)+ }) => {
        $crate::impl_scene!(@router
            $state,
            $name,
            $input,
            { $($blocks)+ }
        )
    };
    ($state:ident on $input:ty { $($blocks:tt)+ }) => {
        $crate::impl_scene!(@router
            $state,
            <$state as $crate::scene::Scene>::NAME,
            $input,
            { $($blocks)+ }
        )
    };
    (
        $vis:vis $state:ident on $event:ty => $effect:ty {
            $( $source:ident $({ $($fields:tt)* })? $(( $($tuple:tt)* ))? => {
                $( $pattern:pat $(if $guard:expr)? => $step:expr ),+ $(,)?
            } ),+ $(,)?
        }
    ) => {
        impl $state {
            /// Decide what to do with one input, without performing any I/O.
            $vis fn step(&self, input: $event) -> $crate::scene::Transition<Self, $effect> {
                $crate::impl_scene!(@match self {
                    $( Self::$source $({ $($fields)* })? $(( $($tuple)* ))? =>
                        $crate::impl_scene!(@match input {
                            $( $pattern $(if $guard)? => $step, )+
                        }),
                    )+
                })
            }
        }
    };
    (@router $state:ident, $name:expr, $input:ty, { $($blocks:tt)+ }) => {{
        $crate::impl_scene!(@blocks
            ($crate::router::Router::<$state, _, _, _, _, $input>::for_event()),
            $state,
            $input,
            $($blocks)+
        )
        .named($name)
    }};
    (@blocks ($router:expr), $state:ident, $input:ty,) => {
        $router
    };
    (@blocks ($router:expr), $state:ident, $input:ty, _ => { $($rules:tt)+ } $(, $($rest:tt)*)?) => {
        $crate::impl_scene!(@blocks
            ($router.mount(
                $crate::impl_scene!(@rules
                    ($crate::router::Router::<$state, _, _, _, _, $input>::for_event())
                    $($rules)+
                )
            )),
            $state,
            $input,
            $($($rest)*)?
        )
    };
    (@blocks ($router:expr), $state:ident, $input:ty, $stage:ident => { $($rules:tt)+ } $(, $($rest:tt)*)?) => {
        $crate::impl_scene!(@blocks
            ($router.mount(
                $crate::impl_scene!(@rules
                    ($crate::router::Router::<$state, _, _, _, _, $input>::for_event())
                    $($rules)+
                )
                .named(stringify!($stage))
                .in_stage(<$state as $crate::scene::Scene>::Stage::$stage)
            )),
            $state,
            $input,
            $($($rest)*)?
        )
    };
    (@rules ($router:expr)) => {
        $router
    };
    (@rules ($router:expr) $matcher:expr => { Ok => $ok:expr, Err => $err:expr $(,)? } $(, $($rest:tt)*)?) => {
        $crate::impl_scene!(@rules
            ($router.on_result($matcher, $ok, $err))
            $($($rest)*)?
        )
    };
    (@rules ($router:expr) $matcher:expr => $ok:ident else $err:expr $(, $($rest:tt)*)?) => {
        $crate::impl_scene!(@rules
            ($router.on_result($matcher, $ok, $err))
            $($($rest)*)?
        )
    };
    (@rules ($router:expr) $matcher:expr => $handler:expr $(, $($rest:tt)*)?) => {
        $crate::impl_scene!(@rules
            ($router.on($matcher, $handler))
            $($($rest)*)?
        )
    };
    (@match $value:tt { $($arms:tt)* }) => {
        match $value {
            $($arms)*
            #[allow(unreachable_patterns, reason = "a scene may already cover every input")]
            _ => $crate::scene::Transition::Pass,
        }
    };
    ($($invalid:tt)*) => {
        compile_error!("impl_scene! expects `Name [as \"group\"] [on Input] { Stage | _ => { matcher => handler [else on_err] } }` or `Name on Event => Effect { Stage => { pattern => transition } }`");
    };
}
