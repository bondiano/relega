//! A scene is ordinary Rust data plus a synchronous decision for one event.

use crate::bot::Change;

/// A scene separates the active step from the data it carries.
/// Derive it on a session enum with `#[derive(Scene)]` from the Relega facade.
pub trait Scene {
    /// A lightweight key for selecting the current group of routes.
    type Stage: Copy + Eq + Send + Sync;

    /// Read the active step without cloning its data.
    fn stage(&self) -> Self::Stage;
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
/// `#[derive(Scene)]`. Each block is active only in that stage. Append routes
/// for shared commands, then apply `.layer`, `.authorize` and `.run_if` to the group.
/// Use `impl_scene! { Form on Input { ... } }` to route an application-defined
/// [event](crate::router::Routable). The shorter form uses the default event.
#[macro_export]
macro_rules! impl_scene {
    ($state:ident { $($routes:tt)* }) => {
        $crate::impl_scene! { $state on $crate::bot::DefaultEvent { $($routes)* } }
    };
    (
        $state:ident on $input:ty {
            $( $stage:ident => {
                $( $matcher:expr => $handler:expr ),+ $(,)?
            } ),+ $(,)?
        }
    ) => {{
        type __RelegaStage = <$state as $crate::scene::Scene>::Stage;
        $crate::router::Router::<$state, _, _, _, _, $input>::for_event()
            $(.mount(
                $crate::router::Router::<$state, _, _, _, _, $input>::for_event()
                    $(.on($matcher, $handler))+
                    .in_stage(__RelegaStage::$stage)
            ))+
    }};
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
    (@match $value:tt { $($arms:tt)* }) => {
        match $value {
            $($arms)*
            #[allow(unreachable_patterns, reason = "a scene may already cover every input")]
            _ => $crate::scene::Transition::Pass,
        }
    };
    ($($invalid:tt)*) => {
        compile_error!("impl_scene! expects `Name { Stage => { matcher => handler } }`, `Name on Input { ... }` or `Name on Event => Effect { Stage => { pattern => transition } }`");
    };
}
