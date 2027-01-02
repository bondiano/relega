//! Static assembly-time plugin metadata: `allowed_updates` inference and command catalogs.
//!
//! Metadata is collected once while assembling plugins or starting an intake driver.
//! Regular static dispatch never traverses this metadata on incoming updates.

#[cfg(feature = "telegram")]
use alloc::borrow::ToOwned;
#[cfg(feature = "telegram")]
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use crate::domain::{DomainContract, EffectClass};

/// Bitmask representing interest in every possible event (opaque or non-Telegram).
pub const ALL_UPDATE_MASK: u64 = u64::MAX;

/// Bit reserved for unknown/unrecognized Telegram update kinds.
pub const UNKNOWN_UPDATE_BIT: u64 = 1_u64 << 62;

/// Map one Telegram [`UpdateKind`] to a unique single-bit mask (`0..=28`) for O(1) subtree pruning.
#[cfg(feature = "telegram")]
#[must_use]
pub const fn update_kind_bit(kind: UpdateKind) -> u64 {
    match kind {
        UpdateKind::Message => 1_u64 << 0,
        UpdateKind::EditedMessage => 1_u64 << 1,
        UpdateKind::ChannelPost => 1_u64 << 2,
        UpdateKind::EditedChannelPost => 1_u64 << 3,
        UpdateKind::BusinessConnection => 1_u64 << 4,
        UpdateKind::BusinessMessage => 1_u64 << 5,
        UpdateKind::EditedBusinessMessage => 1_u64 << 6,
        UpdateKind::DeletedBusinessMessages => 1_u64 << 7,
        UpdateKind::GuestMessage => 1_u64 << 8,
        UpdateKind::MessageReaction => 1_u64 << 9,
        UpdateKind::MessageReactionCount => 1_u64 << 10,
        UpdateKind::InlineQuery => 1_u64 << 11,
        UpdateKind::ChosenInlineResult => 1_u64 << 12,
        UpdateKind::CallbackQuery => 1_u64 << 13,
        UpdateKind::WidgetQuery => 1_u64 << 14,
        UpdateKind::SharedWidgetQuery => 1_u64 << 15,
        UpdateKind::ShippingQuery => 1_u64 << 16,
        UpdateKind::PreCheckoutQuery => 1_u64 << 17,
        UpdateKind::PurchasedPaidMedia => 1_u64 << 18,
        UpdateKind::Poll => 1_u64 << 19,
        UpdateKind::PollAnswer => 1_u64 << 20,
        UpdateKind::MyChatMember => 1_u64 << 21,
        UpdateKind::ChatMember => 1_u64 << 22,
        UpdateKind::ChatJoinRequest => 1_u64 << 23,
        UpdateKind::ChatBoost => 1_u64 << 24,
        UpdateKind::RemovedChatBoost => 1_u64 << 25,
        UpdateKind::ManagedBot => 1_u64 << 26,
        UpdateKind::Subscription => 1_u64 << 27,
        UpdateKind::StoppedMessageGeneration => 1_u64 << 28,
        _ => UNKNOWN_UPDATE_BIT,
    }
}

/// Static declaration-order descriptor of one leaf route inside an assembled program.
#[expect(
    clippy::struct_excessive_bools,
    reason = "flat diagnostic flags mirror static route descriptor attributes"
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteDescriptor {
    /// Outermost-to-innermost named groups enclosing this route.
    pub group_path: Vec<String>,
    /// Optional scene stage name guarding this route (if enclosed by `.in_stage(...)`).
    pub stage: Option<String>,
    /// Optional matcher or explicit `.on_named(...)` label.
    pub leaf: Option<String>,
    /// Rust type name of the registered handler function.
    pub handler: &'static str,
    /// Bitmask of event kinds accepted by this route (`ALL_UPDATE_MASK` when opaque).
    pub update_mask: u64,
    /// True when the matcher is opaque (e.g. `fallback`, custom closure, or `text` wildcard).
    pub is_opaque: bool,
    /// True when this route is enclosed by one or more `.run_if(...)` guards.
    pub has_guard: bool,
    /// True when this route is enclosed by `.authorize(...)`.
    pub has_auth: bool,
    /// Number of middleware `.layer(...)` wrappers enclosing this route.
    pub layers: usize,
    /// True when this route matches any update of its kind without narrower filtering (catch-all).
    pub is_catch_all: bool,
}

impl RouteDescriptor {
    /// Join group path and optional leaf label with `/`.
    #[must_use]
    pub fn path(&self) -> String {
        let mut out = self.group_path.join("/");
        if let Some(leaf) = &self.leaf {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(leaf);
        }
        out
    }
}

/// Static warning reported when an earlier catch-all route may shadow a later route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowWarning {
    /// Zero-based declaration index of the broader earlier route.
    pub earlier_index: usize,
    /// Path or handler label of the earlier route.
    pub earlier_path: String,
    /// Zero-based declaration index of the shadowed later route.
    pub shadowed_index: usize,
    /// Path or handler label of the shadowed route.
    pub shadowed_path: String,
    /// Short human-readable explanation of why shadowing occurs.
    pub reason: String,
}

/// Static assembly-time route topology collected from a [`crate::bot::Program`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgramTopology {
    /// Routes in exact declaration / evaluation order.
    pub routes: Vec<RouteDescriptor>,
}

impl ProgramTopology {
    /// Create an empty topology.
    #[must_use]
    pub const fn empty() -> Self {
        Self { routes: Vec::new() }
    }

    /// Append another topology preserving declaration order.
    pub fn extend(&mut self, other: Self) {
        self.routes.extend(other.routes);
    }

