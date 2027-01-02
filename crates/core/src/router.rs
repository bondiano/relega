//! Statically dispatched routes. Matching prepares one owned continuation.
//! Only the selected route can run a policy, middleware, or an async handler.

mod handler;
mod indexed;
#[cfg(feature = "telegram")]
mod message;
mod radix;

#[doc(hidden)]
pub mod plan;

use alloc::string::String;
use alloc::vec::Vec;
use core::hash::Hash;
use core::marker::PhantomData;
use core::ops::{BitAnd, BitOr};

#[cfg(feature = "telegram")]
use relega_telegram_types::model::Update;

use plan::{
    At, Authorized, Chain, DescribeCtx, Empty, Filter, GroupStack, Layer, Named, Route, Run,
    Select, SplitRoute,
};

// Each selected plan owns its callbacks. Without pointer atomics, clone the
// callback itself (usually a zero-sized function item) instead of an Arc.
#[cfg(target_has_atomic = "ptr")]
use alloc::sync::Arc as Stored;
#[cfg(not(target_has_atomic = "ptr"))]
type Stored<T> = T;

use crate::bot::{Change, Context, DefaultEvent, Plugin};
#[cfg(feature = "telegram")]
use crate::command::BotCommands;
use crate::metadata::{ALL_UPDATE_MASK, PluginMeta, ProgramTopology};
use crate::scene::Scene;

#[cfg(feature = "std")]
pub use crate::wait::WaitHandle;
pub use handler::{
    AndPredicate, Condition, DirectHandler, FnPredicate, FromContext, Grant, Handler, MatchContext,
    Middleware, NotPredicate, OrPredicate, Predicate, PredicateExt, Res, RouteHandler, RouteLayer,
    State, UnwrapHandler, and, not, or, predicate,
};
#[cfg(feature = "telegram")]
pub use indexed::{CallbackPrefixTable, CommandTable};
pub use indexed::{IndexedPlan, KeyedTable, PathTable, PrefixTable};
#[cfg(all(feature = "telegram", feature = "std"))]
pub use message::{AlbumMatcher, album};
#[cfg(feature = "telegram")]
pub use message::{
    AnimationMatcher, AudioMatcher, AutoForwardPredicate, BotCommandsMatcher,
    BusinessConnectionMatcher, BusinessMessageMatcher, Callback, CallbackCodecMatcher,
    CallbackDataMatcher, CallbackDecodeMatcher, CallbackPrefixMatcher, CallbackQueryMatcher,
    Caption, CaptionEntityPredicate, CaptionMatcher, ChannelPostMatcher, ChannelPredicate,
    ChatAllowlist, ChatBoostMatcher, ChatJoinRequestMatcher, ChatMemberMatcher,
    ChatMemberTransitionMatcher, ChatMemberTransitions, ChatTypePredicate,
    ChosenInlineResultMatcher, Command, CommandArgsError, CommandArgsMatcher, CommandMatcher,
    ContactMatcher, DeepLinkStart, DeepLinkStartMatcher, DeletedBusinessMessagesMatcher,
    DiceMatcher, DocumentMatcher, EditedBusinessMessageMatcher, EditedChannelPostMatcher,
    EditedMessageMatcher, ExactMatcher, FallbackMatcher, FilteredMatcher, ForwardPredicate,
    GroupPredicate, GuestMessageMatcher, HasMediaPredicate, InlineQueryMatcher, LocationMatcher,
    ManagedBotMatcher, MessageFnMatcher, MessageReactionCountMatcher, MessageReactionMatcher,
    MyChatMemberMatcher, MyChatMemberTransitionMatcher, Photo, PhotoMatcher, PollAnswerMatcher,
    PollMatcher, PollMessageMatcher, PreCheckoutQueryMatcher, PrefixMatcher, PrivatePredicate,
    PurchasedPaidMediaMatcher, ReactionCustomEmojiMatcher, ReactionEmojiMatcher,
    RemovedChatBoostMatcher, ReplyPredicate, SharedWidgetQueryMatcher, ShippingQueryMatcher,
    SpoilerPredicate, StickerMatcher, StoppedMessageGenerationMatcher, SubscriptionMatcher,
    SubstringMatcher, SuccessfulPaymentMatcher, SuffixMatcher, SupergroupPredicate, Text,
    TextEntityPredicate, TextMatcher, TopicPredicate, UnknownUpdateMatcher, UserAllowlist,
    VenueMatcher, ViaBotPredicate, VideoMatcher, VideoNoteMatcher, VoiceMatcher, WebAppDataMatcher,
    WidgetQueryMatcher, allow_chats, allow_users, animation, audio, bot_commands, bot_commands_for,
    business_connection, business_message, callback, callback_codec, callback_data,
    callback_prefix, callback_query, caption, channel, channel_post, chat_boost, chat_join_request,
    chat_member, chat_member_transition, chat_type, chosen_inline_result, command, command_args,
    command_args_for, command_for, commands, commands_for, contact, deep_link_start,
    deep_link_start_for, deleted_business_messages, dice, document, edited_business_message,
    edited_channel_post, edited_message, exact, fallback, filtered, group, guest_message,
    has_caption_entity, has_entity, has_media, has_spoiler, in_topic, inline_query,
    is_auto_forward, is_forward, is_reply, is_topic, is_via_bot, location, managed_bot,
    message_reaction, message_reaction_count, my_chat_member, my_chat_member_transition,
    on_message, photo, poll, poll_answer, poll_message, pre_checkout_query, prefix, private,
    purchased_paid_media, reaction_custom_emoji, reaction_emoji, removed_chat_boost,
    shared_widget_query, shipping_query, sticker, stopped_message_generation, subscription,
    substring, successful_payment, suffix, supergroup, text, unknown, venue, via_bot, video,
    video_note, voice, web_app_data, widget_query,
};
#[cfg(all(feature = "telegram", feature = "regex"))]
pub use message::{RegexMatch, RegexMatcher, regex};
pub use plan::RouteMatch;
pub use radix::{PathParams, PathPatternError, PathRouter, PrefixTree};

