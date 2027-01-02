//! Public, workspace-independent domain boundary checker for CI (`X05`, `X14`).
//!
//! External projects invoke [`audit_domain_boundaries`] directly from `relega-testing`
//! without depending on Relega's private `xtask`:
//! - Verifies Cargo crate dependency graphs (parsed from `cargo metadata --format-version 1`
//!   or constructed programmatically), rejecting direct or transitive forbidden dependencies
//!   from domain crates (e.g. `my-domain -> helper -> relega-slack`) with the exact path;
//! - Verifies [`AppMetadata`] allowed effect classes per owner;
//! - Explicitly flags unresolved dynamic edges ([`EdgeResolution::Dynamic`]) and records
//!   the static analysis scope so boundaries never silently claim soundness beyond what was
//!   actually checked.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use relega_core::metadata::{AppMetadata, EdgeResolution};
use serde::{Deserialize, Serialize};

/// Static analysis scope documented in every [`BoundaryAuditReport`] (`X05`).
pub const ANALYSIS_SCOPE: &str = "Checks direct and transitive Cargo normal dependencies from cargo metadata JSON plus registered AppMetadata owners, allowed_effects, and edges; dynamic runtime dispatch, FFI, and unregistered reflection are outside static scope and surfaced as UnknownDynamicEdge findings when marked.";

/// Directed crate dependency graph parsed from `cargo metadata --format-version 1` JSON
/// or assembled directly in tests (`X05`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CrateDepGraph {
    /// Normal (non-dev) dependencies per package name.
    pub normal_deps: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Deserialize)]
struct CargoMetadataJson {
    packages: Vec<CargoMetadataPackage>,
}

#[derive(Deserialize)]
struct CargoMetadataPackage {
    name: String,
    #[serde(default)]
    dependencies: Vec<CargoMetadataDep>,
}

#[derive(Deserialize)]
struct CargoMetadataDep {
    name: String,
    #[serde(default)]
    kind: Option<String>,
}

impl CrateDepGraph {
    /// Create an empty crate graph.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a normal Cargo dependency edge `from -> to`.
    pub fn add_normal_dep(&mut self, from: impl Into<String>, to: impl Into<String>) {
        let from = from.into();
        let to = to.into();
        self.normal_deps.entry(to.clone()).or_default();
        self.normal_deps.entry(from).or_default().insert(to);
    }

    /// Parse a [`CrateDepGraph`] from `cargo metadata --format-version 1 --no-deps` JSON.
    pub fn from_cargo_metadata_json(json_str: &str) -> Result<Self, serde_json::Error> {
        let parsed: CargoMetadataJson = serde_json::from_str(json_str)?;
        let mut graph = Self::new();
        for pkg in parsed.packages {
            graph.normal_deps.entry(pkg.name.clone()).or_default();
            for dep in pkg.dependencies {
                // Cargo represents normal runtime dependencies with `kind: null`.
                if dep.kind.is_none() {
                    graph.add_normal_dep(pkg.name.clone(), dep.name);
                }
            }
        }
        Ok(graph)
    }

    /// Find the shortest dependency path from `start` to `target` using deterministic BFS.
    #[must_use]
    pub fn shortest_path(&self, start: &str, target: &str) -> Option<Vec<String>> {
        if start == target {
            return Some(vec![start.to_owned()]);
        }
        let mut visited: BTreeSet<&str> = BTreeSet::new();
        let mut queue: VecDeque<Vec<String>> = VecDeque::new();
        visited.insert(start);
        queue.push_back(vec![start.to_owned()]);

        while let Some(path) = queue.pop_front() {
            let Some(last) = path.last() else {
                continue;
            };
            let Some(neighbors) = self.normal_deps.get(last.as_str()) else {
                continue;
            };
            for next in neighbors {
                if next == target {
                    let mut found = path.clone();
                    found.push(next.clone());
                    return Some(found);
                }
                if visited.insert(next.as_str()) {
                    let mut next_path = path.clone();
                    next_path.push(next.clone());
                    queue.push_back(next_path);
                }
            }
        }
        None
    }
}

