//! Hybrid persistent SQLite long-term [`AgentMemoryStore`] combining FTS5 (`bm25`) full-text
//! search with dense vector cosine similarity (pure-Rust BLOB scan or native `sqlite-vec`
//! `vec0` index when loaded) fused via Reciprocal Rank Fusion (RRF).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use relega_storage::{
    AgentMemoryStore, EmbeddingProvider, HybridSearchConfig, MemoryEntry, MemoryFuture,
    MemoryProvenance, MemorySearchFilter, StorageError, cosine_similarity, decode_embedding_le,
    encode_embedding_le, rrf_fuse, sanitize_fts5_query, validate_table_name,
};
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, TransactionBehavior, params, params_from_iter};
use serde_json::Value;

use crate::kv::{configure_connection, map_sqlite_err};

/// Default base table name created by [`SqliteMemoryStore`].
pub const DEFAULT_MEMORY_TABLE: &str = "relega_agent_memory";

/// Thread-safe SQLite-backed hybrid [`AgentMemoryStore`] (`FTS5` + optional embeddings + RRF).
#[derive(Clone)]
pub struct SqliteMemoryStore {
    conn: Arc<Mutex<Connection>>,
    table: Arc<str>,
    embedder: Option<Arc<dyn EmbeddingProvider>>,
    hybrid: HybridSearchConfig,
    vec0_enabled: bool,
}

impl fmt::Debug for SqliteMemoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SqliteMemoryStore")
            .field("table", &self.table)
            .field("has_embedder", &self.embedder.is_some())
            .field("vec0_enabled", &self.vec0_enabled)
            .finish_non_exhaustive()
    }
}

