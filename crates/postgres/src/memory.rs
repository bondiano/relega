//! Hybrid persistent PostgreSQL long-term [`AgentMemoryStore`] combining GIN-indexed
//! `tsvector` (`ts_rank_cd`) full-text search with `pgvector` cosine distance (`<=>`, when
//! the `vector` extension is installed) or pure-Rust `BYTEA` cosine fallback, fused via
//! Reciprocal Rank Fusion (RRF).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use relega_storage::{
    AgentMemoryStore, EmbeddingProvider, HybridSearchConfig, MemoryEntry, MemoryFuture,
    MemoryProvenance, MemorySearchFilter, StorageError, cosine_similarity, decode_embedding_le,
    encode_embedding_le, format_pgvector, rrf_fuse,
};
use serde_json::Value;

use crate::kv::{PG_MAX_IDENT_LEN, validate_pg_ident};
use crate::pool::{PgPool, map_pg_err};

/// Default table name created by [`PostgresMemoryStore`].
pub const DEFAULT_MEMORY_TABLE: &str = "relega_agent_memory";

/// Thread-safe PostgreSQL-backed hybrid [`AgentMemoryStore`] (`tsvector` + `pgvector` / cosine + RRF).
#[derive(Clone)]
pub struct PostgresMemoryStore {
    pool: PgPool,
    table: Arc<str>,
    embedder: Option<Arc<dyn EmbeddingProvider>>,
    hybrid: HybridSearchConfig,
    pgvector_enabled: bool,
}

impl fmt::Debug for PostgresMemoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PostgresMemoryStore")
            .field("table", &self.table)
            .field("has_embedder", &self.embedder.is_some())
            .field("pgvector_enabled", &self.pgvector_enabled)
            .finish_non_exhaustive()
    }
}

impl PostgresMemoryStore {
    /// Connect to PostgreSQL at `url` using [`DEFAULT_MEMORY_TABLE`] and run idempotent migration.
    pub async fn connect(url: impl Into<String>) -> Result<Self, StorageError> {
        Self::connect_with_table(url, DEFAULT_MEMORY_TABLE).await
    }

    /// Connect to PostgreSQL at `url` with a validated custom table name and run migration.
    pub async fn connect_with_table(
        url: impl Into<String>,
        table: &str,
    ) -> Result<Self, StorageError> {
        validate_pg_ident(table, PG_MAX_IDENT_LEN.saturating_sub(12))?;
        let pool = PgPool::connect(url, 8).await?;
        Self::from_pool(pool, table).await
    }

    /// Wrap an existing [`PgPool`] with a validated custom table name and run idempotent migration.
    pub async fn from_pool(pool: PgPool, table: &str) -> Result<Self, StorageError> {
        validate_pg_ident(table, PG_MAX_IDENT_LEN.saturating_sub(12))?;
        let store = Self {
            pool,
            table: Arc::from(table),
            embedder: None,
            hybrid: HybridSearchConfig::default(),
            pgvector_enabled: false,
        };
        store.migrate().await?;
        Ok(store)
    }

    /// Attach an [`EmbeddingProvider`] for automatic embedding on `upsert` and hybrid RRF `search`.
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

    /// Enable native `pgvector` SQL (`vector(dimensions)` column and `<=>` cosine distance queries)
    /// when the `vector` extension is installed on the PostgreSQL server. Returns `Ok(true)` if
    /// `pgvector` is active and `Ok(false)` when absent (falling back transparently to `BYTEA`
    /// cosine similarity).
    pub async fn enable_pgvector_if_available(
        &mut self,
        dimensions: usize,
    ) -> Result<bool, StorageError> {
        if dimensions == 0 {
            return Ok(false);
        }
        let conn = self.pool.checkout().await?;
        let row = conn
            .query_opt("SELECT 1 FROM pg_extension WHERE extname = 'vector'", &[])
            .await
            .map_err(map_pg_err)?;
        if row.is_none() {
            self.pgvector_enabled = false;
            return Ok(false);
        }
        let t = &self.table;
        let alter_sql =
            format!("ALTER TABLE {t} ADD COLUMN IF NOT EXISTS embedding_vec vector({dimensions})");
        conn.batch_execute(&alter_sql).await.map_err(map_pg_err)?;
        self.pgvector_enabled = true;
        Ok(true)
    }

    /// Whether native `pgvector` SQL distance search is active on this store.
    #[must_use]
    pub const fn is_pgvector_enabled(&self) -> bool {
        self.pgvector_enabled
    }