    /// Detect routes that are statically shadowed by an earlier unguarded catch-all route.
    #[must_use]
    pub fn shadowed_routes(&self) -> Vec<ShadowWarning> {
        let mut warnings = Vec::new();
        for (idx, later) in self.routes.iter().enumerate() {
            for (prev_idx, earlier) in self.routes[..idx].iter().enumerate() {
                if !earlier.is_catch_all || earlier.has_guard {
                    continue;
                }
                let stage_covers = earlier.stage.is_none() || earlier.stage == later.stage;
                let mask_covers = earlier.is_opaque
                    || (later.update_mask != 0
                        && (earlier.update_mask & later.update_mask) == later.update_mask);
                if stage_covers && mask_covers {
                    let earlier_label = {
                        let p = earlier.path();
                        if p.is_empty() {
                            String::from(earlier.handler)
                        } else {
                            p
                        }
                    };
                    let later_label = {
                        let p = later.path();
                        if p.is_empty() {
                            String::from(later.handler)
                        } else {
                            p
                        }
                    };
                    let reason = if earlier.is_opaque {
                        String::from("preceded by an unguarded opaque catch-all route")
                    } else {
                        String::from(
                            "preceded by an unguarded broader route covering the same update kind and stage",
                        )
                    };
                    warnings.push(ShadowWarning {
                        earlier_index: prev_idx,
                        earlier_path: earlier_label,
                        shadowed_index: idx,
                        shadowed_path: later_label,
                        reason,
                    });
                    break;
                }
            }
        }
        warnings
    }
}

// ============================================================================
// X02: Telegram-independent Application Metadata (Owners, Commands, Events,
// Effects, ProgramTopology Routes, and Explicit Dynamic Edge Markers)
// ============================================================================

/// Static vs dynamic resolution marker for application routes and dependency edges (`X02`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EdgeResolution {
    /// Statically resolved at assembly/compile time.
    Static,
    /// Dynamically resolved or opaque at runtime; carries an explicit diagnostic reason.
    Dynamic {
        /// Human-readable reason why static resolution is incomplete.
        reason: String,
    },
}

impl EdgeResolution {
    /// Construct an explicit dynamic resolution marker.
    #[must_use]
    pub fn dynamic(reason: impl Into<String>) -> Self {
        Self::Dynamic {
            reason: reason.into(),
        }
    }

    /// True when this edge or route could not be statically resolved.
    #[must_use]
    pub const fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic { .. })
    }
}

/// Provenance of an edge in [`AppMetadata`] (separates declared contracts, code-extracted
/// topology, and trace-observed runtime edges).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EdgeOrigin {
    /// Explicitly declared by a [`DomainContract`] or application manifest.
    Declared,
    /// Statically extracted from [`ProgramTopology`] or Rust assembly metadata.
    Extracted,
    /// Observed dynamically from runtime execution traces or Observer snapshots.
    Observed,
}

impl EdgeOrigin {
    /// Stable lowercase wire label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Declared => "declared",
            Self::Extracted => "extracted",
            Self::Observed => "observed",
        }
    }
}

/// Telegram-independent metadata describing one authoritative state owner (aggregate family).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct OwnerMetadata {
    /// Stable aggregate / domain name (e.g. `"support.case"` or `"booking.room"`).
    pub name: String,
    /// Exclusive [`crate::domain::Address::namespace`] integer.
    pub namespace: u64,
    /// Authoritative key / single-writer ownership description.
    pub data_owner: String,
    /// Command names handled by this owner.
    pub commands: Vec<String>,
    /// Immutable fact / event names emitted by this owner.
    pub events: Vec<String>,
    /// Allowed post-commit effect classes.
    pub allowed_effects: Vec<String>,
    /// Domain, execution, and data-access invariants.
    pub invariants: Vec<String>,
}

impl OwnerMetadata {
    /// Convert a static `#![no_std]` [`DomainContract`] into owned [`OwnerMetadata`].
    #[must_use]
    pub fn from_contract(contract: &DomainContract) -> Self {
        Self {
            name: String::from(contract.name),
            namespace: contract.namespace,
            data_owner: String::from(contract.data_owner),
            commands: contract.commands.iter().map(|s| String::from(*s)).collect(),
            events: contract.events.iter().map(|s| String::from(*s)).collect(),
            allowed_effects: contract
                .allowed_effects
                .iter()
                .map(|eff| String::from(effect_class_label(*eff)))
                .collect(),
            invariants: contract
                .invariants
                .iter()
                .map(|s| String::from(*s))
                .collect(),
        }
    }

    fn canonicalize(&mut self) {
        self.commands.sort();
        self.commands.dedup();
        self.events.sort();
        self.events.dedup();
        self.allowed_effects.sort();
        self.allowed_effects.dedup();
        self.invariants.sort();
        self.invariants.dedup();
    }
}

const fn effect_class_label(class: EffectClass) -> &'static str {
    match class {
        EffectClass::PureStateOnly => "pure_state_only",
        EffectClass::CommittedOutboxJob => "committed_outbox_job",
        EffectClass::DurableRevisionTimer => "durable_revision_timer",
        EffectClass::DomainFactPublication => "domain_fact_publication",
    }
}

/// Telegram-independent route summary extracted from a [`RouteDescriptor`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RouteMetadata {
    /// Slash-joined route path (or handler name when unnamed).
    pub path: String,
    /// Optional scene stage name.
    pub stage: Option<String>,
    /// Registered Rust handler type name.
    pub handler: String,
    /// Whether enclosed by one or more `.run_if(...)` guards.
    pub has_guard: bool,
    /// Whether enclosed by `.authorize(...)`.
    pub has_auth: bool,
    /// Number of enclosing middleware layers.
    pub layers: usize,
    /// Explicit static vs dynamic resolution marker.
    pub resolution: EdgeResolution,
}

