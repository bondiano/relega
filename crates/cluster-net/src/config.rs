//! Production environment-variable cluster bootstrap and Kubernetes `StatefulSet`
//! pod-ordinal configuration parser (`RELEGA_CLUSTER_*`, `RELEGA_TLS_*`, `POD_NAME`).

use std::collections::BTreeSet;
use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use relega_cluster::NodeId;
use thiserror::Error;

use crate::discovery::{DnsDiscoveryConfig, SeedEndpoint};
use crate::node::NodeConfig;
use crate::placement::NodeRole;
use crate::tls::{NodeTlsMaterial, ReloadableTlsMaterial, TlsError};
use crate::wire::{MAX_SUPPORTED_WIRE_VERSION, MIN_SUPPORTED_WIRE_VERSION};

/// Errors parsing production cluster environment configuration or loading PEM files.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum ClusterEnvError {
    /// Required environment variable is missing or blank.
    #[error("missing required environment variable {0}")]
    MissingEnv(&'static str),
    /// Environment variable value failed syntax or range validation.
    #[error("invalid environment variable {name}: {reason}")]
    InvalidEnv {
        /// Environment variable name.
        name: &'static str,
        /// Human-readable validation failure reason.
        reason: String,
    },
    /// Failed to load or validate TLS PEM files referenced by `RELEGA_TLS_*`.
    #[error("TLS material error: {0}")]
    Tls(#[from] TlsError),
}

/// Parsed production cluster environment configuration ready to build a [`NodeConfig`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterEnvConfig {
    /// Cluster identifier (`RELEGA_CLUSTER_ID`).
    pub cluster_id: String,
    /// Persistent numeric node ID (`RELEGA_NODE_ID`, or derived from `POD_NAME` ordinal + 1).
    pub node_id: NodeId,
    /// Voter vs non-voting worker role (`RELEGA_CLUSTER_ROLE`).
    pub role: NodeRole,
    /// Socket address to bind (`RELEGA_CLUSTER_LISTEN`).
    pub listen_addr: SocketAddr,
    /// Seed peer endpoints parsed from `RELEGA_CLUSTER_SEEDS`.
    pub seed_endpoints: Vec<(NodeId, SeedEndpoint)>,
    /// Initial voter node IDs (`RELEGA_CLUSTER_VOTERS`, or derived from self + seeds).
    pub voters: Vec<NodeId>,
    /// Local shard IDs hosted by a voter (`RELEGA_CLUSTER_SHARDS`).
    pub shards: Vec<usize>,
    /// DNS seed discovery settings (`RELEGA_CLUSTER_DNS_REFRESH_SECS`, `RELEGA_CLUSTER_STARTUP_RETRIES`).
    pub dns_discovery: DnsDiscoveryConfig,
    /// Data directory storing WAL, snapshots, and `boot_id` (`RELEGA_DATA_DIR`).
    pub data_dir: PathBuf,
    /// Reject startup if an expected voter image is missing (`RELEGA_REQUIRE_EXISTING_DISK`).
    pub require_existing_disk: bool,
    /// Number of independent WAL stripes (`RELEGA_WAL_STRIPES`, `0` = platform default).
    pub wal_stripes: usize,
    /// Hard byte budget for pending `Admit`/`OpaqueLog` payloads per shard (`RELEGA_MAX_PENDING_BYTES`).
    pub max_pending_bytes: usize,
    /// Materialized `redb` durability policy (`RELEGA_REDB_DURABILITY_MODE`:
    /// `"wal_backed_checkpoint"` default or `"immediate_per_batch"`).
    pub redb_durability_mode: String,
    /// Enable read-only `PreVote` round before elections (`RELEGA_ENABLE_PRE_VOTE`, default `true`).
    pub enable_pre_vote: bool,
    /// Optional tiered S3 archive endpoint (`RELEGA_ARCHIVE_ENDPOINT`).
    pub archive_endpoint: Option<String>,
    /// Optional tiered S3 archive bucket (`RELEGA_ARCHIVE_BUCKET`).
    pub archive_bucket: Option<String>,
    /// Optional tiered S3 archive region (`RELEGA_ARCHIVE_REGION`).
    pub archive_region: Option<String>,
    /// Optional tiered S3 archive key prefix (`RELEGA_ARCHIVE_PREFIX`).
    pub archive_prefix: Option<String>,
    /// Failure-domain / availability zone label (`RELEGA_CLUSTER_ZONE`).
    pub zone: String,
    /// Minimum accepted wire protocol version (`RELEGA_WIRE_MIN_VERSION`).
    pub min_wire_version: u16,
    /// Maximum accepted wire protocol version (`RELEGA_WIRE_MAX_VERSION`).
    pub max_wire_version: u16,
    /// Path to PEM cluster CA certificate bundle (`RELEGA_TLS_CA_CERT`).
    pub tls_ca_cert: PathBuf,
    /// Path to PEM node leaf certificate (`RELEGA_TLS_NODE_CERT`).
    pub tls_node_cert: PathBuf,
    /// Path to PEM node private key (`RELEGA_TLS_NODE_KEY`).
    pub tls_node_key: PathBuf,
    /// Peer TLS SNI DNS template (`RELEGA_TLS_SERVER_DNS_NAME`, supports `{node_id}`).
    pub tls_server_dns_name: String,
    /// Periodic file-watch interval for hot mTLS cert & CA rotation (`RELEGA_TLS_RELOAD_SECS`).
    pub tls_reload_interval: Duration,
}