    /// Run idempotent schema migration creating the table, provenance columns, and GIN full-text
    /// index.
    pub async fn migrate(&self) -> Result<(), StorageError> {
        let conn = self.pool.checkout().await?;
        let t = &self.table;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {t} (
                namespace TEXT NOT NULL,
                id TEXT NOT NULL,
                content TEXT NOT NULL,
                metadata_json TEXT NOT NULL,
                search_tsv TSVECTOR GENERATED ALWAYS AS (to_tsvector('simple', content)) STORED,
                embedding BYTEA,
                provenance TEXT NOT NULL DEFAULT 'user',
                source_label TEXT,
                updated_at_ms BIGINT NOT NULL,
                PRIMARY KEY (namespace, id)
            );
            ALTER TABLE {t} ADD COLUMN IF NOT EXISTS provenance TEXT NOT NULL DEFAULT 'user';
            ALTER TABLE {t} ADD COLUMN IF NOT EXISTS source_label TEXT;
            CREATE INDEX IF NOT EXISTS {t}_ns_idx ON {t} (namespace);
            CREATE INDEX IF NOT EXISTS {t}_ns_prov_idx ON {t} (namespace, provenance);
            CREATE INDEX IF NOT EXISTS {t}_tsv_idx ON {t} USING GIN (search_tsv);"
        );
        conn.batch_execute(&sql).await.map_err(map_pg_err)
    }

    /// Count stored entries in `namespace`.
    pub async fn count(&self, namespace: &str) -> Result<usize, StorageError> {
        let conn = self.pool.checkout().await?;
        let sql = format!("SELECT COUNT(*) FROM {} WHERE namespace = $1", self.table);
        let row = conn
            .query_one(&sql, &[&namespace])
            .await
            .map_err(map_pg_err)?;
        let n: i64 = row.get(0);
        Ok(usize::try_from(n).unwrap_or(0))
    }
}

impl AgentMemoryStore for PostgresMemoryStore {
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
            let metadata_json =
                serde_json::to_string(&entry.metadata).map_err(|e| e.to_string())?;
            let embedding_blob = entry.embedding.as_deref().map(encode_embedding_le);
            let provenance = entry.provenance.as_str();
            let now_ms = i64::try_from(now_epoch_ms()).unwrap_or(i64::MAX);
            let conn = self.pool.checkout().await.map_err(|e| e.to_string())?;
            let t = &self.table;