/// Borrow the payload exposed to matchers, policies and extractors.
/// Return `None` to pass the entire event to the next plugin. A plugin that
/// handles the full event directly doesn't need this trait.
pub trait Routable {
    /// Matchers can borrow a part of the event, including an unsized slice.
    type Message: ?Sized;

    /// Select the payload once for this group of routes.
    fn message(&self) -> Option<&Self::Message>;

    /// Optional 64-bit event-kind bitmask used by [`Router`] for O(1) subtree pruning.
    fn interest_mask(&self) -> u64 {
        ALL_UPDATE_MASK
    }
}

impl Routable for () {
    type Message = ();
    fn message(&self) -> Option<&()> {
        Some(self)
    }
}

/// Marker distinguishing plain closure matchers from struct and token-fn matchers.
#[doc(hidden)]
pub struct ClosureMatcherMarker;

/// Marker distinguishing zero-arg function matchers (such as `text`, `photo`, `album`) from struct matchers.
#[doc(hidden)]
pub struct ZeroArgMatcherMarker;

/// Statically typed event matcher carrying optional assembly-time metadata.
///
/// Built-in Telegram matchers report exact [`PluginMeta`] for `allowed_updates` inference
/// and command menu discovery. Plain closures `Fn(&U::Message) -> Option<I>` automatically
/// implement `Matcher<U, ClosureMatcherMarker>` as opaque, disabling automatic `allowed_updates`
/// narrowing so custom handlers never miss updates.
pub trait Matcher<U: Routable = DefaultEvent, Marker = ()>: Send + Sync {
    /// Owned payload extracted when this matcher succeeds.
    type Output: Send;