impl RouteMetadata {
    /// Extract transport-independent route metadata from a [`RouteDescriptor`].
    #[must_use]
    pub fn from_descriptor(desc: &RouteDescriptor) -> Self {
        let raw_path = desc.path();
        let path = if raw_path.is_empty() {
            String::from(desc.handler)
        } else {
            raw_path
        };
        let resolution = if desc.is_opaque {
            EdgeResolution::dynamic("opaque_matcher_or_fallback")
        } else if desc.is_catch_all {
            EdgeResolution::dynamic("catch_all_wildcard_route")
        } else {
            EdgeResolution::Static
        };
        Self {
            path,
            stage: desc.stage.clone(),
            handler: String::from(desc.handler),
            has_guard: desc.has_guard,
            has_auth: desc.has_auth,
            layers: desc.layers,
            resolution,
        }
    }
}

/// Directed architectural edge between routes, owners, events, projections, or external effects.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AppEdge {
    /// Source node identifier (e.g. `"route:booking/reserve"`, `"owner:booking.room"`).
    pub from: String,
    /// Target node identifier (e.g. `"owner:booking.room"`, `"effect:durable_revision_timer"`).
    pub to: String,
    /// Semantic relation label (e.g. `"dispatches"`, `"emits"`, `"triggers"`).
    pub label: String,
    /// Provenance of this edge (`Declared`, `Extracted`, or `Observed`).
    pub origin: EdgeOrigin,
    /// Explicit static vs dynamic resolution marker.
    pub resolution: EdgeResolution,
}

/// Transport- and UI-independent architectural description of a Relega application (`X02`).
///
/// Works in `#![no_std]` (`alloc`) with zero Telegram, HTTP, or UI dependencies, and
/// serializes to deterministic, byte-identical canonical JSON regardless of registration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppMetadata {
    /// Schema version of the canonical metadata document (`1`).
    pub schema_version: u32,
    /// Stable application name.
    pub app_name: String,
    /// Authoritative state owners (aggregates).
    pub owners: Vec<OwnerMetadata>,
    /// Extracted routes linked from [`ProgramTopology`].
    pub routes: Vec<RouteMetadata>,
    /// Directed edges connecting routes, owners, events, and effects.
    pub edges: Vec<AppEdge>,
}

impl AppMetadata {
    /// Create an empty [`AppMetadata`] manifest for `app_name`.
    #[must_use]
    pub fn new(app_name: impl Into<String>) -> Self {
        Self {
            schema_version: 1,
            app_name: app_name.into(),
            owners: Vec::new(),
            routes: Vec::new(),
            edges: Vec::new(),
        }
    }

    /// Register a state owner directly.
    #[must_use]
    pub fn with_owner(mut self, owner: OwnerMetadata) -> Self {
        self.owners.push(owner);
        self
    }

    /// Register a [`DomainContract`] as an owner together with its declared command/event/effect
    /// edges.
    #[must_use]
    pub fn with_contract(mut self, contract: &DomainContract) -> Self {
        let owner = OwnerMetadata::from_contract(contract);
        let owner_node = alloc::format!("owner:{}", owner.name);
        for cmd in &owner.commands {
            self.edges.push(AppEdge {
                from: alloc::format!("command:{}:{cmd}", owner.name),
                to: owner_node.clone(),
                label: String::from("handled_by"),
                origin: EdgeOrigin::Declared,
                resolution: EdgeResolution::Static,
            });
        }
        for ev in &owner.events {
            self.edges.push(AppEdge {
                from: owner_node.clone(),
                to: alloc::format!("event:{}:{ev}", owner.name),
                label: String::from("emits"),
                origin: EdgeOrigin::Declared,
                resolution: EdgeResolution::Static,
            });
        }
        for eff in &owner.allowed_effects {
            self.edges.push(AppEdge {
                from: owner_node.clone(),
                to: alloc::format!("effect:{eff}"),
                label: String::from("allows_effect"),
                origin: EdgeOrigin::Declared,
                resolution: EdgeResolution::Static,
            });
        }
        self.owners.push(owner);
        self
    }

    /// Attach extracted routes from [`ProgramTopology`], preserving explicit dynamic markers for
    /// opaque or catch-all matchers.
    #[must_use]
    pub fn with_topology(mut self, topology: &ProgramTopology) -> Self {
        for desc in &topology.routes {
            let route = RouteMetadata::from_descriptor(desc);
            self.edges.push(AppEdge {
                from: alloc::format!("route:{}", route.path),
                to: alloc::format!("handler:{}", route.handler),
                label: String::from("routes_to"),
                origin: EdgeOrigin::Extracted,
                resolution: route.resolution.clone(),
            });
            self.routes.push(route);
        }
        self
    }

    /// Add an explicit architectural edge (static or dynamic).
    #[must_use]
    pub fn with_edge(mut self, edge: AppEdge) -> Self {
        self.edges.push(edge);
        self
    }

    /// Add an explicitly marked dynamic edge whose target or condition is only resolved at runtime.
    #[must_use]
    pub fn with_dynamic_edge(
        self,
        from: impl Into<String>,
        to: impl Into<String>,
        label: impl Into<String>,
        origin: EdgeOrigin,
        reason: impl Into<String>,
    ) -> Self {
        self.with_edge(AppEdge {
            from: from.into(),
            to: to.into(),
            label: label.into(),
            origin,
            resolution: EdgeResolution::dynamic(reason),
        })
    }

    /// Sort and deduplicate all owners, nested specs, routes, and edges into canonical order.
    pub fn canonicalize(&mut self) {
        for owner in &mut self.owners {
            owner.canonicalize();
        }
        self.owners
            .sort_by(|a, b| (a.namespace, &a.name).cmp(&(b.namespace, &b.name)));
        self.owners.dedup();
        self.routes.sort();
        self.routes.dedup();
        self.edges.sort();
        self.edges.dedup();
    }