/// Derive a deterministic 1-based [`NodeId`] from a Kubernetes `StatefulSet` pod name
/// (`<prefix>-0 -> 1`, `<prefix>-1 -> 2`, ...).
pub fn parse_pod_ordinal_node_id(pod_name: &str) -> Result<NodeId, ClusterEnvError> {
    let trimmed = pod_name.trim();
    let Some((_, ordinal_str)) = trimmed.rsplit_once('-') else {
        return Err(ClusterEnvError::InvalidEnv {
            name: "POD_NAME",
            reason: format!("expected StatefulSet '<prefix>-<ordinal>' name, got {trimmed:?}"),
        });
    };
    if ordinal_str.is_empty() || !ordinal_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ClusterEnvError::InvalidEnv {
            name: "POD_NAME",
            reason: format!("non-numeric pod ordinal in {trimmed:?}"),
        });
    }
    let ordinal = ordinal_str
        .parse::<u64>()
        .map_err(|e| ClusterEnvError::InvalidEnv {
            name: "POD_NAME",
            reason: format!("pod ordinal overflow in {trimmed:?}: {e}"),
        })?;
    ordinal
        .checked_add(1)
        .ok_or_else(|| ClusterEnvError::InvalidEnv {
            name: "POD_NAME",
            reason: String::from("pod ordinal + 1 overflows u64"),
        })
}

/// Parse `RELEGA_CLUSTER_SEEDS` comma-separated seed entries.
///
/// Accepts both explicit `<node_id>=<host>:<port>` entries (emitted by the Helm chart's
/// `relega.clusterSeeds` helper) and bare `StatefulSet` `<pod>-<ordinal>.<svc>:<port>` entries
/// (deriving `node_id = ordinal + 1` from the first DNS label).
pub fn parse_seed_endpoints(raw: &str) -> Result<Vec<(NodeId, SeedEndpoint)>, ClusterEnvError> {
    let mut out = Vec::new();
    for entry in raw.split(',') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (node_id, target) = if let Some((id_str, rest)) = trimmed.split_once('=') {
            let id = id_str
                .trim()
                .parse::<NodeId>()
                .map_err(|e| ClusterEnvError::InvalidEnv {
                    name: "RELEGA_CLUSTER_SEEDS",
                    reason: format!("invalid node ID in {trimmed:?}: {e}"),
                })?;
            if id == 0 {
                return Err(ClusterEnvError::InvalidEnv {
                    name: "RELEGA_CLUSTER_SEEDS",
                    reason: format!("node ID must be >= 1 in {trimmed:?}"),
                });
            }
            (id, rest.trim())
        } else {
            let host_only = trimmed
                .rsplit_once(':')
                .map_or(trimmed, |(h, _)| h)
                .split('.')
                .next()
                .unwrap_or_default();
            let id = parse_pod_ordinal_node_id(host_only).map_err(|_| ClusterEnvError::InvalidEnv {
                name: "RELEGA_CLUSTER_SEEDS",
                reason: format!(
                    "seed {trimmed:?} must use '<id>=<host>:<port>' or '<prefix>-<ordinal>.<domain>:<port>'"
                ),
            })?;
            (id, trimmed)
        };

        let endpoint = SeedEndpoint::parse(target).map_err(|e| ClusterEnvError::InvalidEnv {
            name: "RELEGA_CLUSTER_SEEDS",
            reason: e.to_string(),
        })?;
        out.push((node_id, endpoint));
    }
    Ok(out)
}