    /// Extract the payload for a matching incoming event.
    fn extract(&self, ctx: &MatchContext<'_, U>) -> Option<Self::Output>;

    /// Optional diagnostic label surfaced in [`RouteMatch`].
    fn label(&self) -> Option<String> {
        None
    }

    /// Static assembly-time metadata (update-kind requirements and command descriptions).
    fn metadata(&self) -> PluginMeta {
        PluginMeta::opaque()
    }

    /// True when this matcher matches any update of its kind without narrower filtering.
    fn is_catch_all(&self) -> bool {
        false
    }
}

impl<U: Routable, I: Send, F> Matcher<U, ClosureMatcherMarker> for F
where
    F: Fn(&U::Message) -> Option<I> + Send + Sync,
{
    type Output = I;

    fn extract(&self, ctx: &MatchContext<'_, U>) -> Option<I> {
        self(ctx.message)
    }
}

impl<U: Routable, M: Matcher<U, ()>, F> Matcher<U, ZeroArgMatcherMarker> for F
where
    F: Fn() -> M + Send + Sync,
{
    type Output = M::Output;

    fn extract(&self, ctx: &MatchContext<'_, U>) -> Option<Self::Output> {
        self().extract(ctx)
    }

    fn label(&self) -> Option<String> {
        self().label()
    }

    fn metadata(&self) -> PluginMeta {
        self().metadata()
    }

    fn is_catch_all(&self) -> bool {
        self().is_catch_all()
    }
}

/// Short-circuiting `AND` combinator pairing a [`Matcher`] with a [`Predicate`].
///
/// The matcher runs first; if it returns `None`, the predicate is not evaluated.
#[derive(Debug, Clone, Copy)]
pub struct GuardedMatcher<M, P, MM = (), PM = ()>(pub M, pub P, PhantomData<fn(MM, PM)>);

impl<U: Routable, MM, PM, M: Matcher<U, MM>, P: Predicate<U, PM>> Matcher<U, ()>
    for GuardedMatcher<M, P, MM, PM>
{
    type Output = M::Output;

    fn extract(&self, ctx: &MatchContext<'_, U>) -> Option<Self::Output> {
        let output = self.0.extract(ctx)?;
        self.1.matches(ctx).then_some(output)
    }

    fn label(&self) -> Option<String> {
        self.0.label()
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata()
    }
}

/// Short-circuiting `OR` combinator trying two matchers of identical output in order.
///
/// The second matcher is skipped whenever the first matches.
#[derive(Debug, Clone, Copy)]
pub struct OrMatcher<A, B, MA = (), MB = ()>(pub A, pub B, PhantomData<fn(MA, MB)>);

impl<U: Routable, MA, MB, A, B> Matcher<U, ()> for OrMatcher<A, B, MA, MB>
where
    A: Matcher<U, MA>,
    B: Matcher<U, MB, Output = A::Output>,
{
    type Output = A::Output;

    fn extract(&self, ctx: &MatchContext<'_, U>) -> Option<Self::Output> {
        self.0.extract(ctx).or_else(|| self.1.extract(ctx))
    }

    fn label(&self) -> Option<String> {
        self.0.label().or_else(|| self.1.label())
    }

    fn metadata(&self) -> PluginMeta {
        self.0.metadata().union(self.1.metadata())
    }

    fn is_catch_all(&self) -> bool {
        self.0.is_catch_all() || self.1.is_catch_all()
    }
}

/// Extension combinators on any [`Matcher`].
pub trait MatcherExt<U: Routable, MM>: Matcher<U, MM> + Sized {
    /// Require `predicate` to hold after this matcher succeeds (short-circuiting `AND`).
    fn when<PM, P: Predicate<U, PM>>(self, predicate: P) -> GuardedMatcher<Self, P, MM, PM> {
        GuardedMatcher(self, predicate, PhantomData)
    }