    /// Return a canonically sorted and deduplicated copy of this metadata.
    #[must_use]
    pub fn canonicalized(&self) -> Self {
        let mut copy = self.clone();
        copy.canonicalize();
        copy
    }

    /// Return all routes explicitly marked as dynamic/opaque.
    #[must_use]
    pub fn dynamic_routes(&self) -> Vec<&RouteMetadata> {
        self.routes
            .iter()
            .filter(|r| r.resolution.is_dynamic())
            .collect()
    }

    /// Return all edges explicitly marked as dynamic/unresolved.
    #[must_use]
    pub fn dynamic_edges(&self) -> Vec<&AppEdge> {
        self.edges
            .iter()
            .filter(|e| e.resolution.is_dynamic())
            .collect()
    }

    /// Serialize this metadata to deterministic, canonically ordered JSON (works in `#![no_std]`).
    #[must_use]
    pub fn to_canonical_json(&self) -> String {
        let canon = self.canonicalized();
        let mut out = String::new();
        out.push_str("{\"app_name\":");
        push_json_str(&mut out, &canon.app_name);
        out.push_str(",\"edges\":[");
        for (i, edge) in canon.edges.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"from\":");
            push_json_str(&mut out, &edge.from);
            out.push_str(",\"label\":");
            push_json_str(&mut out, &edge.label);
            out.push_str(",\"origin\":");
            push_json_str(&mut out, edge.origin.as_str());
            out.push_str(",\"resolution\":");
            push_json_resolution(&mut out, &edge.resolution);
            out.push_str(",\"to\":");
            push_json_str(&mut out, &edge.to);
            out.push('}');
        }
        out.push_str("],\"owners\":[");
        for (i, owner) in canon.owners.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"allowed_effects\":");
            push_json_str_list(&mut out, &owner.allowed_effects);
            out.push_str(",\"commands\":");
            push_json_str_list(&mut out, &owner.commands);
            out.push_str(",\"data_owner\":");
            push_json_str(&mut out, &owner.data_owner);
            out.push_str(",\"events\":");
            push_json_str_list(&mut out, &owner.events);
            out.push_str(",\"invariants\":");
            push_json_str_list(&mut out, &owner.invariants);
            out.push_str(",\"name\":");
            push_json_str(&mut out, &owner.name);
            let _ = write!(out, ",\"namespace\":{}}}", owner.namespace);
        }
        out.push_str("],\"routes\":[");
        for (i, route) in canon.routes.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"handler\":");
            push_json_str(&mut out, &route.handler);
            let _ = write!(
                out,
                ",\"has_auth\":{},\"has_guard\":{},\"layers\":{},\"path\":",
                route.has_auth, route.has_guard, route.layers
            );
            push_json_str(&mut out, &route.path);
            out.push_str(",\"resolution\":");
            push_json_resolution(&mut out, &route.resolution);
            out.push_str(",\"stage\":");
            match &route.stage {
                Some(stage) => push_json_str(&mut out, stage),
                None => out.push_str("null"),
            }
            out.push('}');
        }
        let _ = write!(out, "],\"schema_version\":{}}}", canon.schema_version);
        out
    }
}

fn push_json_resolution(out: &mut String, res: &EdgeResolution) {
    match res {
        EdgeResolution::Static => out.push_str("{\"kind\":\"static\"}"),
        EdgeResolution::Dynamic { reason } => {
            out.push_str("{\"kind\":\"dynamic\",\"reason\":");
            push_json_str(out, reason);
            out.push('}');
        }
    }
}

fn push_json_str_list(out: &mut String, items: &[String]) {
    out.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        push_json_str(out, item);
    }
    out.push(']');
}

fn push_json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(feature = "telegram")]
use relega_telegram_types::model::{BotCommand, BotCommandScope};
#[cfg(feature = "telegram")]
use relega_telegram_types::update_info::UpdateKind;
#[cfg(feature = "telegram")]
use thiserror::Error;

/// Telegram's maximum number of commands accepted in one `setMyCommands` request.
#[cfg(feature = "telegram")]
pub const MAX_BOT_COMMANDS: usize = 100;

/// Telegram's maximum character length for one `BotCommand.description`.
#[cfg(feature = "telegram")]
pub const MAX_COMMAND_DESCRIPTION_CHARS: usize = 256;

/// Returns `true` for Telegram update kinds that are **excluded** when `allowed_updates: []`
/// is sent and must be explicitly requested to be delivered (`chat_member`, `message_reaction`,
/// `message_reaction_count`).
#[cfg(feature = "telegram")]
#[must_use]
pub const fn is_telegram_opt_in_update(kind: UpdateKind) -> bool {
    matches!(
        kind,
        UpdateKind::ChatMember | UpdateKind::MessageReaction | UpdateKind::MessageReactionCount
    )
}

/// Static summary of which Telegram update kinds a plugin branch may inspect.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateInterest {
    /// Empty branch contributing no subscription requirement.
    #[default]
    Empty,
    /// Statically known set of Telegram update kinds.
    Kinds(BTreeSet<UpdateKind>),
    /// Opaque custom, fallback, filtered, or unknown matcher disabling automatic narrowing.
    Opaque,
}

#[cfg(feature = "telegram")]
impl UpdateInterest {
    /// Interest in a single statically known [`UpdateKind`].
    #[must_use]
    pub fn single(kind: UpdateKind) -> Self {
        let mut set = BTreeSet::new();
        set.insert(kind);
        Self::Kinds(set)
    }