impl ClusterEnvConfig {
    /// Parse cluster configuration from the current process environment (`std::env::var`).
    pub fn from_env() -> Result<Self, ClusterEnvError> {
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Parse cluster configuration using a pure dependency-injected lookup function.
    #[expect(
        clippy::too_many_lines,
        reason = "declarative parser validating every documented RELEGA_CLUSTER_* and RELEGA_TLS_* env var"
    )]
    pub fn from_lookup<F>(lookup: F) -> Result<Self, ClusterEnvError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let get = |key: &str| -> Option<String> {
            lookup(key).and_then(|v| {
                let t = v.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_owned())
                }
            })
        };

        let cluster_id = get("RELEGA_CLUSTER_ID").unwrap_or_else(|| String::from("relega-cluster"));
        let pod_name = get("POD_NAME");

        let node_id = if let Some(raw_id) = get("RELEGA_NODE_ID") {
            let parsed = raw_id
                .parse::<NodeId>()
                .map_err(|e| ClusterEnvError::InvalidEnv {
                    name: "RELEGA_NODE_ID",
                    reason: e.to_string(),
                })?;
            if parsed == 0 {
                return Err(ClusterEnvError::InvalidEnv {
                    name: "RELEGA_NODE_ID",
                    reason: String::from("node ID must be >= 1"),
                });
            }
            parsed
        } else if let Some(ref pod) = pod_name {
            parse_pod_ordinal_node_id(pod)?
        } else {
            return Err(ClusterEnvError::MissingEnv("RELEGA_NODE_ID or POD_NAME"));
        };

        let role = match get("RELEGA_CLUSTER_ROLE")
            .unwrap_or_else(|| String::from("voter"))
            .to_ascii_lowercase()
            .as_str()
        {
            "voter" => NodeRole::Voter,
            "worker" => NodeRole::Worker,
            other => {
                return Err(ClusterEnvError::InvalidEnv {
                    name: "RELEGA_CLUSTER_ROLE",
                    reason: format!("expected 'voter' or 'worker', got {other:?}"),
                });
            }
        };

        let listen_raw =
            get("RELEGA_CLUSTER_LISTEN").unwrap_or_else(|| String::from("0.0.0.0:7000"));
        let listen_addr =
            listen_raw
                .parse::<SocketAddr>()
                .map_err(|e| ClusterEnvError::InvalidEnv {
                    name: "RELEGA_CLUSTER_LISTEN",
                    reason: format!("{listen_raw:?}: {e}"),
                })?;

        let seed_endpoints = match get("RELEGA_CLUSTER_SEEDS") {
            Some(raw) => parse_seed_endpoints(&raw)?,
            None => Vec::new(),
        };

        let voters = if let Some(raw_voters) = get("RELEGA_CLUSTER_VOTERS") {
            let mut set = BTreeSet::new();
            for part in raw_voters.split(',') {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                let id = p
                    .parse::<NodeId>()
                    .map_err(|e| ClusterEnvError::InvalidEnv {
                        name: "RELEGA_CLUSTER_VOTERS",
                        reason: format!("invalid voter ID {p:?}: {e}"),
                    })?;
                if id == 0 {
                    return Err(ClusterEnvError::InvalidEnv {
                        name: "RELEGA_CLUSTER_VOTERS",
                        reason: String::from("voter ID must be >= 1"),
                    });
                }
                set.insert(id);
            }
            if set.is_empty() {
                return Err(ClusterEnvError::InvalidEnv {
                    name: "RELEGA_CLUSTER_VOTERS",
                    reason: String::from("voter list cannot be empty"),
                });
            }
            set.into_iter().collect()
        } else {
            let mut set = BTreeSet::new();
            if role == NodeRole::Voter {
                set.insert(node_id);
            }
            for &(seed_id, _) in &seed_endpoints {
                set.insert(seed_id);
            }
            if set.is_empty() {
                set.insert(node_id);
            }
            set.into_iter().collect()
        };

        let shards = if role == NodeRole::Worker {
            Vec::new()
        } else if let Some(raw_shards) = get("RELEGA_CLUSTER_SHARDS") {
            parse_shards_list(&raw_shards)?
        } else {
            vec![0]
        };

        let dns_refresh_secs = parse_u64_env(
            get("RELEGA_CLUSTER_DNS_REFRESH_SECS"),
            "RELEGA_CLUSTER_DNS_REFRESH_SECS",
            15,
        )?;
        let startup_retries = parse_u32_env(
            get("RELEGA_CLUSTER_STARTUP_RETRIES"),
            "RELEGA_CLUSTER_STARTUP_RETRIES",
            20,
        )?;
        let dns_discovery = DnsDiscoveryConfig {
            startup_retries,
            refresh_interval: Duration::from_secs(dns_refresh_secs.max(1)),
            ..DnsDiscoveryConfig::default()
        };

        let data_dir = PathBuf::from(
            get("RELEGA_DATA_DIR").unwrap_or_else(|| String::from("/var/lib/relega")),
        );
        let require_existing_disk = parse_bool_env(
            get("RELEGA_REQUIRE_EXISTING_DISK"),
            "RELEGA_REQUIRE_EXISTING_DISK",
            false,
        )?;
        let wal_stripes = usize::try_from(parse_u64_env(
            get("RELEGA_WAL_STRIPES"),
            "RELEGA_WAL_STRIPES",
            0,
        )?)
        .map_err(|_| ClusterEnvError::InvalidEnv {
            name: "RELEGA_WAL_STRIPES",
            reason: String::from("wal stripes out of usize range"),
        })?;
        let max_pending_bytes = usize::try_from(parse_u64_env(
            get("RELEGA_MAX_PENDING_BYTES"),
            "RELEGA_MAX_PENDING_BYTES",
            32 * 1024 * 1024,
        )?)
        .map_err(|_| ClusterEnvError::InvalidEnv {
            name: "RELEGA_MAX_PENDING_BYTES",
            reason: String::from("max pending bytes out of usize range"),
        })?;
        let redb_durability_mode = match get("RELEGA_REDB_DURABILITY_MODE")
            .unwrap_or_else(|| String::from("wal_backed_checkpoint"))
            .to_ascii_lowercase()
            .as_str()
        {
            "wal_backed_checkpoint" | "wal-backed-checkpoint" => {
                String::from("wal_backed_checkpoint")
            }
            "immediate_per_batch" | "immediate-per-batch" => String::from("immediate_per_batch"),
            other => {
                return Err(ClusterEnvError::InvalidEnv {
                    name: "RELEGA_REDB_DURABILITY_MODE",
                    reason: format!(
                        "expected 'wal_backed_checkpoint' or 'immediate_per_batch', got {other:?}"
                    ),
                });
            }
        };
        let enable_pre_vote = parse_bool_env(
            get("RELEGA_ENABLE_PRE_VOTE"),
            "RELEGA_ENABLE_PRE_VOTE",
            true,
        )?;
        let archive_endpoint = get("RELEGA_ARCHIVE_ENDPOINT");
        let archive_bucket = get("RELEGA_ARCHIVE_BUCKET");
        let archive_region = get("RELEGA_ARCHIVE_REGION");
        let archive_prefix = get("RELEGA_ARCHIVE_PREFIX");
        let zone = get("RELEGA_CLUSTER_ZONE").unwrap_or_default();
        let min_wire_version = u16::try_from(parse_u64_env(
            get("RELEGA_WIRE_MIN_VERSION"),
            "RELEGA_WIRE_MIN_VERSION",
            u64::from(MIN_SUPPORTED_WIRE_VERSION),
        )?)
        .map_err(|_| ClusterEnvError::InvalidEnv {
            name: "RELEGA_WIRE_MIN_VERSION",
            reason: String::from("wire version out of u16 range"),
        })?;
        let max_wire_version = u16::try_from(parse_u64_env(
            get("RELEGA_WIRE_MAX_VERSION"),
            "RELEGA_WIRE_MAX_VERSION",
            u64::from(MAX_SUPPORTED_WIRE_VERSION),
        )?)
        .map_err(|_| ClusterEnvError::InvalidEnv {
            name: "RELEGA_WIRE_MAX_VERSION",
            reason: String::from("wire version out of u16 range"),
        })?;
        if min_wire_version < MIN_SUPPORTED_WIRE_VERSION
            || max_wire_version > MAX_SUPPORTED_WIRE_VERSION
            || min_wire_version > max_wire_version
        {
            return Err(ClusterEnvError::InvalidEnv {
                name: "RELEGA_WIRE_MAX_VERSION",
                reason: format!(
                    "wire version range {min_wire_version}..={max_wire_version} must lie within {MIN_SUPPORTED_WIRE_VERSION}..={MAX_SUPPORTED_WIRE_VERSION}"
                ),
            });
        }

        let expand_path = |raw: String| -> PathBuf {
            let mut s = raw.replace("{node_id}", &node_id.to_string());
            if let Some(ref pod) = pod_name {
                s = s.replace("{pod_name}", pod);
            }
            PathBuf::from(s)
        };

        let tls_ca_cert = expand_path(
            get("RELEGA_TLS_CA_CERT").ok_or(ClusterEnvError::MissingEnv("RELEGA_TLS_CA_CERT"))?,
        );
        let tls_node_cert = expand_path(
            get("RELEGA_TLS_NODE_CERT")
                .ok_or(ClusterEnvError::MissingEnv("RELEGA_TLS_NODE_CERT"))?,
        );
        let tls_node_key = expand_path(
            get("RELEGA_TLS_NODE_KEY").ok_or(ClusterEnvError::MissingEnv("RELEGA_TLS_NODE_KEY"))?,
        );
        let tls_server_dns_name = get("RELEGA_TLS_SERVER_DNS_NAME")
            .unwrap_or_else(|| format!("node-{{node_id}}.{cluster_id}.relega"));
        let tls_reload_secs =
            parse_u64_env(get("RELEGA_TLS_RELOAD_SECS"), "RELEGA_TLS_RELOAD_SECS", 5)?;

        Ok(Self {
            cluster_id,
            node_id,
            role,
            listen_addr,
            seed_endpoints,
            voters,
            shards,
            dns_discovery,
            data_dir,
            require_existing_disk,
            wal_stripes,
            max_pending_bytes,
            redb_durability_mode,
            enable_pre_vote,
            archive_endpoint,
            archive_bucket,
            archive_region,
            archive_prefix,
            zone,
            min_wire_version,
            max_wire_version,
            tls_ca_cert,
            tls_node_cert,
            tls_node_key,
            tls_server_dns_name,
            tls_reload_interval: Duration::from_secs(tls_reload_secs.max(1)),
        })
    }

    /// Load PEM files from disk and construct a live [`NodeConfig`] with automatic hot mTLS
    /// cert & CA reload enabled.
    pub fn into_node_config(self) -> Result<NodeConfig, ClusterEnvError> {
        let tls_material = NodeTlsMaterial::from_pem_files(
            &self.tls_ca_cert,
            &self.tls_node_cert,
            &self.tls_node_key,
            self.tls_server_dns_name.clone(),
        )?;
        let reloader = Arc::new(ReloadableTlsMaterial::from_pem_files(
            &self.tls_ca_cert,
            &self.tls_node_cert,
            &self.tls_node_key,
            self.tls_server_dns_name,
        )?);
        let mut cfg = match self.role {
            NodeRole::Voter => NodeConfig::voter(
                self.cluster_id,
                self.node_id,
                self.voters,
                self.data_dir,
                tls_material,
            ),
            NodeRole::Worker => NodeConfig::worker(
                self.cluster_id,
                self.node_id,
                self.voters,
                self.data_dir,
                tls_material,
            ),
        };
        cfg.listen_addr = self.listen_addr;
        cfg.shards = self.shards;
        cfg.seed_endpoints = self.seed_endpoints;
        cfg.dns_discovery = self.dns_discovery;
        cfg.require_existing_disk = self.require_existing_disk;
        cfg.wal_stripes = self.wal_stripes;
        cfg.max_pending_bytes = self.max_pending_bytes;
        cfg.replica_config = cfg.replica_config.with_pre_vote(self.enable_pre_vote);
        cfg.zone = self.zone;
        cfg.min_wire_version = self.min_wire_version;
        cfg.max_wire_version = self.max_wire_version;
        cfg.tls_reloader = Some(reloader);
        cfg.tls_reload_interval = self.tls_reload_interval;
        Ok(cfg)
    }
}