    /// Try `other` when this matcher does not match (short-circuiting `OR`).
    fn or_else_match<MB, B: Matcher<U, MB, Output = Self::Output>>(
        self,
        other: B,
    ) -> OrMatcher<Self, B, MM, MB> {
        OrMatcher(self, other, PhantomData)
    }
}

impl<U: Routable, MM, M: Matcher<U, MM> + Sized> MatcherExt<U, MM> for M {}

impl<M, P, MM, PM, Rhs> BitAnd<Rhs> for GuardedMatcher<M, P, MM, PM>
where
    M: Matcher<DefaultEvent, MM>,
    P: Predicate<DefaultEvent, PM>,
    Rhs: Predicate<DefaultEvent>,
{
    type Output = GuardedMatcher<Self, Rhs>;

    fn bitand(self, rhs: Rhs) -> Self::Output {
        GuardedMatcher(self, rhs, PhantomData)
    }
}

impl<M, P, MM, PM, Rhs> BitOr<Rhs> for GuardedMatcher<M, P, MM, PM>
where
    M: Matcher<DefaultEvent, MM>,
    P: Predicate<DefaultEvent, PM>,
    Rhs: Matcher<DefaultEvent, Output = M::Output>,
{
    type Output = OrMatcher<Self, Rhs>;

    fn bitor(self, rhs: Rhs) -> Self::Output {
        OrMatcher(self, rhs, PhantomData)
    }
}

impl<A, B, MA, MB, Rhs> BitAnd<Rhs> for OrMatcher<A, B, MA, MB>
where
    A: Matcher<DefaultEvent, MA>,
    B: Matcher<DefaultEvent, MB, Output = A::Output>,
    Rhs: Predicate<DefaultEvent>,
{
    type Output = GuardedMatcher<Self, Rhs>;

    fn bitand(self, rhs: Rhs) -> Self::Output {
        GuardedMatcher(self, rhs, PhantomData)
    }
}

impl<A, B, MA, MB, Rhs> BitOr<Rhs> for OrMatcher<A, B, MA, MB>
where
    A: Matcher<DefaultEvent, MA>,
    B: Matcher<DefaultEvent, MB, Output = A::Output>,
    Rhs: Matcher<DefaultEvent, Output = A::Output>,
{
    type Output = OrMatcher<Self, Rhs>;

    fn bitor(self, rhs: Rhs) -> Self::Output {
        OrMatcher(self, rhs, PhantomData)
    }
}

/// Authorization either issues a capability for one call or supplies a reason for denial.
#[derive(Debug)]
pub enum Access<G, R> {
    /// Pass this proof to the selected handler.
    Allow(G),
    /// Run only the denial handler.
    Deny(R),
}

type ResultOf<S, E, Out = ()> = Result<Change<S, Out>, E>;
type Signature<S, E, D, G, U, Out> = fn(S, D, G, U) -> Result<Out, E>;

/// A middleware continuation. Calling `next.run().await` consumes it.
/// Returning early skips the handler.
///
/// ```compile_fail,E0382
/// use relega_core::router::Next;
/// async fn twice(next: impl Next<(), ()>) {
///     let _ = next.run().await;
///     let _ = next.run().await;
/// }
/// ```
pub trait Next<S, E, Out = ()>: Send {
    /// Invoke the inner layer or selected handler exactly once.
    fn run(self) -> impl Future<Output = ResultOf<S, E, Out>> + Send;
}

/// Concrete continuation passed to a layer. Prefer `next: impl Next<S, E>`.
#[must_use = "call next.run().await to run the selected handler"]
pub struct Proceed<P, G>(P, G);

/// A statically dispatched router that acts as a single [`Plugin`] once all required
/// grants are supplied.
///
/// Register specific routes before broad ones (declaration order wins). Each wrapper
/// scopes only the routes registered so far. The last wrapper runs first. A selected
/// handler's [`Change::Pass`] resumes at the next plugin, not at another route in this group.
///
/// On targets without pointer atomics, handlers, layers and authorization callbacks must
/// implement `Clone`. They are cloned only for a matching route.
///
/// ```
/// use relega_core::bot::{Change, Plugin};
/// use relega_core::router::{Routable, Router};
/// struct Input(String);
/// impl Routable for Input {
///     type Message = str;
///     fn message(&self) -> Option<&str> { Some(&self.0) }
/// }
/// async fn ping(_: ()) -> Result<Change<()>, ()> { Ok(Change::Handled) }
/// fn feature() -> impl Plugin<(), (), (), Input> {
///     Router::for_event().on(|s: &str| (s == "ping").then_some(()), ping)
/// }
/// ```
///
/// A matcher and handler must agree on the type of the event.
///
/// ```compile_fail
/// use relega_core::bot::{Change, Plugin};
/// use relega_core::router::Router;
/// async fn upload(_: u32) -> Result<Change<()>, ()> { Ok(Change::Handled) }
/// fn invalid() -> impl Plugin<(), (), (), ()> {
///     Router::for_event().on(|_: &()| Some("hello"), upload)
/// }
/// ```
///
/// A protected handler cannot be installed without its authorization layer.
///
/// ```compile_fail
/// use relega_core::bot::{Change, Plugin};
/// use relega_core::router::{Grant, Router};
/// struct Admin;
/// async fn clear(_: (), _: Grant<Admin>) -> Result<Change<()>, ()> { Ok(Change::Handled) }
/// fn insecure() -> impl Plugin<(), (), (), ()> {
///     Router::for_event().on(|_: &()| Some(()), clear)
/// }
/// ```
#[must_use]
pub struct Router<S, E, D, G = (), R = Empty, U = DefaultEvent, Out = ()> {
    routes: R,
    interest_mask: u64,
    signature: PhantomData<Signature<S, E, D, G, U, Out>>,
}

impl<S, E, D, G, R, U, Out> Router<S, E, D, G, R, U, Out> {
    const fn wrap_with_mask(routes: R, interest_mask: u64) -> Self {
        Self {
            routes,
            interest_mask,
            signature: PhantomData,
        }
    }
}

impl<S, E, D, G, U, Out, R: Select<S, E, D, G, U, Out>> Router<S, E, D, G, R, U, Out>
where
    U: Routable,
{
    fn wrap(routes: R) -> Self {
        let mask = routes.interest_mask();
        Self::wrap_with_mask(routes, mask)
    }
}

impl<S, E, D, G> Router<S, E, D, G> {
    /// Start a group for the default event (full Telegram `Update`
    /// when `feature = "telegram"` is enabled).
    pub const fn new() -> Self {
        Self::for_event()
    }
}

impl<S, E, D, G, U, Out> Router<S, E, D, G, Empty, U, Out> {
    /// Start a group for an application event implementing [`Routable`].
    /// The enclosing plugin can infer the event type and optional reply type `Out`.
    pub const fn for_event() -> Self {
        Self::wrap_with_mask(Empty, 0)
    }
}

impl<S, E, D, G, U, Out> Default for Router<S, E, D, G, Empty, U, Out> {
    fn default() -> Self {
        Self::for_event()
    }
}

impl<S, E, D, G: Send, U: Routable, Out, R: Select<S, E, D, G, U, Out>>
    Router<S, E, D, G, R, U, Out>
{
    /// Append a nested group, preserving registration order and short-circuiting on a hit.
    pub fn mount<T: Select<S, E, D, G, U, Out>>(
        self,
        other: Router<S, E, D, G, T, U, Out>,
    ) -> Router<S, E, D, G, Chain<R, T>, U, Out> {
        let left_mask = self.interest_mask;
        let right_mask = other.interest_mask;
        Router::wrap_with_mask(
            Chain(self.routes, other.routes, left_mask, right_mask),
            left_mask | right_mask,
        )
    }

    /// Name this group for [`RouteMatch`] diagnostics and structured tracing.
    pub fn named(self, name: impl Into<String>) -> Router<S, E, D, G, Named<R>, U, Out> {
        Router::wrap_with_mask(Named(self.routes, name.into()), self.interest_mask)
    }

    /// Build and mount a named child group inline (equivalent to Telega's `scope`).
    pub fn scope<T: Select<S, E, D, G, U, Out>>(
        self,
        name: impl Into<String>,
        build: impl FnOnce(Router<S, E, D, G, Empty, U, Out>) -> Router<S, E, D, G, T, U, Out>,
    ) -> Router<S, E, D, G, Chain<R, Named<T>>, U, Out> {
        self.mount(build(Router::for_event()).named(name))
    }

    /// Append a [`Matcher`] and an async handler. The handler receives its matched
    /// event, an optional [`Grant`], then [`FromContext`] parameters.
    ///
    /// For fallible matchers producing `Result<T, Err>` (such as `bot_commands::<Cmd>()` or
    /// `command_args::<T>(...)`), the handler may take `T` directly whenever `Err: Into<E>`
    /// (propagating parse errors into outer middleware or the caller), or take `Result<T, Err>`
    /// directly. Use [`Self::on_result`] to handle invalid arguments inline.
    pub fn on<I, X, H, A, M, XM>(
        self,
        extract: X,
        handler: H,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U, Out>, U, Out>
    where
        X: Matcher<U, XM, Output = I>,
        I: Send,
        H: RouteHandler<I, G, A, M, S, E, Out>,
        Stored<H>: Clone,
        A: FromContext<S, D, U>,
    {
        self.mount(Router::wrap(Route(
            extract,
            Stored::<H>::from(handler),
            None,
            PhantomData::<fn(I, A, M, XM)>,
        )))
    }

    /// Append a [`Matcher`] and handler with an explicit diagnostic leaf label.
    pub fn on_named<I, X, H, A, M, XM>(
        self,
        leaf: impl Into<String>,
        extract: X,
        handler: H,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U, Out>, U, Out>
    where
        X: Matcher<U, XM, Output = I>,
        I: Send,
        H: RouteHandler<I, G, A, M, S, E, Out>,
        Stored<H>: Clone,
        A: FromContext<S, D, U>,
    {
        self.mount(Router::wrap(Route(
            extract,
            Stored::<H>::from(handler),
            Some(leaf.into()),
            PhantomData::<fn(I, A, M, XM)>,
        )))
    }

    /// Append a fallible matcher (such as typed command arguments `command_args::<T>`)
    /// with separate success and invalid-input handlers.
    ///
    /// When `extract` returns `None` (for example `/limit@other_bot 5`), dispatch passes
    /// through to the next route. When it returns `Some(Err(err))`, `on_invalid` runs
    /// without mutating session state unless it explicitly returns `Change::Set`.
    pub fn on_result<T, Err, X, H1, H2, A1, A2, M1, M2, XM>(
        self,
        extract: X,
        on_ok: H1,
        on_invalid: H2,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U, Out>, U, Out>
    where
        X: Matcher<U, XM, Output = Result<T, Err>>,
        T: Send,
        Err: Send,
        H1: Handler<T, G, A1, M1, Output = ResultOf<S, E, Out>>,
        H2: Handler<Err, (), A2, M2, Output = ResultOf<S, E, Out>>,
        Stored<(H1, H2)>: Clone,
        A1: FromContext<S, D, U>,
        A2: FromContext<S, D, U>,
    {
        self.mount(Router::wrap(SplitRoute(
            extract,
            Stored::<(H1, H2)>::from((on_ok, on_invalid)),
            None,
            PhantomData::<fn(T, Err, A1, A2, M1, M2, XM)>,
        )))
    }

    /// Append an `O(1)` hash-indexed table over extracted `(key, payload)` pairs.
    ///
    /// Lookup runs in constant time and returns a flat [`IndexedPlan`], keeping the
    /// enclosing router's `Future` size `O(1)` regardless of how many entries are registered.
    pub fn on_keyed<K, I, Extract>(
        self,
        extract: Extract,
        build: impl FnOnce(
            KeyedTable<S, E, D, G, U, K, I, Out, Extract>,
        ) -> KeyedTable<S, E, D, G, U, K, I, Out, Extract>,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U, Out>, U, Out>
    where
        K: Eq + Hash + Send + Sync + 'static,
        I: Send + 'static,
        G: 'static,
        S: 'static,
        E: 'static,
        Out: 'static,
        Extract: Fn(&U::Message) -> Option<(K, I)> + Send + Sync,
    {
        self.mount(Router::wrap(build(KeyedTable::new(extract))))
    }

    /// Append a radix-trie longest-prefix table over extracted `&str` values.
    ///
    /// Lookup runs in `O(input.len())` with zero allocations and passes the trailing
    /// suffix `String` to the selected handler inside a flat [`IndexedPlan`].
    pub fn on_prefixes<Extract>(
        self,
        extract: Extract,
        build: impl FnOnce(
            PrefixTable<S, E, D, G, U, Out, Extract>,
        ) -> PrefixTable<S, E, D, G, U, Out, Extract>,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U, Out>, U, Out>
    where
        G: 'static,
        S: 'static,
        E: 'static,
        Out: 'static,
        Extract: for<'m> Fn(&'m U::Message) -> Option<&'m str> + Send + Sync,
    {
        self.mount(Router::wrap(build(PrefixTable::new(extract))))
    }

    /// Append a parameterized radix-tree path table (`/users/{id}/orders/{oid}`, `/static/*path`).
    ///
    /// Resolves static segments before `{param}` and `*wildcard` with backtracking, passing
    /// [`PathParams`] to the selected handler inside a flat [`IndexedPlan`].
    pub fn on_paths<Extract>(
        self,
        extract: Extract,
        build: impl FnOnce(
            PathTable<S, E, D, G, U, Out, Extract>,
        ) -> PathTable<S, E, D, G, U, Out, Extract>,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U, Out>, U, Out>
    where
        G: 'static,
        S: 'static,
        E: 'static,
        Out: 'static,
        Extract: for<'m> Fn(&'m U::Message) -> Option<&'m str> + Send + Sync,
    {
        self.mount(Router::wrap(build(PathTable::new(extract))))
    }

    /// Test a cheap condition once for the entire group, before selecting a route.
    /// Conditions may be a [`Predicate`], `Fn(&U::Message) -> bool`, or `Fn(&U::Message, X) -> bool`.
    pub fn run_if<C: Condition<S, D, M, U>, M>(
        self,
        condition: C,
    ) -> Router<S, E, D, G, Filter<R, C, M>, U, Out> {
        Router::wrap_with_mask(
            Filter(self.routes, condition, PhantomData),
            self.interest_mask,
        )
    }

    /// Select this group only when the session is at the specified stage.
    pub fn in_stage(self, stage: S::Stage) -> Router<S, E, D, G, At<R, S::Stage>, U, Out>
    where
        S: Scene,
    {
        Router::wrap_with_mask(At(self.routes, stage), self.interest_mask)
    }

    /// Wrap a matched handler with either a function layer or a reusable [`Middleware`] struct.
    pub fn layer<L, Marker>(
        self,
        layer: L,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, U, Out>, U, Out>
    where
        L: RouteLayer<S, E, D, G, R::Plan, U, Marker, Out>,
        Stored<L>: Clone,
    {
        Router::wrap_with_mask(
            Layer(self.routes, Stored::<L>::from(layer), PhantomData),
            self.interest_mask,
        )
    }

    /// Issue the required grant only after matching. A denial is terminal, even
    /// if the denial handler returns [`Change::Pass`]. An error aborts dispatch.
    pub fn authorize<X, Reason: Send, C, F, H, A, M>(
        self,
        check: C,
        denied: H,
    ) -> Router<S, E, D, (), impl Select<S, E, D, (), U, Out>, U, Out>
    where
        X: FromContext<S, D, U>,
        C: Fn(X) -> F + Send + Sync,
        F: Future<Output = Result<Access<G, Reason>, E>> + Send,
        H: Handler<Reason, (), A, M, Output = ResultOf<S, E, Out>>,
        Stored<(C, H)>: Clone,
        A: FromContext<S, D, U>,
    {
        Router::wrap_with_mask(
            Authorized(
                self.routes,
                Stored::<(C, H)>::from((check, denied)),
                PhantomData::<fn((G, X, Reason, A, M))>,
            ),
            self.interest_mask,
        )
    }
}

#[cfg(feature = "telegram")]
impl<S, E, D, G: Send, Out, R: Select<S, E, D, G, Update, Out>> Router<S, E, D, G, R, Update, Out> {
    /// Register a `#[derive(BotCommands)]` handler whose command enum `C` is inferred
    /// directly from the handler's first parameter (`async fn handle(cmd: MyCmd, ...)`).
    ///
    /// Automatically registers `C::command_specs()` into [`PluginMeta`] for startup
    /// `setMyCommands` discovery without repeating `bot_commands::<C>()`. Parse failures
    /// convert into `E` via `From<CommandArgsError>`; use [`Self::on_typed_commands_result`]
    /// to handle invalid arguments inline.
    pub fn on_typed_commands<C, H, A, M>(
        self,
        handler: H,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, Update, Out>, Update, Out>
    where
        C: BotCommands,
        CommandArgsError: Into<E>,
        S: Send,
        E: Send,
        Out: Send,
        H: Handler<C, G, A, M, Output = ResultOf<S, E, Out>>,
        Stored<H>: Clone,
        A: FromContext<S, D, Update>,
    {
        self.on(bot_commands::<C>(), handler)
    }

    /// Register a `#[derive(BotCommands)]` handler scoped to `@username` whose command enum
    /// `C` is inferred directly from the handler's first parameter.
    pub fn on_typed_commands_for<C, H, A, M>(
        self,
        username: impl AsRef<str>,
        handler: H,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, Update, Out>, Update, Out>
    where
        C: BotCommands,
        CommandArgsError: Into<E>,
        S: Send,
        E: Send,
        Out: Send,
        H: Handler<C, G, A, M, Output = ResultOf<S, E, Out>>,
        Stored<H>: Clone,
        A: FromContext<S, D, Update>,
    {
        self.on(bot_commands_for::<C>(username), handler)
    }

    /// Register a `#[derive(BotCommands)]` handler with separate valid-command and
    /// invalid-argument handlers, inferring `C` from `on_ok`'s first parameter and exporting
    /// `C::command_specs()` into [`PluginMeta`].
    pub fn on_typed_commands_result<C, H1, H2, A1, A2, M1, M2>(
        self,
        on_ok: H1,
        on_invalid: H2,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, Update, Out>, Update, Out>
    where
        C: BotCommands,
        H1: Handler<C, G, A1, M1, Output = ResultOf<S, E, Out>>,
        H2: Handler<CommandArgsError, (), A2, M2, Output = ResultOf<S, E, Out>>,
        Stored<(H1, H2)>: Clone,
        A1: FromContext<S, D, Update>,
        A2: FromContext<S, D, Update>,
    {
        self.on_result(bot_commands::<C>(), on_ok, on_invalid)
    }
}

#[cfg(feature = "telegram")]
impl<S: 'static, E: 'static, D, G: Send + 'static, Out: 'static, R: Select<S, E, D, G, Update, Out>>
    Router<S, E, D, G, R, Update, Out>
{
    /// Append an `O(1)` case-insensitive Telegram slash-command table with constant `Future` size.
    ///
    /// Parses the leading `/command` once, resolves handlers via a frozen zero-allocation
    /// hash index, respects `@bot` targeting, and exports descriptions into [`PluginMeta`].
    pub fn on_commands(
        self,
        build: impl FnOnce(CommandTable<S, E, D, G, Out>) -> CommandTable<S, E, D, G, Out>,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, Update, Out>, Update, Out> {
        self.mount(Router::wrap(build(CommandTable::new())))
    }

    /// Append a radix-indexed Telegram `callback_query` prefix table with constant `Future` size.
    ///
    /// Matches the longest registered prefix in `O(data.len())` with zero allocations and
    /// passes `Callback<String>` carrying the stripped suffix to the selected handler.
    pub fn on_callback_prefixes(
        self,
        build: impl FnOnce(CallbackPrefixTable<S, E, D, G, Out>) -> CallbackPrefixTable<S, E, D, G, Out>,
    ) -> Router<S, E, D, G, impl Select<S, E, D, G, Update, Out>, Update, Out> {
        self.mount(Router::wrap(build(CallbackPrefixTable::new())))
    }
}

impl<S: Sync, E, D: Sync, U: Routable + Sync, Out, R: Select<S, E, D, (), U, Out>>
    Plugin<S, E, D, U, Out> for Router<S, E, D, (), R, U, Out>
{
    async fn handle(&self, ctx: Context<'_, S, D, U>) -> ResultOf<S, E, Out> {
        let selected = {
            let mask = ctx.update.interest_mask();
            if (self.interest_mask & mask) == 0 {
                return Ok(Change::Pass);
            }
            let Some(msg) = ctx.update.message() else {
                return Ok(Change::Pass);
            };
            #[cfg(feature = "std")]
            let match_ctx = MatchContext::with_mask(msg, ctx.scope_ref(), mask);
            #[cfg(not(feature = "std"))]
            let match_ctx = MatchContext::with_mask(msg, mask);
            let mut groups = GroupStack::new();
            self.routes.select(&ctx, &match_ctx, &mut groups)
        };
        match selected {
            Some(plan) => plan.run(()).await,
            None => Ok(Change::Pass),
        }
    }

    fn metadata(&self) -> PluginMeta {
        self.routes.metadata()
    }

    fn topology(&self) -> ProgramTopology {
        let mut groups = Vec::new();
        let mut routes = Vec::new();
        self.routes
            .describe(&mut groups, DescribeCtx::default(), &mut routes);
        ProgramTopology { routes }
    }
}