            if self.pgvector_enabled {
                let vec_literal = entry.embedding.as_deref().map(format_pgvector);
                let sql = format!(
                    "INSERT INTO {t} (namespace, id, content, metadata_json, embedding, embedding_vec, provenance, source_label, updated_at_ms)
                     VALUES ($1, $2, $3, $4, $5, $6::vector, $7, $8, $9)
                     ON CONFLICT (namespace, id) DO UPDATE SET
                       content = EXCLUDED.content,
                       metadata_json = EXCLUDED.metadata_json,
                       embedding = EXCLUDED.embedding,
                       embedding_vec = EXCLUDED.embedding_vec,
                       provenance = EXCLUDED.provenance,
                       source_label = EXCLUDED.source_label,
                       updated_at_ms = EXCLUDED.updated_at_ms"
                );
                let _ = conn
                    .execute(
                        &sql,
                        &[
                            &namespace,
                            &entry.id,
                            &entry.content,
                            &metadata_json,
                            &embedding_blob,
                            &vec_literal,
                            &provenance,
                            &entry.source_label,
                            &now_ms,
                        ],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
            } else {
                let sql = format!(
                    "INSERT INTO {t} (namespace, id, content, metadata_json, embedding, provenance, source_label, updated_at_ms)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                     ON CONFLICT (namespace, id) DO UPDATE SET
                       content = EXCLUDED.content,
                       metadata_json = EXCLUDED.metadata_json,
                       embedding = EXCLUDED.embedding,
                       provenance = EXCLUDED.provenance,
                       source_label = EXCLUDED.source_label,
                       updated_at_ms = EXCLUDED.updated_at_ms"
                );
                let _ = conn
                    .execute(
                        &sql,
                        &[
                            &namespace,
                            &entry.id,
                            &entry.content,
                            &metadata_json,
                            &embedding_blob,
                            &provenance,
                            &entry.source_label,
                            &now_ms,
                        ],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "runs provenance-filtered GIN tsvector query, pgvector or BYTEA cosine branch, and RRF fusion in one async method"
    )]
    fn search_filtered<'a>(
        &'a self,
        namespace: &'a str,
        query: &'a str,
        limit: usize,
        filter: &'a MemorySearchFilter,
    ) -> MemoryFuture<'a, Result<Vec<MemoryEntry>, String>> {
        Box::pin(async move {
            let allowed = filter.resolved_provenances();
            if limit == 0 || allowed.is_empty() {
                return Ok(Vec::new());
            }
            let allowed_tags: Vec<&str> = allowed.iter().map(|p| p.as_str()).collect();
            let query_vec = if let Some(embedder) = &self.embedder {
                let v = embedder.embed(query).await?;
                (!v.is_empty()).then_some(v)
            } else {
                None
            };

            let candidate_limit = limit
                .saturating_mul(self.hybrid.candidate_multiplier.max(1))
                .max(limit);
            let candidate_limit_i64 = i64::try_from(candidate_limit).unwrap_or(i64::MAX);
            let conn = self.pool.checkout().await.map_err(|e| e.to_string())?;
            let t = &self.table;

            let mut by_id: BTreeMap<String, MemoryEntry> = BTreeMap::new();
            let mut lexical_ranked: Vec<(String, f32)> = Vec::new();

            if !query.trim().is_empty() {
                let lex_sql = format!(
                    "SELECT id, content, metadata_json, embedding, provenance, source_label,
                            ts_rank_cd(search_tsv, plainto_tsquery('simple', $2))::float4 AS rank
                     FROM {t}
                     WHERE namespace = $1
                       AND provenance = ANY($4)
                       AND search_tsv @@ plainto_tsquery('simple', $2)
                     ORDER BY rank DESC, id ASC
                     LIMIT $3"
                );
                let rows = conn
                    .query(
                        &lex_sql,
                        &[&namespace, &query, &candidate_limit_i64, &allowed_tags],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    let id: String = row.get(0);
                    let content: String = row.get(1);
                    let meta_raw: String = row.get(2);
                    let emb_blob: Option<Vec<u8>> = row.get(3);
                    let prov_raw: String = row.get(4);
                    let source_label: Option<String> = row.get(5);
                    let rank: f32 = row.get(6);
                    let provenance = decode_provenance(&prov_raw);
                    if !filter.matches(provenance) {
                        continue;
                    }
                    let metadata = serde_json::from_str::<Value>(&meta_raw).unwrap_or(Value::Null);
                    let embedding = emb_blob.as_deref().and_then(decode_embedding_le);
                    lexical_ranked.push((id.clone(), rank));
                    let _ = by_id.insert(
                        id.clone(),
                        MemoryEntry {
                            id,
                            content,
                            metadata,
                            score: Some(rank),
                            embedding,
                            provenance,
                            source_label,
                        },
                    );
                }
            }

            let Some(qvec) = query_vec.as_deref().filter(|v| !v.is_empty()) else {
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
            if self.pgvector_enabled {
                let vec_literal = format_pgvector(qvec);
                let vec_sql = format!(
                    "SELECT id, content, metadata_json, embedding, provenance, source_label,
                            (1.0 - (embedding_vec <=> $2::vector))::float4 AS sim
                     FROM {t}
                     WHERE namespace = $1
                       AND provenance = ANY($4)
                       AND embedding_vec IS NOT NULL
                     ORDER BY embedding_vec <=> $2::vector ASC, id ASC
                     LIMIT $3"
                );
                let rows = conn
                    .query(
                        &vec_sql,
                        &[
                            &namespace,
                            &vec_literal,
                            &candidate_limit_i64,
                            &allowed_tags,
                        ],
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    let id: String = row.get(0);
                    let content: String = row.get(1);
                    let meta_raw: String = row.get(2);
                    let emb_blob: Option<Vec<u8>> = row.get(3);
                    let prov_raw: String = row.get(4);
                    let source_label: Option<String> = row.get(5);
                    let sim: f32 = row.get(6);
                    let provenance = decode_provenance(&prov_raw);
                    if !filter.matches(provenance) {
                        continue;
                    }
                    let metadata = serde_json::from_str::<Value>(&meta_raw).unwrap_or(Value::Null);
                    let embedding = emb_blob.as_deref().and_then(decode_embedding_le);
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
            } else {
                let scan_sql = format!(
                    "SELECT id, content, metadata_json, embedding, provenance, source_label
                     FROM {t}
                     WHERE namespace = $1
                       AND provenance = ANY($2)
                       AND embedding IS NOT NULL"
                );
                let rows = conn
                    .query(&scan_sql, &[&namespace, &allowed_tags])
                    .await
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    let id: String = row.get(0);
                    let content: String = row.get(1);
                    let meta_raw: String = row.get(2);
                    let emb_blob: Vec<u8> = row.get(3);
                    let prov_raw: String = row.get(4);
                    let source_label: Option<String> = row.get(5);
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
        })
    }

    fn delete<'a>(
        &'a self,
        namespace: &'a str,
        id: &'a str,
    ) -> MemoryFuture<'a, Result<bool, String>> {
        Box::pin(async move {
            let conn = self.pool.checkout().await.map_err(|e| e.to_string())?;
            let sql = format!(
                "DELETE FROM {} WHERE namespace = $1 AND id = $2",
                self.table
            );
            let removed = conn
                .execute(&sql, &[&namespace, &id])
                .await
                .map_err(|e| e.to_string())?;
            Ok(removed > 0)
        })
    }

    fn clear_namespace<'a>(
        &'a self,
        namespace: &'a str,
    ) -> MemoryFuture<'a, Result<usize, String>> {
        Box::pin(async move {
            let conn = self.pool.checkout().await.map_err(|e| e.to_string())?;
            let sql = format!("DELETE FROM {} WHERE namespace = $1", self.table);
            let removed = conn
                .execute(&sql, &[&namespace])
                .await
                .map_err(|e| e.to_string())?;
            Ok(usize::try_from(removed).unwrap_or(0))
        })
    }
}

fn decode_provenance(raw: &str) -> MemoryProvenance {
    // Fail closed to ExternalUntrusted if an unexpected tag appears in storage.
    MemoryProvenance::from_tag(raw).unwrap_or(MemoryProvenance::ExternalUntrusted)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}