fn parse_shards_list(raw: &str) -> Result<Vec<usize>, ClusterEnvError> {
    if raw.contains(',') {
        let mut set = BTreeSet::new();
        for part in raw.split(',') {
            let p = part.trim();
            if p.is_empty() {
                continue;
            }
            let s = p
                .parse::<usize>()
                .map_err(|e| ClusterEnvError::InvalidEnv {
                    name: "RELEGA_CLUSTER_SHARDS",
                    reason: format!("invalid shard ID {p:?}: {e}"),
                })?;
            set.insert(s);
        }
        if set.is_empty() {
            return Err(ClusterEnvError::InvalidEnv {
                name: "RELEGA_CLUSTER_SHARDS",
                reason: String::from("shard list cannot be empty"),
            });
        }
        return Ok(set.into_iter().collect());
    }
    if let Some((start_s, end_s)) = raw.split_once("..") {
        let start = start_s
            .trim()
            .parse::<usize>()
            .map_err(|e| ClusterEnvError::InvalidEnv {
                name: "RELEGA_CLUSTER_SHARDS",
                reason: format!("invalid shard range start {start_s:?}: {e}"),
            })?;
        let end = end_s
            .trim()
            .parse::<usize>()
            .map_err(|e| ClusterEnvError::InvalidEnv {
                name: "RELEGA_CLUSTER_SHARDS",
                reason: format!("invalid shard range end {end_s:?}: {e}"),
            })?;
        if end <= start {
            return Err(ClusterEnvError::InvalidEnv {
                name: "RELEGA_CLUSTER_SHARDS",
                reason: format!("empty shard range {raw:?}"),
            });
        }
        return Ok((start..end).collect());
    }
    let single = raw
        .parse::<usize>()
        .map_err(|e| ClusterEnvError::InvalidEnv {
            name: "RELEGA_CLUSTER_SHARDS",
            reason: format!("invalid shard spec {raw:?}: {e}"),
        })?;
    Ok(vec![single])
}

