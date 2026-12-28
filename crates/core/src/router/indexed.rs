//! O(1) indexed route tables and radix-backed dispatchers with flat `Future` frames.
//!
//! Unlike nested `.on(...)` chains (whose lookup is `O(N)` and whose `Future` grows with
//! the number of routes), indexed tables resolve a route in `O(1)` (hash index) or
//! `O(key_len)` (compressed radix tree) and return a single flat [`IndexedPlan`] whose
//! `Future` size stays constant regardless of route count.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::any::type_name;
use core::borrow::Borrow;
use core::future::Future;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;
use core::pin::Pin;

#[cfg(feature = "telegram")]
use relega_telegram_types::model::Update;
#[cfg(feature = "telegram")]
use relega_telegram_types::update_info::UpdateKind;

#[cfg(feature = "std")]
use super::plan::RouteMatch;
use super::plan::{DescribeCtx, GroupStack, Run, Select};
use super::radix::{PathParams, PathPatternError, PathRouter, PrefixTree};
use super::{FromContext, MatchContext, ResultOf, Routable, RouteHandler, Stored};
use crate::bot::Context;
#[cfg(feature = "telegram")]
use crate::metadata::CommandSpec;
use crate::metadata::{ALL_UPDATE_MASK, PluginMeta, RouteDescriptor};
#[cfg(feature = "telegram")]
use crate::router::message::{Callback, Command, matches_scoped_bot};

type BoxRouteFuture<S, E, Out> = Pin<Box<dyn Future<Output = ResultOf<S, E, Out>> + Send>>;
type DeferredRouteFn<S, E, G, Out> = Box<dyn FnOnce(G) -> BoxRouteFuture<S, E, Out> + Send>;

/// Flat owned continuation returned by indexed route tables.
///
/// Keeps the enclosing router's `Future` size `O(1)` whether the table contains 4 or 4,000 routes.
pub struct IndexedPlan<S, E, G, Out>(DeferredRouteFn<S, E, G, Out>);

impl<S, E, G: Send, Out> Run<S, E, G, Out> for IndexedPlan<S, E, G, Out> {
    async fn run(self, grant: G) -> ResultOf<S, E, Out> {
        (self.0)(grant).await
    }
}

trait ErasedRoute<S, E, D, G, U: Routable, I, Out>: Send + Sync {
    fn prepare(
        &self,
        input: I,
        ctx: &Context<'_, S, D, U>,
        msg: &U::Message,
    ) -> IndexedPlan<S, E, G, Out>;

    fn handler_name(&self) -> &'static str;
}

struct ConcreteRoute<H, I, A, M> {
    handler: Stored<H>,
    marker: PhantomData<fn(I, A, M)>,
}

impl<S, E, D, G, U, I, Out, H, A, M> ErasedRoute<S, E, D, G, U, I, Out>
    for ConcreteRoute<H, I, A, M>
where
    U: Routable,
    I: Send + 'static,
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
    H: RouteHandler<I, G, A, M, S, E, Out> + 'static,
    Stored<H>: Clone + Send + Sync + 'static,
    A: FromContext<S, D, U> + 'static,
{
    fn prepare(
        &self,
        input: I,
        ctx: &Context<'_, S, D, U>,
        msg: &U::Message,
    ) -> IndexedPlan<S, E, G, Out> {
        let handler = self.handler.clone();
        let args = A::from_context(ctx, msg);
        IndexedPlan(Box::new(move |grant| {
            Box::pin(async move { handler.call_route(input, grant, args).await })
        }))
    }

    fn handler_name(&self) -> &'static str {
        type_name::<H>()
    }
}

struct RouteSlot<S, E, D, G, U: Routable, I, Out> {
    label: String,
    handler: Box<dyn ErasedRoute<S, E, D, G, U, I, Out>>,
}

#[cfg(feature = "std")]
fn record_indexed_leaf<S, D, U>(
    ctx: &Context<'_, S, D, U>,
    groups: &GroupStack<'_>,
    label: &str,
    handler: &'static str,
) {
    if ctx.scope_ref().tracks_routes() {
        let group_path = groups.to_owned_path();
        ctx.scope_ref().set_route_match(RouteMatch {
            group_path,
            leaf: Some(label.to_owned()),
            handler,
        });
    }
}

// ---------------------------------------------------------------------------
// Compact zero-dep open-addressing hash index (`no_std + alloc`, zero `unsafe`)
// ---------------------------------------------------------------------------

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;
const EMPTY_BUCKET: u32 = u32::MAX;

struct FnvHasher(u64);

impl FnvHasher {
    const fn new() -> Self {
        Self(FNV_OFFSET)
    }
}

impl Hasher for FnvHasher {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV_PRIME);
        }
        self.0 = h;
    }
}