    /// Interest in a statically known set of [`UpdateKind`]s.
    #[must_use]
    pub fn kinds(kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        let set: BTreeSet<UpdateKind> = kinds.into_iter().collect();
        if set.is_empty() {
            Self::Empty
        } else {
            Self::Kinds(set)
        }
    }

    /// Combine two sibling branches.
    ///
    /// Empty branches have no effect. Once either side is [`Self::Opaque`], the
    /// result stays [`Self::Opaque`] and extra kinds cannot re-enable narrowing.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::Empty, x) | (x, Self::Empty) => x,
            (Self::Opaque, _) | (_, Self::Opaque) => Self::Opaque,
            (Self::Kinds(mut left), Self::Kinds(right)) => {
                left.extend(right);
                Self::Kinds(left)
            }
        }
    }

    /// Append explicit extra update kinds without re-enabling narrowing if already [`Self::Opaque`].
    #[must_use]
    pub fn with_extra(self, extra: impl IntoIterator<Item = UpdateKind>) -> Self {
        match self {
            Self::Opaque => Self::Opaque,
            other => other.union(Self::kinds(extra)),
        }
    }

    /// Returns the sorted narrowed `allowed_updates` list, or `None` when narrowing is disabled.
    #[must_use]
    pub fn narrowed(&self) -> Option<Vec<UpdateKind>> {
        match self {
            Self::Empty => Some(Vec::new()),
            Self::Kinds(set) => Some(set.iter().copied().collect()),
            Self::Opaque => None,
        }
    }

    /// Whether automatic narrowing was disabled by an opaque/fallback/filtered/unknown branch.
    #[must_use]
    pub const fn is_opaque(&self) -> bool {
        matches!(self, Self::Opaque)
    }

    /// Compute a 64-bit event-kind bitmask for O(1) subtree pruning.
    #[must_use]
    pub fn interest_mask(&self) -> u64 {
        match self {
            Self::Empty => 0,
            Self::Opaque => ALL_UPDATE_MASK,
            Self::Kinds(set) => {
                let mut mask = 0_u64;
                for &kind in set {
                    mask |= update_kind_bit(kind);
                }
                mask
            }
        }
    }
}

/// Validation errors for bot command names and descriptions.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum CommandMetaError {
    /// Command name is empty or exceeds Telegram's 32-character limit.
    #[error("bot command name `{name}` must be 1..=32 lowercase ASCII letters, digits, or `_`")]
    InvalidName {
        /// Raw or normalized command name.
        name: String,
    },
    /// Command description is empty or exceeds Telegram's 256-character limit.
    #[error("bot command `/{name}` description must be 1..=256 characters")]
    InvalidDescription {
        /// Normalized command name.
        name: String,
    },
    /// Scope evaluated to more commands than Telegram's 100-command `setMyCommands` limit.
    #[error("bot command menu has {count} commands, exceeding Telegram limit of {max}")]
    TooManyCommands {
        /// Evaluated command count.
        count: usize,
        /// Telegram Bot API maximum (`100`).
        max: usize,
    },
}

/// Normalize a raw command name (trim whitespace, strip leading `/`, ASCII-lowercase)
/// and validate Telegram's `1..=32` `[a-z0-9_]` contract.
#[cfg(feature = "telegram")]
pub fn normalize_command_name(raw: &str) -> Result<String, CommandMetaError> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let normalized = stripped.to_ascii_lowercase();
    let valid = !normalized.is_empty()
        && normalized.len() <= 32
        && normalized
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if !valid {
        return Err(CommandMetaError::InvalidName {
            name: raw.to_owned(),
        });
    }
    Ok(normalized)
}

/// A single described bot command collected from a router or plugin.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSpec {
    /// Normalized lowercase command name without leading `/`.
    pub command: String,
    /// Fallback description used when no localized override applies.
    pub description: String,
}

#[cfg(feature = "telegram")]
impl CommandSpec {
    /// Validate and construct a normalized [`CommandSpec`].
    pub fn try_new(
        command: impl AsRef<str>,
        description: impl AsRef<str>,
    ) -> Result<Self, CommandMetaError> {
        let name = normalize_command_name(command.as_ref())?;
        let desc = description.as_ref().trim();
        let len = desc.chars().count();
        if desc.is_empty() || len > 256 {
            return Err(CommandMetaError::InvalidDescription { name });
        }
        Ok(Self {
            command: name,
            description: desc.to_owned(),
        })
    }

    /// Build a spec from already-trimmed static metadata (normalizes name losslessly).
    #[must_use]
    pub fn from_raw(command: &str, description: &str) -> Self {
        let trimmed = command.trim();
        let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed);
        Self {
            command: stripped.to_ascii_lowercase(),
            description: description.trim().to_owned(),
        }
    }
}

/// Assembly-time metadata aggregated across plugins and routers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginMeta {
    #[cfg(feature = "telegram")]
    /// Combined update-kind interest of this subtree.
    pub update_interest: UpdateInterest,
    #[cfg(feature = "telegram")]
    /// Opt-in Telegram update kinds (`chat_member`, `message_reaction`, `message_reaction_count`)
    /// requested anywhere in this subtree, preserved even when `update_interest` is `Opaque`.
    pub opt_in_updates: BTreeSet<UpdateKind>,
    #[cfg(feature = "telegram")]
    /// Described commands in declaration order (before deduplication and sorting).
    pub commands: Vec<CommandSpec>,
}

