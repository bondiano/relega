//! Real-disk atomic persistence for partition voter images, monotonic `boot_id` files,
//! and external delivery pre-send claims.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{self, abort};
use std::sync::atomic::{AtomicU64, Ordering};

use relega_cluster::codec::{CodecError, DEFAULT_MAX_BYTES, decode_durable, encode_durable};
use relega_cluster::{ChatKey, Command, Durable, NodeId, VoterConfig};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_IMAGE_BYTES: usize = DEFAULT_MAX_BYTES * 4;

/// Deterministic disk crash points for OS child-process crash-matrix verification
/// across replica persistence and log compaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskCrashPoint {
    /// Abort before writing any bytes to the temporary image file.
    BeforeWrite,
    /// Abort after writing and `fsync`ing the temp file, before atomic rename.
    AfterTempSyncBeforeRename,
    /// Abort immediately after atomic rename + dir `fsync`, before notifying `Replica`.
    AfterRenameBeforeNotify,
}

/// Errors produced by [`DiskReplicaStore`] and [`DiskClaimLog`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum DiskError {
    /// Filesystem I/O failure.
    #[error("disk I/O error: {0}")]
    Io(#[from] io::Error),
    /// Stored image failed CRC32, magic, version, or structural decoding.
    #[error("corrupt or unsupported replica disk image: {0:?}")]
    Codec(CodecError),
    /// Refused to start an empty voting replica under a reused identity.
    #[error("refusing to vote with empty disk for existing node identity {0}")]
    EmptyDiskRejoin(NodeId),
    /// Stored image's node, voter set, or receipt scope disagreed with startup config.
    #[error("replica disk image does not match configured membership or scope")]
    ConfigMismatch,
    /// Claim ledger JSON decoding failed.
    #[error("claim ledger JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Durable single-partition voter storage on a real filesystem with CRC32 verification
/// and atomic temp-file `fsync` + rename + directory `fsync`.
#[derive(Debug)]
pub struct DiskReplicaStore {
    dir: PathBuf,
    image_path: PathBuf,
    tmp_seq: AtomicU64,
}

impl DiskReplicaStore {
    /// Allocate and durably persist the next monotonic `boot_id` for `node` in `dir`.
    pub fn next_boot_id(dir: &Path, node: NodeId) -> Result<u64, DiskError> {
        fs::create_dir_all(dir)?;
        let boot_path = dir.join(format!("node_{node}.boot"));
        let prior = if boot_path.exists() {
            let raw = fs::read_to_string(&boot_path)?;
            raw.trim().parse::<u64>().unwrap_or(0)
        } else {
            0
        };
        let next = prior.saturating_add(1);
        atomic_write_file(dir, &boot_path, format!("{next}\n").as_bytes(), 0)?;
        Ok(next)
    }

    /// Open an existing partition image or bootstrap a fresh voter (or joining node) disk.
    ///
    /// When `require_existing` is `true`, a missing image returns [`DiskError::EmptyDiskRejoin`]
    /// so a voter that lost its disk can never rejoin with empty promises.
    #[expect(
        clippy::too_many_arguments,
        reason = "explicit partition bootstrap parameters keep voter config validation self-contained"
    )]
    pub fn open(
        dir: impl AsRef<Path>,
        shard: usize,
        node: NodeId,
        voters: impl Into<Vec<NodeId>>,
        entity_scope: bool,
        capacity: usize,
        max_attempts: u32,
        require_existing: bool,
    ) -> Result<(Self, Durable), DiskError> {
        let dir = dir.as_ref().to_path_buf();
        let voters = voters.into();
        if !VoterConfig::is_valid_group(&voters) {
            return Err(DiskError::ConfigMismatch);
        }
        fs::create_dir_all(&dir)?;
        let image_path = dir.join(format!("shard_{shard}_node_{node}.rlci"));

        let durable = if image_path.exists() {
            let bytes = fs::read(&image_path)?;
            let loaded = decode_durable(&bytes, MAX_IMAGE_BYTES).map_err(DiskError::Codec)?;
            let reconfigured = loaded.base_config_version() > 1
                || loaded.log().iter().any(|cmd| {
                    matches!(
                        cmd,
                        Command::ReconfigureJoint { .. } | Command::ReconfigureFinalize
                    )
                });
            if loaded.node() != node
                || !loaded.base_config().is_valid()
                || (!reconfigured && loaded.voters() != voters.as_slice())
                || loaded.is_entity_scope() != entity_scope
                || loaded.capacity() != capacity
                || loaded.max_attempts() != max_attempts
            {
                return Err(DiskError::ConfigMismatch);
            }
            loaded
        } else {
            if require_existing {
                return Err(DiskError::EmptyDiskRejoin(node));
            }
            let is_member = voters.contains(&node);
            let fresh = match (entity_scope, is_member) {
                (true, true) => Durable::for_entities(node, voters, capacity, max_attempts),
                (false, true) => Durable::new(node, voters, capacity, max_attempts),
                (true, false) => {
                    Durable::joining_for_entities(node, voters, capacity, max_attempts)
                }
                (false, false) => Durable::joining(node, voters, capacity, max_attempts),
            };
            let encoded = encode_durable(&fresh);
            if encoded.len() > MAX_IMAGE_BYTES {
                return Err(DiskError::Codec(CodecError::Oversized));
            }
            atomic_write_file(&dir, &image_path, &encoded, 0)?;
            fresh
        };

        Ok((
            Self {
                dir,
                image_path,
                tmp_seq: AtomicU64::new(1),
            },
            durable,
        ))
    }

    /// Atomically persist `state` to disk with `fsync` + rename + directory `fsync`.
    ///
    /// Returns `Ok(encoded_bytes)` ONLY after durable flush completes.
    pub fn persist(
        &self,
        state: &Durable,
        crash_point: Option<DiskCrashPoint>,
    ) -> Result<usize, DiskError> {
        if crash_point == Some(DiskCrashPoint::BeforeWrite) {
            abort();
        }
        let encoded = encode_durable(state);
        if encoded.len() > MAX_IMAGE_BYTES {
            return Err(DiskError::Codec(CodecError::Oversized));
        }
        let seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.dir.join(format!(
            ".{}.tmp.{}.{seq}",
            self.image_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("replica"),
            process::id()
        ));
        write_and_sync_temp(&tmp_path, &encoded)?;
        if crash_point == Some(DiskCrashPoint::AfterTempSyncBeforeRename) {
            abort();
        }
        fs::rename(&tmp_path, &self.image_path)?;
        sync_dir(&self.dir)?;
        if crash_point == Some(DiskCrashPoint::AfterRenameBeforeNotify) {
            abort();
        }
        Ok(encoded.len())
    }

    /// Path of the active replica disk image.
    #[must_use]
    pub fn image_path(&self) -> &Path {
        &self.image_path
    }
}