#[inline]
fn hash_key<Q: Hash + ?Sized>(key: &Q) -> u64 {
    let mut hasher = FnvHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

#[cfg(feature = "telegram")]
#[inline]
fn hash_ascii_lowercase(s: &str) -> u64 {
    let mut h = FNV_OFFSET;
    for &b in s.as_bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

struct KeyIndex<K> {
    keys: Vec<(K, usize)>,
    buckets: Vec<u32>,
}

impl<K: Eq + Hash> KeyIndex<K> {
    fn new() -> Self {
        Self {
            keys: Vec::new(),
            buckets: vec![EMPTY_BUCKET; 8],
        }
    }

    fn insert(&mut self, key: K, value_idx: usize) {
        if let Some(slot_pos) = self.find_bucket(&key) {
            let entry_idx = self.buckets[slot_pos] as usize;
            self.keys[entry_idx].1 = value_idx;
            return;
        }
        if (self.keys.len() + 1) * 2 >= self.buckets.len() {
            self.rehash(self.buckets.len() * 2);
        }
        let entry_idx = u32::try_from(self.keys.len()).expect("route table exceeds u32::MAX");
        let h = hash_key(&key);
        self.keys.push((key, value_idx));
        self.insert_bucket(h, entry_idx);
    }

    #[inline]
    fn get<Q>(&self, key: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        if self.keys.is_empty() {
            return None;
        }
        let mask = self.buckets.len() - 1;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "masked by power-of-two table length"
        )]
        let mut idx = (hash_key(key) as usize) & mask;
        loop {
            let bucket = self.buckets[idx];
            if bucket == EMPTY_BUCKET {
                return None;
            }
            let (stored_key, value_idx) = &self.keys[bucket as usize];
            if stored_key.borrow() == key {
                return Some(*value_idx);
            }
            idx = (idx + 1) & mask;
        }
    }

    fn find_bucket(&self, key: &K) -> Option<usize> {
        let mask = self.buckets.len() - 1;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "masked by power-of-two table length"
        )]
        let mut idx = (hash_key(key) as usize) & mask;
        loop {
            let bucket = self.buckets[idx];
            if bucket == EMPTY_BUCKET {
                return None;
            }
            if self.keys[bucket as usize].0 == *key {
                return Some(idx);
            }
            idx = (idx + 1) & mask;
        }
    }

    fn insert_bucket(&mut self, hash: u64, entry_idx: u32) {
        let mask = self.buckets.len() - 1;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "masked by power-of-two table length"
        )]
        let mut idx = (hash as usize) & mask;
        while self.buckets[idx] != EMPTY_BUCKET {
            idx = (idx + 1) & mask;
        }
        self.buckets[idx] = entry_idx;
    }

    fn rehash(&mut self, new_cap: usize) {
        self.buckets = vec![EMPTY_BUCKET; new_cap];
        let mask = new_cap - 1;
        for (i, (k, _)) in self.keys.iter().enumerate() {
            let entry_idx = u32::try_from(i).expect("route table exceeds u32::MAX");
            #[expect(
                clippy::cast_possible_truncation,
                reason = "masked by power-of-two table length"
            )]
            let mut idx = (hash_key(k) as usize) & mask;
            while self.buckets[idx] != EMPTY_BUCKET {
                idx = (idx + 1) & mask;
            }
            self.buckets[idx] = entry_idx;
        }
    }
}

#[cfg(feature = "telegram")]
struct AsciiCommandIndex {
    keys: Vec<(Box<str>, usize)>,
    buckets: Vec<u32>,
}

#[cfg(feature = "telegram")]
impl AsciiCommandIndex {
    fn new() -> Self {
        Self {
            keys: Vec::new(),
            buckets: vec![EMPTY_BUCKET; 8],
        }
    }