impl PluginMeta {
    /// Metadata for an empty branch (no update requirements, no commands).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            #[cfg(feature = "telegram")]
            update_interest: UpdateInterest::Empty,
            #[cfg(feature = "telegram")]
            opt_in_updates: BTreeSet::new(),
            #[cfg(feature = "telegram")]
            commands: Vec::new(),
        }
    }

    /// Metadata for an opaque plugin or custom matcher that disables automatic narrowing.
    #[must_use]
    pub const fn opaque() -> Self {
        Self {
            #[cfg(feature = "telegram")]
            update_interest: UpdateInterest::Opaque,
            #[cfg(feature = "telegram")]
            opt_in_updates: BTreeSet::new(),
            #[cfg(feature = "telegram")]
            commands: Vec::new(),
        }
    }

    /// Metadata for a single statically known Telegram [`UpdateKind`].
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn for_kind(kind: UpdateKind) -> Self {
        let mut opt_in_updates = BTreeSet::new();
        if is_telegram_opt_in_update(kind) {
            opt_in_updates.insert(kind);
        }
        Self {
            update_interest: UpdateInterest::single(kind),
            opt_in_updates,
            commands: Vec::new(),
        }
    }

    /// Metadata for a statically known set of Telegram [`UpdateKind`]s.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn for_kinds(kinds: impl IntoIterator<Item = UpdateKind>) -> Self {
        let all: BTreeSet<UpdateKind> = kinds.into_iter().collect();
        let opt_in_updates = all
            .iter()
            .copied()
            .filter(|&k| is_telegram_opt_in_update(k))
            .collect();
        let update_interest = if all.is_empty() {
            UpdateInterest::Empty
        } else {
            UpdateInterest::Kinds(all)
        };
        Self {
            update_interest,
            opt_in_updates,
            commands: Vec::new(),
        }
    }

    /// Attach a described command to this metadata record.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn with_command(mut self, spec: CommandSpec) -> Self {
        self.commands.push(spec);
        self
    }

    /// Union two sibling metadata summaries while preserving first-description order.
    #[must_use]
    #[cfg_attr(
        not(feature = "telegram"),
        expect(
            clippy::needless_pass_by_value,
            reason = "other is moved into merged collections when telegram feature is enabled"
        )
    )]
    pub fn union(self, other: Self) -> Self {
        #[cfg(feature = "telegram")]
        {
            let mut commands = self.commands;
            commands.extend(other.commands);
            let mut opt_in_updates = self.opt_in_updates;
            opt_in_updates.extend(other.opt_in_updates);
            Self {
                update_interest: self.update_interest.union(other.update_interest),
                opt_in_updates,
                commands,
            }
        }
        #[cfg(not(feature = "telegram"))]
        {
            let _ = other;
            self
        }
    }

    /// Compute the 64-bit event-kind bitmask for O(1) router subtree pruning.
    #[must_use]
    pub fn interest_mask(&self) -> u64 {
        #[cfg(feature = "telegram")]
        {
            self.update_interest.interest_mask()
        }
        #[cfg(not(feature = "telegram"))]
        {
            ALL_UPDATE_MASK
        }
    }

    /// Return normalized, deduplicated (first description wins), alphabetically sorted commands.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn normalized_commands(&self) -> Vec<CommandSpec> {
        let mut by_name: BTreeMap<String, String> = BTreeMap::new();
        for spec in &self.commands {
            let Ok(name) = normalize_command_name(&spec.command) else {
                continue;
            };
            let desc = spec.description.trim();
            if desc.is_empty() || desc.chars().count() > 256 {
                continue;
            }
            by_name.entry(name).or_insert_with(|| desc.to_owned());
        }
        by_name
            .into_iter()
            .map(|(command, description)| CommandSpec {
                command,
                description,
            })
            .collect()
    }

    /// Return the normalized command catalog ready for startup publishing.
    #[cfg(feature = "telegram")]
    #[must_use]
    pub fn command_catalog(&self) -> CommandCatalog {
        CommandCatalog {
            commands: self.normalized_commands(),
        }
    }
}

/// Deduplicated, normalized, alphabetically sorted command catalog.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandCatalog {
    commands: Vec<CommandSpec>,
}

#[cfg(feature = "telegram")]
impl CommandCatalog {
    /// Build a normalized, deduplicated (first-description precedence), sorted catalog.
    #[must_use]
    pub fn from_specs(specs: impl IntoIterator<Item = CommandSpec>) -> Self {
        let meta = PluginMeta {
            update_interest: UpdateInterest::Empty,
            opt_in_updates: BTreeSet::new(),
            commands: specs.into_iter().collect(),
        };
        meta.command_catalog()
    }

    /// Borrow normalized commands in deterministic alphabetical order.
    #[must_use]
    pub fn commands(&self) -> &[CommandSpec] {
        &self.commands
    }

    /// Returns `true` when no described commands were collected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }

    /// Number of distinct described commands.
    #[must_use]
    pub fn len(&self) -> usize {
        self.commands.len()
    }
}

/// Optional localization adapter for command menu publishing.
///
/// Implemented by `relega-i18n` so `relega-tokio` can localize `setMyCommands` without
/// depending directly on `relega-i18n`.
#[cfg(feature = "telegram")]
pub trait CommandLocalizer: Send + Sync {
    /// Translate the description for normalized `command` in `locale`.
    ///
    /// Return `None` when no translation exists; the planner falls back to configured
    /// fallback locales or the command's registered default description, and never
    /// fabricates commands missing from the [`CommandCatalog`].
    fn translate(&self, locale: &str, command: &str) -> Option<String>;
}

/// One Telegram Bot API command-menu scope entry for startup publication.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandScopeConfig {
    /// Target Bot API scope (`None` = Telegram default scope).
    pub scope: Option<BotCommandScope>,
    /// Optional allowlist of normalized command names for this scope.
    pub include: Option<BTreeSet<String>>,
    /// Normalized command names excluded from this scope.
    pub exclude: BTreeSet<String>,
    invalid_names: Vec<String>,
}

#[cfg(feature = "telegram")]
impl Default for CommandScopeConfig {
    fn default() -> Self {
        Self::default_scope()
    }
}