impl SqliteMemoryStore {
    /// Open or create a file-backed SQLite WAL hybrid memory store using [`DEFAULT_MEMORY_TABLE`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        Self::open_with_table(path, DEFAULT_MEMORY_TABLE)
    }

    /// Open or create a file-backed SQLite WAL hybrid memory store with a validated custom table
    /// name.
    pub fn open_with_table(path: impl AsRef<Path>, table: &str) -> Result<Self, StorageError> {
        validate_table_name(table)?;
        let conn = Connection::open(path).map_err(map_sqlite_err)?;
        configure_connection(&conn, true)?;
        migrate_memory_tables(&conn, table)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            table: Arc::from(table),
            embedder: None,
            hybrid: HybridSearchConfig::default(),
            vec0_enabled: false,
        })
    }

    /// Open an in-memory SQLite FTS5 hybrid memory store for fast deterministic tests.
    pub fn open_in_memory() -> Result<Self, StorageError> {
        Self::open_in_memory_with_table(DEFAULT_MEMORY_TABLE)
    }

    /// Open an in-memory SQLite hybrid memory store with a validated custom table name.
    pub fn open_in_memory_with_table(table: &str) -> Result<Self, StorageError> {
        validate_table_name(table)?;
        let conn = Connection::open_in_memory().map_err(map_sqlite_err)?;
        configure_connection(&conn, false)?;
        migrate_memory_tables(&conn, table)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            table: Arc::from(table),
            embedder: None,
            hybrid: HybridSearchConfig::default(),
            vec0_enabled: false,
        })
    }

    /// Attach an [`EmbeddingProvider`] so `upsert` automatically embeds entries lacking vectors
    /// and `search` fuses FTS5 lexical matches with semantic vector similarity via RRF.
    #[must_use]
    pub fn with_embedder(mut self, embedder: Arc<dyn EmbeddingProvider>) -> Self {
        self.embedder = Some(embedder);
        self
    }

    /// Override Reciprocal Rank Fusion (RRF) ranking weights and candidate multiplier.
    #[must_use]
    pub const fn with_hybrid_config(mut self, hybrid: HybridSearchConfig) -> Self {
        self.hybrid = hybrid;
        self
    }

    /// Enable native `sqlite-vec` `vec0` virtual-table indexing if the caller registered
    /// `sqlite-vec` on SQLite before opening this store. Returns `Ok(true)` when `vec0` is active
    /// and `Ok(false)` when `sqlite-vec` is absent (falling back transparently to pure-Rust BLOB
    /// cosine similarity).
    pub fn enable_sqlite_vec_if_available(
        &mut self,
        dimensions: usize,
    ) -> Result<bool, StorageError> {
        if dimensions == 0 {
            return Ok(false);
        }
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let available = conn
            .query_row("SELECT vec_version()", [], |r| r.get::<_, String>(0))
            .is_ok();
        if !available {
            self.vec0_enabled = false;
            return Ok(false);
        }
        let vec_table = format!("{}_vec", self.table);
        let sql = format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {vec_table} USING vec0(embedding float[{dimensions}])"
        );
        conn.execute_batch(&sql).map_err(map_sqlite_err)?;
        self.vec0_enabled = true;
        Ok(true)
    }

    /// Whether a native `sqlite-vec` `vec0` virtual table is active on this connection.
    #[must_use]
    pub const fn is_vec0_enabled(&self) -> bool {
        self.vec0_enabled
    }

    /// Return the total number of stored entries inside `namespace`.
    pub fn count(&self, namespace: &str) -> Result<usize, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let sql = format!("SELECT COUNT(*) FROM {} WHERE namespace = ?1", self.table);
        let n: i64 = conn
            .query_row(&sql, params![namespace], |r| r.get(0))
            .map_err(map_sqlite_err)?;
        Ok(usize::try_from(n).unwrap_or(0))
    }

    fn upsert_sync(&self, namespace: &str, entry: &MemoryEntry) -> Result<(), String> {
        let metadata_json = serde_json::to_string(&entry.metadata).map_err(|e| e.to_string())?;
        let embedding_blob = entry.embedding.as_deref().map(encode_embedding_le);
        let provenance = entry.provenance.as_str();
        let now_ms = i64::try_from(now_epoch_ms()).unwrap_or(i64::MAX);

        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;

        let t = &self.table;
        let fts = format!("{t}_fts");
        let upsert_sql = format!(
            "INSERT INTO {t} (namespace, id, content, metadata_json, embedding, provenance, source_label, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(namespace, id) DO UPDATE SET
               content = excluded.content,
               metadata_json = excluded.metadata_json,
               embedding = excluded.embedding,
               provenance = excluded.provenance,
               source_label = excluded.source_label,
               updated_at_ms = excluded.updated_at_ms"
        );
        let _ = tx
            .execute(
                &upsert_sql,
                params![
                    namespace,
                    entry.id,
                    entry.content,
                    metadata_json,
                    embedding_blob.as_deref(),
                    provenance,
                    entry.source_label.as_deref(),
                    now_ms
                ],
            )
            .map_err(|e| e.to_string())?;

        let rowid: i64 = tx
            .query_row(
                &format!("SELECT rowid FROM {t} WHERE namespace = ?1 AND id = ?2"),
                params![namespace, entry.id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;

        let _ = tx
            .execute(
                &format!("DELETE FROM {fts} WHERE rowid = ?1"),
                params![rowid],
            )
            .map_err(|e| e.to_string())?;
        let _ = tx
            .execute(
                &format!(
                    "INSERT INTO {fts} (rowid, namespace, id, content) VALUES (?1, ?2, ?3, ?4)"
                ),
                params![rowid, namespace, entry.id, entry.content],
            )
            .map_err(|e| e.to_string())?;

        if self.vec0_enabled {
            let vec_table = format!("{t}_vec");
            let _ = tx
                .execute(
                    &format!("DELETE FROM {vec_table} WHERE rowid = ?1"),
                    params![rowid],
                )
                .map_err(|e| e.to_string())?;
            if let Some(blob) = &embedding_blob {
                let _ = tx
                    .execute(
                        &format!("INSERT INTO {vec_table} (rowid, embedding) VALUES (?1, ?2)"),
                        params![rowid, blob.as_slice()],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }

        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "executes provenance-filtered FTS5 lexical query, optional vec0 or BLOB cosine branch, and RRF fusion under one lock"
    )]
    fn search_sync(
        &self,
        namespace: &str,
        query: &str,
        query_vec: Option<&[f32]>,
        limit: usize,
        filter: &MemorySearchFilter,
    ) -> Result<Vec<MemoryEntry>, String> {
        let allowed = filter.resolved_provenances();
        if limit == 0 || allowed.is_empty() {
            return Ok(Vec::new());
        }
        let candidate_limit = limit
            .saturating_mul(self.hybrid.candidate_multiplier.max(1))
            .max(limit);
        let candidate_limit_i64 = i64::try_from(candidate_limit).unwrap_or(i64::MAX);

        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let t = &self.table;
        let fts = format!("{t}_fts");

        let mut by_id: BTreeMap<String, MemoryEntry> = BTreeMap::new();
        let mut lexical_ranked: Vec<(String, f32)> = Vec::new();

        let sanitized = sanitize_fts5_query(query);
        if !sanitized.is_empty() {
            let mut sql_params = vec![
                SqlValue::Text(sanitized),
                SqlValue::Text(namespace.to_owned()),
                SqlValue::Integer(candidate_limit_i64),
            ];
            let prov_clause = append_provenance_filter("m.provenance", &allowed, &mut sql_params);
            let fts_sql = format!(
                "SELECT m.id, m.content, m.metadata_json, m.embedding, m.provenance, m.source_label, bm25({fts}) AS rank
                 FROM {fts}
                 JOIN {t} m ON m.rowid = {fts}.rowid
                 WHERE {fts} MATCH ?1 AND m.namespace = ?2{prov_clause}
                 ORDER BY rank ASC, m.id ASC
                 LIMIT ?3"
            );
            let mut stmt = conn.prepare(&fts_sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params_from_iter(sql_params), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<Vec<u8>>>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, f64>(6)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (id, content, meta_raw, emb_blob, prov_raw, source_label, bm25_rank) =
                    row.map_err(|e| e.to_string())?;
                let provenance = decode_provenance(&prov_raw);
                if !filter.matches(provenance) {
                    continue;
                }
                let metadata = serde_json::from_str::<Value>(&meta_raw).unwrap_or(Value::Null);
                let embedding = emb_blob.as_deref().and_then(decode_embedding_le);
                // SQLite bm25() returns negative scores where more-negative means better match.
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "normalized lexical score fits cleanly in f32"
                )]
                let lex_score = (1.0 / (1.0 + bm25_rank.abs())) as f32;
                lexical_ranked.push((id.clone(), lex_score));
                let _ = by_id.insert(
                    id.clone(),
                    MemoryEntry {
                        id,
                        content,
                        metadata,
                        score: Some(lex_score),
                        embedding,
                        provenance,
                        source_label,
                    },
                );
            }
        }

        let Some(qvec) = query_vec.filter(|v| !v.is_empty()) else {
            return Ok(lexical_ranked
                .into_iter()
                .take(limit)
                .filter_map(|(id, score)| {
                    let mut entry = by_id.get(&id)?.clone();
                    entry.score = Some(score);
                    Some(entry)
                })
                .collect());
        };

        let mut vec_ranked: Vec<(String, f32)> = Vec::new();
        if self.vec0_enabled {
            let vec_table = format!("{t}_vec");
            let qblob = encode_embedding_le(qvec);
            let vec_k = if allowed.len() < MemoryProvenance::ALL.len() {
                candidate_limit.saturating_mul(4)
            } else {
                candidate_limit
            };
            let vec_k_i64 = i64::try_from(vec_k).unwrap_or(i64::MAX);
            let mut sql_params = vec![
                SqlValue::Blob(qblob),
                SqlValue::Integer(vec_k_i64),
                SqlValue::Text(namespace.to_owned()),
            ];
            let prov_clause = append_provenance_filter("m.provenance", &allowed, &mut sql_params);
            let vec_sql = format!(
                "SELECT m.id, m.content, m.metadata_json, m.embedding, m.provenance, m.source_label, v.distance
                 FROM {vec_table} v
                 JOIN {t} m ON m.rowid = v.rowid
                 WHERE v.embedding MATCH ?1 AND v.k = ?2 AND m.namespace = ?3{prov_clause}
                 ORDER BY v.distance ASC, m.id ASC"
            );
            let mut stmt = conn.prepare(&vec_sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params_from_iter(sql_params), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<Vec<u8>>>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, f64>(6)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (id, content, meta_raw, emb_blob, prov_raw, source_label, dist) =
                    row.map_err(|e| e.to_string())?;
                let provenance = decode_provenance(&prov_raw);
                if !filter.matches(provenance) {
                    continue;
                }
                let metadata = serde_json::from_str::<Value>(&meta_raw).unwrap_or(Value::Null);
                let embedding = emb_blob.as_deref().and_then(decode_embedding_le);
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "distance score fits cleanly in f32"
                )]
                let sim = (1.0 / (1.0 + dist.max(0.0))) as f32;
                vec_ranked.push((id.clone(), sim));
                let _ = by_id.entry(id.clone()).or_insert(MemoryEntry {
                    id,
                    content,
                    metadata,
                    score: Some(sim),
                    embedding,
                    provenance,
                    source_label,
                });
            }
            vec_ranked.truncate(candidate_limit);
        } else {
            let mut sql_params = vec![SqlValue::Text(namespace.to_owned())];
            let prov_clause = append_provenance_filter("provenance", &allowed, &mut sql_params);
            let scan_sql = format!(
                "SELECT id, content, metadata_json, embedding, provenance, source_label
                 FROM {t}
                 WHERE namespace = ?1 AND embedding IS NOT NULL{prov_clause}"
            );
            let mut stmt = conn.prepare(&scan_sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params_from_iter(sql_params), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Vec<u8>>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                let (id, content, meta_raw, emb_blob, prov_raw, source_label) =
                    row.map_err(|e| e.to_string())?;
                let provenance = decode_provenance(&prov_raw);
                if !filter.matches(provenance) {
                    continue;
                }
                let Some(emb) = decode_embedding_le(&emb_blob) else {
                    continue;
                };
                let Some(sim) = cosine_similarity(qvec, &emb) else {
                    continue;
                };
                vec_ranked.push((id.clone(), sim));
                let _ = by_id.entry(id.clone()).or_insert_with(|| MemoryEntry {
                    id,
                    content,
                    metadata: serde_json::from_str::<Value>(&meta_raw).unwrap_or(Value::Null),
                    score: Some(sim),
                    embedding: Some(emb),
                    provenance,
                    source_label,
                });
            }
            vec_ranked.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(Ordering::Equal)
                    .then_with(|| a.0.cmp(&b.0))
            });
            vec_ranked.truncate(candidate_limit);
        }

        let lex_ids: Vec<String> = lexical_ranked.into_iter().map(|(id, _)| id).collect();
        let vec_ids: Vec<String> = vec_ranked.into_iter().map(|(id, _)| id).collect();
        let fused = rrf_fuse(&lex_ids, &vec_ids, &self.hybrid);

        Ok(fused
            .into_iter()
            .take(limit)
            .filter_map(|(id, score)| {
                let mut entry = by_id.get(&id)?.clone();
                entry.score = Some(score);
                Some(entry)
            })
            .collect())
    }

    fn delete_sync(&self, namespace: &str, id: &str) -> Result<bool, String> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let t = &self.table;
        let fts = format!("{t}_fts");
        let existing_rowid: Option<i64> = tx
            .query_row(
                &format!("SELECT rowid FROM {t} WHERE namespace = ?1 AND id = ?2"),
                params![namespace, id],
                |r| r.get(0),
            )
            .ok();
        let Some(rowid) = existing_rowid else {
            return Ok(false);
        };
        let _ = tx
            .execute(
                &format!("DELETE FROM {fts} WHERE rowid = ?1"),
                params![rowid],
            )
            .map_err(|e| e.to_string())?;
        if self.vec0_enabled {
            let vec_table = format!("{t}_vec");
            let _ = tx
                .execute(
                    &format!("DELETE FROM {vec_table} WHERE rowid = ?1"),
                    params![rowid],
                )
                .map_err(|e| e.to_string())?;
        }
        let _ = tx
            .execute(&format!("DELETE FROM {t} WHERE rowid = ?1"), params![rowid])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(true)
    }

    fn clear_namespace_sync(&self, namespace: &str) -> Result<usize, String> {
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let t = &self.table;
        let fts = format!("{t}_fts");
        let rowids: Vec<i64> = {
            let mut stmt = tx
                .prepare(&format!("SELECT rowid FROM {t} WHERE namespace = ?1"))
                .map_err(|e| e.to_string())?;
            let mapped = stmt
                .query_map(params![namespace], |r| r.get::<_, i64>(0))
                .map_err(|e| e.to_string())?;
            mapped
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?
        };
        for rowid in &rowids {
            let _ = tx
                .execute(
                    &format!("DELETE FROM {fts} WHERE rowid = ?1"),
                    params![rowid],
                )
                .map_err(|e| e.to_string())?;
            if self.vec0_enabled {
                let vec_table = format!("{t}_vec");
                let _ = tx
                    .execute(
                        &format!("DELETE FROM {vec_table} WHERE rowid = ?1"),
                        params![rowid],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        let removed = tx
            .execute(
                &format!("DELETE FROM {t} WHERE namespace = ?1"),
                params![namespace],
            )
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(removed)
    }
}

impl AgentMemoryStore for SqliteMemoryStore {
    fn upsert<'a>(
        &'a self,
        namespace: &'a str,
        mut entry: MemoryEntry,
    ) -> MemoryFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if entry.embedding.is_none()
                && let Some(embedder) = &self.embedder
            {
                let vec = embedder.embed(&entry.content).await?;
                if !vec.is_empty() {
                    entry.embedding = Some(vec);
                }
            }
            self.upsert_sync(namespace, &entry)
        })
    }

    fn search_filtered<'a>(
        &'a self,
        namespace: &'a str,
        query: &'a str,
        limit: usize,
        filter: &'a MemorySearchFilter,
    ) -> MemoryFuture<'a, Result<Vec<MemoryEntry>, String>> {
        Box::pin(async move {
            if limit == 0 || filter.resolved_provenances().is_empty() {
                return Ok(Vec::new());
            }
            let query_vec = if let Some(embedder) = &self.embedder {
                let vec = embedder.embed(query).await?;
                (!vec.is_empty()).then_some(vec)
            } else {
                None
            };
            self.search_sync(namespace, query, query_vec.as_deref(), limit, filter)
        })
    }

    fn delete<'a>(
        &'a self,
        namespace: &'a str,
        id: &'a str,
    ) -> MemoryFuture<'a, Result<bool, String>> {
        Box::pin(async move { self.delete_sync(namespace, id) })
    }

    fn clear_namespace<'a>(
        &'a self,
        namespace: &'a str,
    ) -> MemoryFuture<'a, Result<usize, String>> {
        Box::pin(async move { self.clear_namespace_sync(namespace) })
    }
}