    fn insert(&mut self, name: &str, value_idx: usize) {
        let normalized = name.strip_prefix('/').unwrap_or(name);
        if let Some(bucket_pos) = self.find_bucket(normalized) {
            let entry_idx = self.buckets[bucket_pos] as usize;
            self.keys[entry_idx].1 = value_idx;
            return;
        }
        if (self.keys.len() + 1) * 2 >= self.buckets.len() {
            self.rehash(self.buckets.len() * 2);
        }
        let entry_idx = u32::try_from(self.keys.len()).expect("command table exceeds u32::MAX");
        let h = hash_ascii_lowercase(normalized);
        self.keys.push((Box::from(normalized), value_idx));
        let mask = self.buckets.len() - 1;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "masked by power-of-two table length"
        )]
        let mut idx = (h as usize) & mask;
        while self.buckets[idx] != EMPTY_BUCKET {
            idx = (idx + 1) & mask;
        }
        self.buckets[idx] = entry_idx;
    }

    #[inline]
    fn get(&self, name: &str) -> Option<usize> {
        if self.keys.is_empty() {
            return None;
        }
        let mask = self.buckets.len() - 1;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "masked by power-of-two table length"
        )]
        let mut idx = (hash_ascii_lowercase(name) as usize) & mask;
        loop {
            let bucket = self.buckets[idx];
            if bucket == EMPTY_BUCKET {
                return None;
            }
            let (stored, value_idx) = &self.keys[bucket as usize];
            if stored.eq_ignore_ascii_case(name) {
                return Some(*value_idx);
            }
            idx = (idx + 1) & mask;
        }
    }

    fn find_bucket(&self, name: &str) -> Option<usize> {
        let mask = self.buckets.len() - 1;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "masked by power-of-two table length"
        )]
        let mut idx = (hash_ascii_lowercase(name) as usize) & mask;
        loop {
            let bucket = self.buckets[idx];
            if bucket == EMPTY_BUCKET {
                return None;
            }
            if self.keys[bucket as usize].0.eq_ignore_ascii_case(name) {
                return Some(idx);
            }
            idx = (idx + 1) & mask;
        }
    }

    fn rehash(&mut self, new_cap: usize) {
        self.buckets = vec![EMPTY_BUCKET; new_cap];
        let mask = new_cap - 1;
        for (i, (k, _)) in self.keys.iter().enumerate() {
            let entry_idx = u32::try_from(i).expect("command table exceeds u32::MAX");
            #[expect(
                clippy::cast_possible_truncation,
                reason = "masked by power-of-two table length"
            )]
            let mut idx = (hash_ascii_lowercase(k) as usize) & mask;
            while self.buckets[idx] != EMPTY_BUCKET {
                idx = (idx + 1) & mask;
            }
            self.buckets[idx] = entry_idx;
        }
    }
}

// ---------------------------------------------------------------------------
// 1. Generic O(1) keyed dispatcher (`KeyedTable`)
// ---------------------------------------------------------------------------

/// Builder for an `O(1)` hash-indexed route table over arbitrary keys `K`.
///
/// Construct via [`crate::router::Router::on_keyed`].
pub struct KeyedTable<S, E, D, G, U: Routable, K, I, Out, Extract> {
    extract: Extract,
    index: KeyIndex<K>,
    slots: Vec<RouteSlot<S, E, D, G, U, I, Out>>,
    meta: PluginMeta,
}

impl<S, E, D, G, U, K, I, Out, Extract> KeyedTable<S, E, D, G, U, K, I, Out, Extract>
where
    U: Routable,
    K: Eq + Hash + Send + Sync + 'static,
    I: Send + 'static,
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
    Extract: Fn(&U::Message) -> Option<(K, I)> + Send + Sync,
{
    pub(super) fn new(extract: Extract) -> Self {
        Self {
            extract,
            index: KeyIndex::new(),
            slots: Vec::new(),
            meta: PluginMeta::opaque(),
        }
    }

    /// Override static [`PluginMeta`] (for example to narrow `allowed_updates`).
    #[must_use]
    pub fn with_metadata(mut self, meta: PluginMeta) -> Self {
        self.meta = meta;
        self
    }

    /// Register `handler` for `key`.
    #[must_use]
    pub fn on<H, A, M: 'static>(self, key: K, handler: H) -> Self
    where
        H: RouteHandler<I, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, U> + 'static,
    {
        self.on_named("keyed", key, handler)
    }

    /// Register `handler` for `key` with an explicit diagnostic leaf label.
    #[must_use]
    pub fn on_named<H, A, M: 'static>(
        mut self,
        label: impl Into<String>,
        key: K,
        handler: H,
    ) -> Self
    where
        H: RouteHandler<I, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, U> + 'static,
    {
        let idx = self.slots.len();
        self.slots.push(RouteSlot {
            label: label.into(),
            handler: Box::new(ConcreteRoute::<H, I, A, M> {
                handler: Stored::from(handler),
                marker: PhantomData,
            }),
        });
        self.index.insert(key, idx);
        self
    }
}

impl<S, E, D, G, U, K, I, Out, Extract> Select<S, E, D, G, U, Out>
    for KeyedTable<S, E, D, G, U, K, I, Out, Extract>