/// Durable delivery claim state persisted before calling an external receiver.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClaimState {
    /// Claimed on disk under `owner_epoch` prior to network send.
    Claimed {
        /// Owner epoch that persisted the claim.
        owner_epoch: u64,
        /// Number of attempts issued.
        attempts: u32,
        /// Whether the target receiver supports durable deduplication by delivery ID.
        idempotent: bool,
    },
    /// Receiver confirmed delivery.
    Delivered,
    /// Send outcome is ambiguous; blocks dependent sends until explicit reconciliation.
    Unknown {
        /// Diagnostic cause.
        cause: String,
    },
}

/// Real-disk durable ledger for external delivery claims and `Unknown` states.
#[derive(Debug)]
pub struct DiskClaimLog {
    dir: PathBuf,
    path: PathBuf,
    seq: AtomicU64,
}

impl DiskClaimLog {
    /// Open or create a claim ledger in `dir`.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self, DiskError> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;
        let path = dir.join("dm4_claims.json");
        Ok(Self {
            dir,
            path,
            seq: AtomicU64::new(1),
        })
    }

    /// Load all persisted claims from disk.
    pub fn load(&self) -> Result<BTreeMap<String, ClaimState>, DiskError> {
        if !self.path.exists() {
            return Ok(BTreeMap::new());
        }
        let bytes = fs::read(&self.path)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    /// Save the complete claim map atomically with `fsync` + rename.
    pub fn save(&self, claims: &BTreeMap<String, ClaimState>) -> Result<(), DiskError> {
        let bytes = serde_json::to_vec(claims)?;
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        atomic_write_file(&self.dir, &self.path, &bytes, seq)
    }

    /// Stable string key for permanent delivery ID `(key, seq, index)`.
    #[must_use]
    pub fn claim_key(key: &ChatKey, seq: u64, index: usize) -> String {
        if key.scope.is_empty() {
            format!("{}:{}:{seq}:{index}", key.bot, key.chat)
        } else {
            format!("{}:{}:{}:{seq}:{index}", key.bot, key.chat, key.scope)
        }
    }
}