/// Declarative domain-boundary policy enforced in CI for an external project (`X05`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DomainBoundaryPolicy {
    /// Pure domain crate names that must stay free of transport/SDK dependencies.
    pub domain_crates: BTreeSet<String>,
    /// Forbidden transport/SDK/infrastructure crate names (e.g. `"relega-slack"`, `"reqwest"`).
    pub forbidden_crates: BTreeSet<String>,
    /// Optional allowlist of effect labels permitted across [`AppMetadata`] owners.
    #[serde(default)]
    pub allowed_effects: BTreeSet<String>,
    /// When `true`, unresolved dynamic [`AppMetadata`] edges fail the audit rather than only warning.
    #[serde(default)]
    pub fail_on_unknown_dynamic_edges: bool,
}

/// One deterministic violation detected by [`audit_domain_boundaries`] (`X05`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BoundaryViolation {
    /// A pure domain crate depends directly or transitively on a forbidden transport/SDK crate.
    ForbiddenCrateDependency {
        /// Violating domain crate.
        domain_crate: String,
        /// Forbidden dependency reached.
        forbidden_crate: String,
        /// Shortest concrete dependency chain `["domain", ..., "forbidden"]`.
        path: Vec<String>,
    },
    /// An [`AppMetadata`] owner declares an effect class outside `policy.allowed_effects`.
    ForbiddenEffect {
        /// Violating owner name.
        owner: String,
        /// Disallowed effect label.
        effect: String,
    },
    /// An [`AppMetadata`] edge is dynamically resolved and fails strict static checking.
    UnknownDynamicEdge {
        /// Edge source node.
        from: String,
        /// Edge destination node.
        to: String,
        /// Explicit dynamic resolution reason.
        reason: String,
    },
}

/// Structured audit report emitted by [`audit_domain_boundaries`] (`X05`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryAuditReport {
    /// `true` when zero blocking violations were found.
    pub passed: bool,
    /// Blocking architectural violations (suitable for non-zero CI exit codes).
    pub violations: Vec<BoundaryViolation>,
    /// Unresolved dynamic edges explicitly flagged for human review even when non-blocking.
    pub unknown_dynamic_edges: Vec<BoundaryViolation>,
    /// Explicit declaration of what static & registered boundaries were analyzed.
    pub analysis_scope: String,
}

/// Audit a project's crate graph and optional [`AppMetadata`] against `policy` (`X05`).
#[must_use]
pub fn audit_domain_boundaries(
    crate_graph: &CrateDepGraph,
    app_meta: Option<&AppMetadata>,
    policy: &DomainBoundaryPolicy,
) -> BoundaryAuditReport {
    let mut violations = Vec::new();
    let mut unknown_dynamic_edges = Vec::new();

    for domain in &policy.domain_crates {
        for forbidden in &policy.forbidden_crates {
            if let Some(path) = crate_graph.shortest_path(domain, forbidden) {
                violations.push(BoundaryViolation::ForbiddenCrateDependency {
                    domain_crate: domain.clone(),
                    forbidden_crate: forbidden.clone(),
                    path,
                });
            }
        }
    }

    if let Some(meta) = app_meta {
        if !policy.allowed_effects.is_empty() {
            for owner in &meta.owners {
                for eff in &owner.allowed_effects {
                    if !policy.allowed_effects.contains(eff) {
                        violations.push(BoundaryViolation::ForbiddenEffect {
                            owner: owner.name.clone(),
                            effect: eff.clone(),
                        });
                    }
                }
            }
        }
        for edge in &meta.edges {
            if let EdgeResolution::Dynamic { reason } = &edge.resolution {
                let finding = BoundaryViolation::UnknownDynamicEdge {
                    from: edge.from.clone(),
                    to: edge.to.clone(),
                    reason: reason.clone(),
                };
                if policy.fail_on_unknown_dynamic_edges {
                    violations.push(finding.clone());
                }
                unknown_dynamic_edges.push(finding);
            }
        }
    }

    BoundaryAuditReport {
        passed: violations.is_empty(),
        violations,
        unknown_dynamic_edges,
        analysis_scope: String::from(ANALYSIS_SCOPE),
    }
}