#[cfg(feature = "telegram")]
impl CommandScopeConfig {
    /// Telegram's default (unscoped) command menu.
    #[must_use]
    pub const fn default_scope() -> Self {
        Self {
            scope: None,
            include: None,
            exclude: BTreeSet::new(),
            invalid_names: Vec::new(),
        }
    }

    /// Target an explicit [`BotCommandScope`].
    #[must_use]
    pub const fn for_scope(scope: BotCommandScope) -> Self {
        Self {
            scope: Some(scope),
            include: None,
            exclude: BTreeSet::new(),
            invalid_names: Vec::new(),
        }
    }

    /// Restrict this scope to an explicit set of command names (validated on [`CommandSyncConfig::try_plan`]).
    #[must_use]
    pub fn only<'a>(mut self, commands: impl IntoIterator<Item = &'a str>) -> Self {
        let mut allowed = BTreeSet::new();
        for raw in commands {
            match normalize_command_name(raw) {
                Ok(name) => {
                    allowed.insert(name);
                }
                Err(_) => self.invalid_names.push(raw.to_owned()),
            }
        }
        self.include = Some(allowed);
        self
    }

    /// Fallible variant of [`Self::only`] that rejects invalid command names immediately.
    pub fn try_only<'a>(
        mut self,
        commands: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, CommandMetaError> {
        let mut allowed = BTreeSet::new();
        for raw in commands {
            allowed.insert(normalize_command_name(raw)?);
        }
        self.include = Some(allowed);
        Ok(self)
    }

    /// Exclude command names from this scope (validated on [`CommandSyncConfig::try_plan`]).
    #[must_use]
    pub fn exclude<'a>(mut self, commands: impl IntoIterator<Item = &'a str>) -> Self {
        for raw in commands {
            match normalize_command_name(raw) {
                Ok(name) => {
                    self.exclude.insert(name);
                }
                Err(_) => self.invalid_names.push(raw.to_owned()),
            }
        }
        self
    }

    /// Fallible variant of [`Self::exclude`] that rejects invalid command names immediately.
    pub fn try_exclude<'a>(
        mut self,
        commands: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, CommandMetaError> {
        for raw in commands {
            self.exclude.insert(normalize_command_name(raw)?);
        }
        Ok(self)
    }

    fn allows(&self, normalized_command: &str) -> bool {
        if self.exclude.contains(normalized_command) {
            return false;
        }
        self.include
            .as_ref()
            .is_none_or(|allowed| allowed.contains(normalized_command))
    }
}

/// Concrete startup publication operation produced by [`CommandSyncConfig::plan`].
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandSyncOp {
    /// Call `setMyCommands` with non-empty localized commands.
    Set {
        /// Ordered Telegram `BotCommand` list.
        commands: Vec<BotCommand>,
        /// Target scope (`None` = default).
        scope: Option<BotCommandScope>,
        /// Two-letter ISO 639-1 language code (`None` = default language).
        language_code: Option<String>,
    },
    /// Call `deleteMyCommands` only when [`CommandSyncConfig::clear_empty`] was explicitly opted into.
    Delete {
        /// Target scope (`None` = default).
        scope: Option<BotCommandScope>,
        /// Two-letter ISO 639-1 language code (`None` = default language).
        language_code: Option<String>,
    },
}

/// Opt-in configuration for startup command menu synchronization.
#[cfg(feature = "telegram")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandSyncConfig {
    /// Scopes to publish (defaults to a single Telegram default scope).
    pub scopes: Vec<CommandScopeConfig>,
    /// Locales to publish (`None` = default language, `Some("en")` = ISO 639-1 language code).
    pub locales: Vec<Option<String>>,
    /// Fallback locale tag consulted when the target locale lacks a translation.
    pub fallback_locale: Option<String>,
    /// Explicit opt-in to clear an existing menu when the filtered command list is empty.
    pub clear_empty: bool,
    /// Extra manually registered commands merged after plugin-collected commands.
    pub extra_commands: Vec<CommandSpec>,
}

#[cfg(feature = "telegram")]
impl Default for CommandSyncConfig {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(feature = "telegram")]
impl CommandSyncConfig {
    /// Default opt-in sync: single default scope, default language, never clears empty menus.
    #[must_use]
    pub fn new() -> Self {
        Self {
            scopes: alloc::vec![CommandScopeConfig::default_scope()],
            locales: alloc::vec![None],
            fallback_locale: None,
            clear_empty: false,
            extra_commands: Vec::new(),
        }
    }

    /// Replace the target scopes list.
    #[must_use]
    pub fn scopes(mut self, scopes: impl IntoIterator<Item = CommandScopeConfig>) -> Self {
        self.scopes = scopes.into_iter().collect();
        self
    }

    /// Publish for specific ISO 639-1 language codes (e.g. `[None, Some("en"), Some("ru")]`).
    #[must_use]
    pub fn locales(mut self, locales: impl IntoIterator<Item = Option<String>>) -> Self {
        self.locales = locales.into_iter().collect();
        self
    }

    /// Configure a fallback locale consulted if the target locale has no translation.
    #[must_use]
    pub fn fallback_locale(mut self, locale: impl Into<String>) -> Self {
        self.fallback_locale = Some(locale.into());
        self
    }

    /// Explicitly delete an existing menu when a `(scope, locale)` pair evaluates to zero commands.
    #[must_use]
    pub const fn clear_empty(mut self, clear: bool) -> Self {
        self.clear_empty = clear;
        self
    }

    /// Append additional described commands (collected plugin descriptions still take precedence).
    #[must_use]
    pub fn extra_commands(mut self, specs: impl IntoIterator<Item = CommandSpec>) -> Self {
        self.extra_commands.extend(specs);
        self
    }