fn parse_bool_env(
    raw: Option<String>,
    name: &'static str,
    default: bool,
) -> Result<bool, ClusterEnvError> {
    match raw.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "yes") => Ok(true),
        Some("0" | "false" | "no") => Ok(false),
        None => Ok(default),
        Some(other) => Err(ClusterEnvError::InvalidEnv {
            name,
            reason: format!("expected boolean, got {other:?}"),
        }),
    }
}

fn parse_u64_env(
    raw: Option<String>,
    name: &'static str,
    default: u64,
) -> Result<u64, ClusterEnvError> {
    match raw {
        Some(v) => v.parse::<u64>().map_err(|e| ClusterEnvError::InvalidEnv {
            name,
            reason: format!("{v:?}: {e}"),
        }),
        None => Ok(default),
    }
}

fn parse_u32_env(
    raw: Option<String>,
    name: &'static str,
    default: u32,
) -> Result<u32, ClusterEnvError> {
    match raw {
        Some(v) => v.parse::<u32>().map_err(|e| ClusterEnvError::InvalidEnv {
            name,
            reason: format!("{v:?}: {e}"),
        }),
        None => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn parses_statefulset_pod_name_and_helm_seeds() {
        assert_eq!(parse_pod_ordinal_node_id("relega-0").expect("ord 0"), 1);
        assert_eq!(
            parse_pod_ordinal_node_id("relega-prod-2").expect("ord 2"),
            3
        );
        assert!(parse_pod_ordinal_node_id("relega-abc").is_err());
        assert!(parse_pod_ordinal_node_id("standalone").is_err());

        let seeds = parse_seed_endpoints(
            "1=relega-0.relega-headless.default.svc.cluster.local:7000,\
             2=relega-1.relega-headless.default.svc.cluster.local:7000,\
             relega-2.relega-headless.default.svc.cluster.local:7000",
        )
        .expect("seeds");
        assert_eq!(seeds.len(), 3);
        assert_eq!(seeds[0].0, 1);
        assert_eq!(seeds[1].0, 2);
        assert_eq!(seeds[2].0, 3);
        assert_eq!(
            seeds[2].1,
            SeedEndpoint::host_port("relega-2.relega-headless.default.svc.cluster.local", 7000)
        );
    }

    #[test]
    fn builds_cluster_env_config_from_k8s_vars_with_per_pod_cert_templates() {
        let vars: BTreeMap<&str, &str> = BTreeMap::from([
            ("POD_NAME", "relega-1"),
            ("RELEGA_CLUSTER_ID", "prod-eu"),
            ("RELEGA_CLUSTER_LISTEN", "0.0.0.0:7000"),
            (
                "RELEGA_CLUSTER_SEEDS",
                "1=relega-0.relega-headless:7000,2=relega-1.relega-headless:7000,3=relega-2.relega-headless:7000",
            ),
            ("RELEGA_CLUSTER_DNS_REFRESH_SECS", "10"),
            ("RELEGA_CLUSTER_STARTUP_RETRIES", "12"),
            ("RELEGA_CLUSTER_SHARDS", "0..4"),
            ("RELEGA_DATA_DIR", "/var/lib/relega"),
            ("RELEGA_TLS_CA_CERT", "/etc/relega/tls/ca.pem"),
            ("RELEGA_TLS_NODE_CERT", "/etc/relega/tls/{pod_name}/tls.crt"),
            ("RELEGA_TLS_NODE_KEY", "/etc/relega/tls/{pod_name}/tls.key"),
            (
                "RELEGA_TLS_SERVER_DNS_NAME",
                "node-{node_id}.prod-eu.relega",
            ),
            ("RELEGA_TLS_RELOAD_SECS", "3"),
            ("RELEGA_REQUIRE_EXISTING_DISK", "true"),
            ("RELEGA_WAL_STRIPES", "4"),
            ("RELEGA_MAX_PENDING_BYTES", "67108864"),
            ("RELEGA_REDB_DURABILITY_MODE", "immediate_per_batch"),
            ("RELEGA_ENABLE_PRE_VOTE", "true"),
            ("RELEGA_CLUSTER_ZONE", "eu-central-1a"),
            (
                "RELEGA_ARCHIVE_ENDPOINT",
                "https://s3.eu-central-1.amazonaws.com",
            ),
            ("RELEGA_ARCHIVE_BUCKET", "relega-backups"),
            ("RELEGA_ARCHIVE_REGION", "eu-central-1"),
            ("RELEGA_ARCHIVE_PREFIX", "prod-eu"),
        ]);

        let parsed =
            ClusterEnvConfig::from_lookup(|k| vars.get(k).map(|v| (*v).to_owned())).expect("parse");
        assert_eq!(parsed.node_id, 2);
        assert_eq!(parsed.cluster_id, "prod-eu");
        assert_eq!(parsed.voters, vec![1, 2, 3]);
        assert_eq!(parsed.shards, vec![0, 1, 2, 3]);
        assert_eq!(
            parsed.tls_node_cert,
            PathBuf::from("/etc/relega/tls/relega-1/tls.crt")
        );
        assert_eq!(
            parsed.tls_node_key,
            PathBuf::from("/etc/relega/tls/relega-1/tls.key")
        );
        assert_eq!(parsed.dns_discovery.startup_retries, 12);
        assert_eq!(
            parsed.dns_discovery.refresh_interval,
            Duration::from_secs(10)
        );
        assert_eq!(parsed.tls_reload_interval, Duration::from_secs(3));
        assert!(parsed.require_existing_disk);
        assert_eq!(parsed.wal_stripes, 4);
        assert_eq!(parsed.max_pending_bytes, 64 * 1024 * 1024);
        assert_eq!(parsed.redb_durability_mode, "immediate_per_batch");
        assert!(parsed.enable_pre_vote);
        assert_eq!(parsed.zone, "eu-central-1a");
        assert_eq!(
            parsed.archive_endpoint.as_deref(),
            Some("https://s3.eu-central-1.amazonaws.com")
        );
        assert_eq!(parsed.archive_bucket.as_deref(), Some("relega-backups"));
        assert_eq!(parsed.archive_region.as_deref(), Some("eu-central-1"));
        assert_eq!(parsed.archive_prefix.as_deref(), Some("prod-eu"));
    }
}