fn append_provenance_filter(
    column: &str,
    allowed: &[MemoryProvenance],
    sql_params: &mut Vec<SqlValue>,
) -> String {
    if allowed.len() == MemoryProvenance::ALL.len() {
        return String::new();
    }
    let mut placeholders = Vec::with_capacity(allowed.len());
    for prov in allowed {
        sql_params.push(SqlValue::Text(prov.as_str().to_owned()));
        placeholders.push(format!("?{}", sql_params.len()));
    }
    format!(" AND {column} IN ({})", placeholders.join(", "))
}

fn decode_provenance(raw: &str) -> MemoryProvenance {
    // Fail closed to ExternalUntrusted if an unexpected tag appears in storage.
    MemoryProvenance::from_tag(raw).unwrap_or(MemoryProvenance::ExternalUntrusted)
}

fn migrate_memory_tables(conn: &Connection, table: &str) -> Result<(), StorageError> {
    let fts = format!("{table}_fts");
    let sql = format!(
        "CREATE TABLE IF NOT EXISTS {table} (
            namespace TEXT NOT NULL,
            id TEXT NOT NULL,
            content TEXT NOT NULL,
            metadata_json TEXT NOT NULL,
            embedding BLOB,
            provenance TEXT NOT NULL DEFAULT 'user',
            source_label TEXT,
            updated_at_ms INTEGER NOT NULL,
            PRIMARY KEY (namespace, id)
        );
        CREATE INDEX IF NOT EXISTS {table}_ns_idx ON {table} (namespace);
        CREATE VIRTUAL TABLE IF NOT EXISTS {fts} USING fts5(
            namespace UNINDEXED,
            id UNINDEXED,
            content,
            tokenize = 'unicode61'
        );"
    );
    conn.execute_batch(&sql).map_err(map_sqlite_err)?;

    let pragma = format!("PRAGMA table_info({table})");
    let existing_cols: Vec<String> = {
        let mut stmt = conn.prepare(&pragma).map_err(map_sqlite_err)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(map_sqlite_err)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(map_sqlite_err)?
    };
    if !existing_cols.iter().any(|c| c == "provenance") {
        let alter =
            format!("ALTER TABLE {table} ADD COLUMN provenance TEXT NOT NULL DEFAULT 'user';");
        conn.execute_batch(&alter).map_err(map_sqlite_err)?;
    }
    if !existing_cols.iter().any(|c| c == "source_label") {
        let alter = format!("ALTER TABLE {table} ADD COLUMN source_label TEXT;");
        conn.execute_batch(&alter).map_err(map_sqlite_err)?;
    }
    let prov_idx = format!(
        "CREATE INDEX IF NOT EXISTS {table}_ns_prov_idx ON {table} (namespace, provenance);"
    );
    conn.execute_batch(&prov_idx).map_err(map_sqlite_err)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