    /// Validate and compute the deterministic sequence of `setMyCommands` / `deleteMyCommands` calls.
    ///
    /// Rejects invalid command names in scope filters, translated descriptions outside
    /// Telegram's `1..=256` character range, and menus exceeding Telegram's 100-command cap.
    pub fn try_plan(
        &self,
        catalog: &CommandCatalog,
        localizer: Option<&dyn CommandLocalizer>,
    ) -> Result<Vec<CommandSyncOp>, CommandMetaError> {
        let mut combined_specs = catalog.commands().to_vec();
        combined_specs.extend(self.extra_commands.iter().cloned());
        let effective = CommandCatalog::from_specs(combined_specs);

        let scopes = if self.scopes.is_empty() {
            alloc::vec![CommandScopeConfig::default_scope()]
        } else {
            self.scopes.clone()
        };
        let locales = if self.locales.is_empty() {
            alloc::vec![None]
        } else {
            self.locales.clone()
        };

        let mut ops = Vec::new();
        for scope_cfg in &scopes {
            if let Some(invalid) = scope_cfg.invalid_names.first() {
                return Err(CommandMetaError::InvalidName {
                    name: invalid.clone(),
                });
            }
            for locale in &locales {
                let mut commands = Vec::new();
                for spec in effective.commands() {
                    if !scope_cfg.allows(&spec.command) {
                        continue;
                    }
                    let description = resolve_description_checked(
                        spec,
                        locale.as_deref(),
                        self.fallback_locale.as_deref(),
                        localizer,
                    )?;
                    commands.push(BotCommand::new(spec.command.clone(), description));
                }

                if commands.len() > MAX_BOT_COMMANDS {
                    return Err(CommandMetaError::TooManyCommands {
                        count: commands.len(),
                        max: MAX_BOT_COMMANDS,
                    });
                }

                if commands.is_empty() {
                    if self.clear_empty {
                        ops.push(CommandSyncOp::Delete {
                            scope: scope_cfg.scope.clone(),
                            language_code: locale.clone(),
                        });
                    }
                } else {
                    ops.push(CommandSyncOp::Set {
                        commands,
                        scope: scope_cfg.scope.clone(),
                        language_code: locale.clone(),
                    });
                }
            }
        }
        Ok(ops)
    }

    /// Compute the deterministic sequence of `setMyCommands` / `deleteMyCommands` calls.
    ///
    /// Prefer [`Self::try_plan`] when validating user-configured scopes or translations.
    #[must_use]
    pub fn plan(
        &self,
        catalog: &CommandCatalog,
        localizer: Option<&dyn CommandLocalizer>,
    ) -> Vec<CommandSyncOp> {
        let mut combined_specs = catalog.commands().to_vec();
        combined_specs.extend(self.extra_commands.iter().cloned());
        let effective = CommandCatalog::from_specs(combined_specs);

        let scopes = if self.scopes.is_empty() {
            alloc::vec![CommandScopeConfig::default_scope()]
        } else {
            self.scopes.clone()
        };
        let locales = if self.locales.is_empty() {
            alloc::vec![None]
        } else {
            self.locales.clone()
        };

        let mut ops = Vec::new();
        for scope_cfg in &scopes {
            for locale in &locales {
                let mut commands = Vec::new();
                for spec in effective.commands() {
                    if !scope_cfg.allows(&spec.command) {
                        continue;
                    }
                    let description = resolve_description(
                        spec,
                        locale.as_deref(),
                        self.fallback_locale.as_deref(),
                        localizer,
                    );
                    if commands.len() < MAX_BOT_COMMANDS {
                        commands.push(BotCommand::new(spec.command.clone(), description));
                    }
                }

                if commands.is_empty() {
                    if self.clear_empty && scope_cfg.invalid_names.is_empty() {
                        ops.push(CommandSyncOp::Delete {
                            scope: scope_cfg.scope.clone(),
                            language_code: locale.clone(),
                        });
                    }
                } else {
                    ops.push(CommandSyncOp::Set {
                        commands,
                        scope: scope_cfg.scope.clone(),
                        language_code: locale.clone(),
                    });
                }
            }
        }
        ops
    }
}

#[cfg(feature = "telegram")]
fn resolve_description_checked(
    spec: &CommandSpec,
    locale: Option<&str>,
    fallback_locale: Option<&str>,
    localizer: Option<&dyn CommandLocalizer>,
) -> Result<String, CommandMetaError> {
    if let Some(loc) = localizer {
        for tag in [locale, fallback_locale].into_iter().flatten() {
            if let Some(raw) = loc.translate(tag, &spec.command) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    if trimmed.chars().count() > MAX_COMMAND_DESCRIPTION_CHARS {
                        return Err(CommandMetaError::InvalidDescription {
                            name: spec.command.clone(),
                        });
                    }
                    return Ok(trimmed.to_owned());
                }
            }
        }
    }
    let trimmed = spec.description.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_COMMAND_DESCRIPTION_CHARS {
        return Err(CommandMetaError::InvalidDescription {
            name: spec.command.clone(),
        });
    }
    Ok(trimmed.to_owned())
}

#[cfg(feature = "telegram")]
fn resolve_description(
    spec: &CommandSpec,
    locale: Option<&str>,
    fallback_locale: Option<&str>,
    localizer: Option<&dyn CommandLocalizer>,
) -> String {
    if let Some(loc) = localizer {
        for tag in [locale, fallback_locale].into_iter().flatten() {
            if let Some(raw) = loc.translate(tag, &spec.command) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() && trimmed.chars().count() <= MAX_COMMAND_DESCRIPTION_CHARS {
                    return trimmed.to_owned();
                }
            }
        }
    }
    spec.description.trim().to_owned()
}