where
    U: Routable,
    K: Eq + Hash + Send + Sync + 'static,
    I: Send + 'static,
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
    Extract: Fn(&U::Message) -> Option<(K, I)> + Send + Sync,
{
    type Plan = IndexedPlan<S, E, G, Out>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let (key, input) = (self.extract)(match_ctx.message)?;
        let idx = self.index.get(&key)?;
        let slot = &self.slots[idx];
        #[cfg(feature = "std")]
        record_indexed_leaf(ctx, groups, &slot.label, slot.handler.handler_name());
        #[cfg(not(feature = "std"))]
        let _ = groups;
        Some(slot.handler.prepare(input, ctx, match_ctx.message))
    }

    fn metadata(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let update_mask = self.meta.interest_mask();
        for slot in &self.slots {
            out.push(RouteDescriptor {
                group_path: groups.clone(),
                stage: dctx.stage.map(ToOwned::to_owned),
                leaf: Some(slot.label.clone()),
                handler: slot.handler.handler_name(),
                update_mask,
                is_opaque: update_mask == ALL_UPDATE_MASK,
                has_guard: dctx.has_guard,
                has_auth: dctx.has_auth,
                layers: dctx.layers,
                is_catch_all: false,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Generic Radix Longest-Prefix Table (`PrefixTable`)
// ---------------------------------------------------------------------------

/// Builder for a compressed radix-trie longest-prefix table.
///
/// Construct via [`crate::router::Router::on_prefixes`]. Each matched handler receives the
/// unmatched trailing suffix as a `String`.
pub struct PrefixTable<S, E, D, G, U: Routable, Out, Extract> {
    extract: Extract,
    tree: PrefixTree<usize>,
    slots: Vec<RouteSlot<S, E, D, G, U, String, Out>>,
    meta: PluginMeta,
}

impl<S, E, D, G, U, Out, Extract> PrefixTable<S, E, D, G, U, Out, Extract>
where
    U: Routable,
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
    Extract: for<'m> Fn(&'m U::Message) -> Option<&'m str> + Send + Sync,
{
    pub(super) fn new(extract: Extract) -> Self {
        Self {
            extract,
            tree: PrefixTree::new(),
            slots: Vec::new(),
            meta: PluginMeta::opaque(),
        }
    }

    /// Override static [`PluginMeta`].
    #[must_use]
    pub fn with_metadata(mut self, meta: PluginMeta) -> Self {
        self.meta = meta;
        self
    }

    /// Register `handler` for `prefix`. The handler receives the suffix following `prefix`.
    #[must_use]
    pub fn on<H, A, M: 'static>(mut self, prefix: impl AsRef<str>, handler: H) -> Self
    where
        H: RouteHandler<String, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, U> + 'static,
    {
        let p = prefix.as_ref();
        let idx = self.slots.len();
        self.slots.push(RouteSlot {
            label: p.to_owned(),
            handler: Box::new(ConcreteRoute::<H, String, A, M> {
                handler: Stored::from(handler),
                marker: PhantomData,
            }),
        });
        let _ = self.tree.insert(p, idx);
        self
    }
}

impl<S, E, D, G, U, Out, Extract> Select<S, E, D, G, U, Out>
    for PrefixTable<S, E, D, G, U, Out, Extract>
where
    U: Routable,
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
    Extract: for<'m> Fn(&'m U::Message) -> Option<&'m str> + Send + Sync,
{
    type Plan = IndexedPlan<S, E, G, Out>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let raw = (self.extract)(match_ctx.message)?;
        let (&idx, suffix) = self.tree.match_prefix(raw)?;
        let slot = &self.slots[idx];
        #[cfg(feature = "std")]
        record_indexed_leaf(ctx, groups, &slot.label, slot.handler.handler_name());
        #[cfg(not(feature = "std"))]
        let _ = groups;
        Some(
            slot.handler
                .prepare(suffix.to_owned(), ctx, match_ctx.message),
        )
    }

    fn metadata(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let update_mask = self.meta.interest_mask();
        for slot in &self.slots {
            out.push(RouteDescriptor {
                group_path: groups.clone(),
                stage: dctx.stage.map(ToOwned::to_owned),
                leaf: Some(slot.label.clone()),
                handler: slot.handler.handler_name(),
                update_mask,
                is_opaque: update_mask == ALL_UPDATE_MASK,
                has_guard: dctx.has_guard,
                has_auth: dctx.has_auth,
                layers: dctx.layers,
                is_catch_all: false,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Parameterized URL / Path Radix Table (`PathTable`)
// ---------------------------------------------------------------------------

/// Builder for a parameterized radix-tree path table (`/users/{id}/orders/{oid}`).
///
/// Construct via [`crate::router::Router::on_paths`]. Each matched handler receives
/// [`PathParams`] containing the captured route parameters.
pub struct PathTable<S, E, D, G, U: Routable, Out, Extract> {
    extract: Extract,
    router: PathRouter<usize>,
    slots: Vec<RouteSlot<S, E, D, G, U, PathParams, Out>>,
    meta: PluginMeta,
}

impl<S, E, D, G, U, Out, Extract> PathTable<S, E, D, G, U, Out, Extract>
where
    U: Routable,
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
    Extract: for<'m> Fn(&'m U::Message) -> Option<&'m str> + Send + Sync,
{
    pub(super) fn new(extract: Extract) -> Self {
        Self {
            extract,
            router: PathRouter::new(),
            slots: Vec::new(),
            meta: PluginMeta::opaque(),
        }
    }

    /// Override static [`PluginMeta`].
    #[must_use]
    pub fn with_metadata(mut self, meta: PluginMeta) -> Self {
        self.meta = meta;
        self
    }

    /// Register `handler` for `pattern` (for example `"/users/{id}/orders/{oid}"`).
    ///
    /// # Panics
    /// Panics if `pattern` is malformed. Use [`Self::try_on`] when registering dynamic patterns.
    #[must_use]
    pub fn on<H, A, M: 'static>(self, pattern: impl AsRef<str>, handler: H) -> Self
    where
        H: RouteHandler<PathParams, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, U> + 'static,
    {
        let pat = pattern.as_ref();
        self.try_on(pat, handler)
            .unwrap_or_else(|err| panic!("invalid route pattern {pat:?}: {err}"))
    }

    /// Fallible sibling of [`Self::on`] validating `pattern` without panicking.
    ///
    /// # Errors
    /// Returns [`PathPatternError`] if `pattern` has an empty parameter, duplicate parameter
    /// name, or a non-terminal wildcard segment.
    pub fn try_on<H, A, M: 'static>(
        mut self,
        pattern: impl AsRef<str>,
        handler: H,
    ) -> Result<Self, PathPatternError>
    where
        H: RouteHandler<PathParams, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, U> + 'static,
    {
        let pat = pattern.as_ref();
        let idx = self.slots.len();
        let _ = self.router.insert(pat, idx)?;
        self.slots.push(RouteSlot {
            label: pat.to_owned(),
            handler: Box::new(ConcreteRoute::<H, PathParams, A, M> {
                handler: Stored::from(handler),
                marker: PhantomData,
            }),
        });
        Ok(self)
    }
}

impl<S, E, D, G, U, Out, Extract> Select<S, E, D, G, U, Out>
    for PathTable<S, E, D, G, U, Out, Extract>
where
    U: Routable,
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
    Extract: for<'m> Fn(&'m U::Message) -> Option<&'m str> + Send + Sync,
{
    type Plan = IndexedPlan<S, E, G, Out>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, U>,
        match_ctx: &MatchContext<'_, U>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let path = (self.extract)(match_ctx.message)?;
        let (&idx, params) = self.router.match_path(path)?;
        let slot = &self.slots[idx];
        #[cfg(feature = "std")]
        record_indexed_leaf(ctx, groups, &slot.label, slot.handler.handler_name());
        #[cfg(not(feature = "std"))]
        let _ = groups;
        Some(slot.handler.prepare(params, ctx, match_ctx.message))
    }

    fn metadata(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let update_mask = self.meta.interest_mask();
        for slot in &self.slots {
            out.push(RouteDescriptor {
                group_path: groups.clone(),
                stage: dctx.stage.map(ToOwned::to_owned),
                leaf: Some(slot.label.clone()),
                handler: slot.handler.handler_name(),
                update_mask,
                is_opaque: update_mask == ALL_UPDATE_MASK,
                has_guard: dctx.has_guard,
                has_auth: dctx.has_auth,
                layers: dctx.layers,
                is_catch_all: false,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Telegram O(1) Command Table & Radix Callback-Prefix Table
// ---------------------------------------------------------------------------

/// `O(1)` case-insensitive Telegram slash-command dispatch table with constant `Future` size.
///
/// Construct via [`crate::router::Router::on_commands`]. Parses the leading command once,
/// performs zero-allocation ASCII-lowercased hash lookup, respects `@bot` targeting, and
/// exports menu descriptions into [`PluginMeta`].
#[cfg(feature = "telegram")]
pub struct CommandTable<S, E, D, G, Out> {
    index: AsciiCommandIndex,
    slots: Vec<RouteSlot<S, E, D, G, Update, Command, Out>>,
    bot_username: Option<String>,
    meta: PluginMeta,
}

#[cfg(feature = "telegram")]
impl<S, E, D, G, Out> CommandTable<S, E, D, G, Out>
where
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
{
    pub(super) fn new() -> Self {
        Self {
            index: AsciiCommandIndex::new(),
            slots: Vec::new(),
            bot_username: None,
            meta: PluginMeta::for_kind(UpdateKind::Message),
        }
    }

    /// Require explicit `/cmd@username` targeting when a bot mention is present.
    #[must_use]
    pub fn for_bot(mut self, username: impl AsRef<str>) -> Self {
        let raw = username.as_ref();
        self.bot_username = Some(raw.strip_prefix('@').unwrap_or(raw).to_owned());
        self
    }

    /// Register `handler` for command `name` (with or without leading `/`).
    #[must_use]
    pub fn on<H, A, M: 'static>(mut self, name: &str, handler: H) -> Self
    where
        H: RouteHandler<Command, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, Update> + 'static,
    {
        let normalized = name.strip_prefix('/').unwrap_or(name);
        let idx = self.slots.len();
        self.slots.push(RouteSlot {
            label: normalized.to_owned(),
            handler: Box::new(ConcreteRoute::<H, Command, A, M> {
                handler: Stored::from(handler),
                marker: PhantomData,
            }),
        });
        self.index.insert(normalized, idx);
        self
    }

    /// Register `handler` for `name` with a Telegram menu description for `setMyCommands`.
    #[must_use]
    pub fn on_described<H, A, M: 'static>(
        mut self,
        name: &str,
        description: impl AsRef<str>,
        handler: H,
    ) -> Self
    where
        H: RouteHandler<Command, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, Update> + 'static,
    {
        let normalized = name.strip_prefix('/').unwrap_or(name);
        self.meta = self
            .meta
            .with_command(CommandSpec::from_raw(normalized, description.as_ref()));
        self.on(normalized, handler)
    }

    /// Register `handler` for multiple command aliases sharing one handler slot.
    #[must_use]
    pub fn on_aliases<'a, H, A, M: 'static>(
        mut self,
        aliases: impl IntoIterator<Item = &'a str>,
        handler: H,
    ) -> Self
    where
        H: RouteHandler<Command, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, Update> + 'static,
    {
        let mut iter = aliases.into_iter();
        let Some(primary) = iter.next() else {
            return self;
        };
        let primary_norm = primary.strip_prefix('/').unwrap_or(primary);
        let idx = self.slots.len();
        self.slots.push(RouteSlot {
            label: primary_norm.to_owned(),
            handler: Box::new(ConcreteRoute::<H, Command, A, M> {
                handler: Stored::from(handler),
                marker: PhantomData,
            }),
        });
        self.index.insert(primary_norm, idx);
        for alias in iter {
            self.index.insert(alias, idx);
        }
        self
    }
}

#[cfg(feature = "telegram")]
impl<S, E, D, G, Out> Select<S, E, D, G, Update, Out> for CommandTable<S, E, D, G, Out>
where
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
{
    type Plan = IndexedPlan<S, E, G, Out>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, Update>,
        match_ctx: &MatchContext<'_, Update>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let parsed = match_ctx.parsed_command()?;
        if !matches_scoped_bot(parsed.bot_username, self.bot_username.as_deref(), match_ctx) {
            return None;
        }
        let idx = self.index.get(parsed.name)?;
        let slot = &self.slots[idx];
        #[cfg(feature = "std")]
        record_indexed_leaf(ctx, groups, &slot.label, slot.handler.handler_name());
        #[cfg(not(feature = "std"))]
        let _ = groups;
        let cmd = Command {
            args: parsed.args.to_owned(),
        };
        Some(slot.handler.prepare(cmd, ctx, match_ctx.message))
    }

    fn metadata(&self) -> PluginMeta {
        self.meta.clone()
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let update_mask = self.meta.interest_mask();
        for slot in &self.slots {
            out.push(RouteDescriptor {
                group_path: groups.clone(),
                stage: dctx.stage.map(ToOwned::to_owned),
                leaf: Some(slot.label.clone()),
                handler: slot.handler.handler_name(),
                update_mask,
                is_opaque: false,
                has_guard: dctx.has_guard,
                has_auth: dctx.has_auth,
                layers: dctx.layers,
                is_catch_all: false,
            });
        }
    }
}

/// Radix-indexed Telegram `callback_query` prefix dispatch table with constant `Future` size.
///
/// Construct via [`crate::router::Router::on_callback_prefixes`]. Resolves the longest
/// registered prefix in `O(data.len())` with zero allocations and passes `Callback<String>`
/// containing the stripped suffix to the selected handler.
#[cfg(feature = "telegram")]
type CallbackSlots<S, E, D, G, Out> = Vec<RouteSlot<S, E, D, G, Update, Callback<String>, Out>>;

/// Indexed callback-data prefix dispatch table routing matching prefixes in `O(len)` via
/// [`PrefixTree`].
#[cfg(feature = "telegram")]
pub struct CallbackPrefixTable<S, E, D, G, Out> {
    tree: PrefixTree<usize>,
    slots: CallbackSlots<S, E, D, G, Out>,
}

#[cfg(feature = "telegram")]
impl<S, E, D, G, Out> CallbackPrefixTable<S, E, D, G, Out>
where
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
{
    pub(super) fn new() -> Self {
        Self {
            tree: PrefixTree::new(),
            slots: Vec::new(),
        }
    }

    /// Register `handler` for callback data starting with `prefix`.
    #[must_use]
    pub fn on<H, A, M: 'static>(mut self, prefix: impl AsRef<str>, handler: H) -> Self
    where
        H: RouteHandler<Callback<String>, G, A, M, S, E, Out> + 'static,
        Stored<H>: Clone + Send + Sync + 'static,
        A: FromContext<S, D, Update> + 'static,
    {
        let p = prefix.as_ref();
        let idx = self.slots.len();
        self.slots.push(RouteSlot {
            label: p.to_owned(),
            handler: Box::new(ConcreteRoute::<H, Callback<String>, A, M> {
                handler: Stored::from(handler),
                marker: PhantomData,
            }),
        });
        let _ = self.tree.insert(p, idx);
        self
    }
}

#[cfg(feature = "telegram")]
impl<S, E, D, G, Out> Select<S, E, D, G, Update, Out> for CallbackPrefixTable<S, E, D, G, Out>
where
    G: Send + 'static,
    S: 'static,
    E: 'static,
    Out: 'static,
{
    type Plan = IndexedPlan<S, E, G, Out>;

    #[inline]
    fn select<'a>(
        &'a self,
        ctx: &Context<'_, S, D, Update>,
        match_ctx: &MatchContext<'_, Update>,
        groups: &mut GroupStack<'a>,
    ) -> Option<Self::Plan> {
        let query = match_ctx.message.callback_query.as_deref()?;
        let data = query.data.as_deref()?;
        let (&idx, suffix) = self.tree.match_prefix(data)?;
        let slot = &self.slots[idx];
        #[cfg(feature = "std")]
        record_indexed_leaf(ctx, groups, &slot.label, slot.handler.handler_name());
        #[cfg(not(feature = "std"))]
        let _ = groups;
        let payload = Callback {
            query: query.clone(),
            data: suffix.to_owned(),
        };
        Some(slot.handler.prepare(payload, ctx, match_ctx.message))
    }

    fn metadata(&self) -> PluginMeta {
        PluginMeta::for_kind(UpdateKind::CallbackQuery)
    }

    fn describe(
        &self,
        groups: &mut Vec<String>,
        dctx: DescribeCtx<'_>,
        out: &mut Vec<RouteDescriptor>,
    ) {
        let update_mask = PluginMeta::for_kind(UpdateKind::CallbackQuery).interest_mask();
        for slot in &self.slots {
            out.push(RouteDescriptor {
                group_path: groups.clone(),
                stage: dctx.stage.map(ToOwned::to_owned),
                leaf: Some(slot.label.clone()),
                handler: slot.handler.handler_name(),
                update_mask,
                is_opaque: false,
                has_guard: dctx.has_guard,
                has_auth: dctx.has_auth,
                layers: dctx.layers,
                is_catch_all: false,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use alloc::format;
    use alloc::string::{String, ToString};
    use core::convert::Infallible;
    use core::future::Future;
    use core::mem::size_of_val;
    use core::pin::pin;
    use core::task::{Context as TaskContext, Poll, Waker};

    use crate::bot::{Bot, Change, Program};
    use crate::router::{Access, Grant, PathParams, Routable, Router, State};

    struct HttpReq {
        method: &'static str,
        path: String,
    }

    impl Routable for HttpReq {
        type Message = Self;
        fn message(&self) -> Option<&Self> {
            Some(self)
        }
    }

    fn poll_ready<F: Future>(fut: F) -> F::Output {
        let mut cx = TaskContext::from_waker(Waker::noop());
        match pin!(fut).poll(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("expected immediate ready future"),
        }
    }

    #[test]
    fn indexed_keyed_prefix_and_path_tables_dispatch_with_constant_future_size() {
        async fn get_health(_: PathParams) -> Result<Change<u64, String>, Infallible> {
            Ok(Change::Reply(String::from("ok")))
        }
        async fn get_order(
            params: PathParams,
            State(cur): State<u64>,
        ) -> Result<Change<u64, String>, Infallible> {
            let id = params.get("id").unwrap_or("");
            let oid = params.get("oid").unwrap_or("");
            Ok(Change::SetAndReply(
                cur + 1,
                format!("user={id},order={oid}"),
            ))
        }
        async fn get_static(params: PathParams) -> Result<Change<u64, String>, Infallible> {
            Ok(Change::Reply(params.get("file").unwrap_or("").to_string()))
        }
        async fn keyed_method(path: String) -> Result<Change<u64, String>, Infallible> {
            Ok(Change::Reply(format!("DELETE:{path}")))
        }
        async fn prefix_api(rest: String) -> Result<Change<u64, String>, Infallible> {
            Ok(Change::Reply(format!("api:{rest}")))
        }

        let small = Bot::new(()).plugin(Router::for_event().on_paths(
            |req: &HttpReq| (req.method == "GET").then_some(req.path.as_str()),
            |t| {
                t.on("/health", get_health)
                    .on("/users/{id}/orders/{oid}", get_order)
                    .on("/static/*file", get_static)
            },
        ));

        let req_order = HttpReq {
            method: "GET",
            path: String::from("/users/42/orders/99"),
        };
        let req_static = HttpReq {
            method: "GET",
            path: String::from("/static/assets/logo.svg"),
        };
        let req_miss = HttpReq {
            method: "POST",
            path: String::from("/health"),
        };

        assert_eq!(
            poll_ready(small.dispatch(&10, &req_order)),
            Ok(Change::SetAndReply(11, String::from("user=42,order=99")))
        );
        assert_eq!(
            poll_ready(small.dispatch(&10, &req_static)),
            Ok(Change::Reply(String::from("assets/logo.svg")))
        );
        assert_eq!(poll_ready(small.dispatch(&10, &req_miss)), Ok(Change::Pass));

        // 64 routes in a single PathTable have the EXACT same Future size as 3 routes!
        let large = Bot::new(()).plugin(Router::for_event().on_paths(
            |req: &HttpReq| (req.method == "GET").then_some(req.path.as_str()),
            |mut t| {
                for i in 0..64_usize {
                    let pat = format!("/v1/r{i:02}/{{id}}");
                    t = t.on(pat, get_health);
                }
                t
            },
        ));
        let small_fut_size = size_of_val(&small.dispatch(&0, &req_order));
        let large_fut_size = size_of_val(&large.dispatch(&0, &req_order));
        assert_eq!(small_fut_size, large_fut_size);

        // Keyed + prefix tables compose inside one Router.
        let combo = Bot::new(()).plugin(
            Router::for_event()
                .on_keyed(
                    |req: &HttpReq| Some((req.method, req.path.clone())),
                    |t| t.on("DELETE", keyed_method),
                )
                .on_prefixes(
                    |req: &HttpReq| Some(req.path.as_str()),
                    |t| t.on("/api/v2/", prefix_api),
                ),
        );
        let del_req = HttpReq {
            method: "DELETE",
            path: String::from("/items/7"),
        };
        assert_eq!(
            poll_ready(combo.dispatch(&0, &del_req)),
            Ok(Change::Reply(String::from("DELETE:/items/7")))
        );
        let api_req = HttpReq {
            method: "GET",
            path: String::from("/api/v2/status"),
        };
        assert_eq!(
            poll_ready(combo.dispatch(&0, &api_req)),
            Ok(Change::Reply(String::from("api:status")))
        );
    }

    #[test]
    fn indexed_table_works_with_authorize_grants() {
        struct Admin;

        async fn check_admin(
            State(is_admin): State<bool>,
        ) -> Result<Access<Admin, &'static str>, Infallible> {
            if is_admin {
                Ok(Access::Allow(Admin))
            } else {
                Ok(Access::Deny("forbidden"))
            }
        }
        async fn denied(reason: &'static str) -> Result<Change<bool, &'static str>, Infallible> {
            Ok(Change::Reply(reason))
        }
        async fn purge(
            _: PathParams,
            _grant: Grant<Admin>,
        ) -> Result<Change<bool, &'static str>, Infallible> {
            Ok(Change::Reply("purged"))
        }

        let app = Bot::new(()).plugin(
            Router::for_event()
                .on_paths(
                    |req: &HttpReq| Some(req.path.as_str()),
                    |t| t.on("/admin/purge", purge),
                )
                .authorize(check_admin, denied),
        );
        let req = HttpReq {
            method: "POST",
            path: String::from("/admin/purge"),
        };
        assert_eq!(
            poll_ready(app.dispatch(&false, &req)),
            Ok(Change::Reply("forbidden"))
        );
        assert_eq!(
            poll_ready(app.dispatch(&true, &req)),
            Ok(Change::Reply("purged"))
        );
    }

    #[cfg(feature = "telegram")]
    #[test]
    fn command_table_and_callback_prefix_table_index_and_export_metadata() {
        use crate::bot::Plugin;
        use crate::router::{Callback, Command};

        async fn handle_cmd(
            Command { args }: Command,
            State(cur): State<u64>,
        ) -> Result<Change<u64>, Infallible> {
            Ok(Change::Set(cur + args.len() as u64 + 1))
        }
        async fn handle_cb(
            cb: Callback<String>,
            State(cur): State<u64>,
        ) -> Result<Change<u64>, Infallible> {
            Ok(Change::Set(cur + cb.data.len() as u64 + 10))
        }

        let router = Router::<u64, Infallible, ()>::new()
            .on_commands(|t| {
                t.on_described("start", "Start bot", handle_cmd)
                    .on_aliases(["help", "h"], handle_cmd)
            })
            .on_callback_prefixes(|t| t.on("order:", handle_cb).on("order:pay:", handle_cb));

        let meta = router.metadata();
        assert_eq!(meta.commands.len(), 1);
        assert_eq!(meta.commands[0].command, "start");
        let topo = router.topology();
        assert_eq!(topo.routes.len(), 4);

        // Verify case-insensitive command lookup index directly.
        let mut idx = super::AsciiCommandIndex::new();
        idx.insert("/Start", 0);
        idx.insert("help", 1);
        idx.insert("h", 1);
        assert_eq!(idx.get("start"), Some(0));
        assert_eq!(idx.get("START"), Some(0));
        assert_eq!(idx.get("H"), Some(1));
        assert_eq!(idx.get("unknown"), None);
    }
}