fn atomic_write_file(dir: &Path, target: &Path, data: &[u8], seq: u64) -> Result<(), DiskError> {
    let tmp = dir.join(format!(
        ".{}.tmp.{}.{seq}",
        target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file"),
        process::id()
    ));
    write_and_sync_temp(&tmp, data)?;
    fs::rename(&tmp, target)?;
    sync_dir(dir)?;
    Ok(())
}

fn write_and_sync_temp(path: &Path, data: &[u8]) -> Result<(), DiskError> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

fn sync_dir(dir: &Path) -> Result<(), DiskError> {
    let handle = File::open(dir)?;
    handle.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use relega_cluster::{Action, Event, Message, Replica, Worker};
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn open_validates_voter_group_rejects_non_reconfigured_mismatch_and_bounds_persist() {
        let temp = TempDir::new().expect("tempdir");

        // Invalid (empty or duplicate) voter lists return ConfigMismatch rather than panicking.
        assert!(matches!(
            DiskReplicaStore::open(temp.path().join("empty"), 0, 1, [], true, 16, 3, false),
            Err(DiskError::ConfigMismatch)
        ));
        assert!(matches!(
            DiskReplicaStore::open(temp.path().join("dup"), 0, 1, [1, 1, 2], true, 16, 3, false),
            Err(DiskError::ConfigMismatch)
        ));

        // Non-empty log WITHOUT reconfiguration must still reject mismatched voter sets on reopen.
        let dir = temp.path().join("non_reconf");
        let (store, initial) =
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 3], true, 16, 3, false).expect("open");
        let mut replica = Replica::open(Worker { node: 1, boot: 1 }, initial);
        let acts = replica.step(Event::Received {
            from: 2,
            message: Message::Learn {
                slot: 1,
                command: Command::enqueue(ChatKey::entity(1, 1), 1, b"hello".to_vec()),
            },
        });
        for act in acts {
            if let Action::Persist { id, state } = act {
                store.persist(&state, None).expect("persist slot 1");
                let _ = replica.step(Event::Persisted(id));
            }
        }
        assert!(matches!(
            DiskReplicaStore::open(&dir, 0, 1, [1, 2, 9], true, 16, 3, true),
            Err(DiskError::ConfigMismatch)
        ));

        // Persisting an image exceeding MAX_IMAGE_BYTES returns typed DiskError::Codec(Oversized).
        let huge_acts = replica.step(Event::Received {
            from: 2,
            message: Message::Learn {
                slot: 2,
                command: Command::enqueue(
                    ChatKey::entity(1, 1),
                    2,
                    vec![0xAA_u8; MAX_IMAGE_BYTES + 128],
                ),
            },
        });
        let mut persisted_huge = false;
        for act in huge_acts {
            if let Action::Persist { state, .. } = act {
                persisted_huge = true;
                assert!(matches!(
                    store.persist(&state, None),
                    Err(DiskError::Codec(CodecError::Oversized))
                ));
            }
        }
        assert!(persisted_huge);
    }
}
