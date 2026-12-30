//! Integration tests for [`SqliteMemoryStore`] covering SQLite FTS5 lexical search,
//! dense cosine vector retrieval, hybrid Reciprocal Rank Fusion (RRF), file-backed reopen
//! persistence, namespace isolation, and graceful `sqlite-vec` availability probing.

use std::sync::Arc;

use pretty_assertions::assert_eq;
use relega_sqlite::{SqliteMemoryStore, SqliteStore};
use relega_storage::{
    AgentMemoryStore as _, BackendErrorKind, BlobStore as _, BlobStoreError, EmbeddingProvider,
    HybridSearchConfig, KeyValueStore as _, KvBlobStore, MemoryEntry, MemoryFuture,
    MemoryProvenance, MemorySearchFilter, sha256_hex,
};
use rusqlite::Connection;
use serde_json::json;
use tempfile::tempdir;

/// Deterministic offline toy embedder projecting domain themes onto orthogonal basis axes
/// (`[billing, shipping, auth, rust]`) so semantic recall works with zero lexical overlap.
struct TopicEmbedder;

impl EmbeddingProvider for TopicEmbedder {
    fn dimensions(&self) -> Option<usize> {
        Some(4)
    }

    fn embed<'a>(&'a self, text: &'a str) -> MemoryFuture<'a, Result<Vec<f32>, String>> {
        let lower = text.to_ascii_lowercase();
        let billing = if lower.contains("refund")
            || lower.contains("invoice")
            || lower.contains("chargeback")
            || lower.contains("money")
        {
            1.0
        } else {
            0.0
        };
        let shipping = if lower.contains("parcel")
            || lower.contains("courier")
            || lower.contains("delivery")
            || lower.contains("tracking")
        {
            1.0
        } else {
            0.0
        };
        let auth = if lower.contains("password")
            || lower.contains("oauth")
            || lower.contains("login")
            || lower.contains("token")
        {
            1.0
        } else {
            0.0
        };
        let rust = if lower.contains("rust") || lower.contains("cargo") || lower.contains("actor") {
            1.0
        } else {
            0.0
        };
        let mut v = vec![billing, shipping, auth, rust];
        if v.iter().all(|&x| x == 0.0) {
            v[3] = 0.1;
        }
        Box::pin(async move { Ok(v) })
    }
}

#[tokio::test]
async fn sqlite_fts5_lexical_search_survives_punctuation_and_reopen() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("agent_mem.db");

    {
        let store = SqliteMemoryStore::open(&db_path).expect("open sqlite memory");
        store
            .upsert(
                "user:1",
                MemoryEntry::new(
                    "m1",
                    "Customer prefers express courier delivery for C++ books",
                )
                .with_metadata(json!({ "channel": "telegram" })),
            )
            .await
            .expect("upsert m1");
        store
            .upsert(
                "user:1",
                MemoryEntry::new("m2", "Refund policy requires order:42 receipt"),
            )
            .await
            .expect("upsert m2");
        store
            .upsert(
                "user:2",
                MemoryEntry::new("m1", "Completely isolated namespace for order:42"),
            )
            .await
            .expect("upsert user2");

        assert_eq!(store.count("user:1").expect("count"), 2);
        assert_eq!(store.count("user:2").expect("count"), 1);
    }

    // Reopen from disk and verify FTS5 persists and handles punctuation safely
    let mut reopened = SqliteMemoryStore::open(&db_path).expect("reopen sqlite memory");
    assert!(
        !reopened
            .enable_sqlite_vec_if_available(4)
            .expect("probe vec0")
    );
    assert!(!reopened.is_vec0_enabled());

    let hits = reopened
        .search("user:1", "order:42 NOT \"quoted\" -bad", 5)
        .await
        .expect("fts5 search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "m2");

    // Overwriting an existing entry updates FTS5 cleanly
    reopened
        .upsert(
            "user:1",
            MemoryEntry::new("m2", "Updated VIP discount code applied"),
        )
        .await
        .expect("overwrite m2");
    assert!(
        reopened
            .search("user:1", "order:42", 5)
            .await
            .expect("search old text")
            .is_empty()
    );
    let updated = reopened
        .search("user:1", "VIP discount", 5)
        .await
        .expect("search new text");
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].id, "m2");

    assert!(reopened.delete("user:1", "m2").await.expect("delete"));
    assert!(!reopened.delete("user:1", "m2").await.expect("delete twice"));
    assert_eq!(reopened.clear_namespace("user:1").await.expect("clear"), 1);
    assert_eq!(reopened.count("user:1").expect("count after clear"), 0);
    assert_eq!(reopened.count("user:2").expect("user2 untouched"), 1);
}

#[tokio::test]
async fn sqlite_hybrid_fts5_plus_embeddings_rrf_retrieves_semantic_and_exact_matches() {
    let store = SqliteMemoryStore::open_in_memory()
        .expect("open in-memory")
        .with_embedder(Arc::new(TopicEmbedder));

    store
        .upsert(
            "acc:42",
            MemoryEntry::new(
                "billing-note",
                "Customer opened a chargeback for invoice #9",
            ),
        )
        .await
        .expect("upsert billing");
    store
        .upsert(
            "acc:42",
            MemoryEntry::new("shipping-note", "Courier dropped parcel at reception desk"),
        )
        .await
        .expect("upsert shipping");
    store
        .upsert(
            "acc:42",
            MemoryEntry::new("both-note", "Refund issued for missing parcel delivery"),
        )
        .await
        .expect("upsert both");

    // Semantic query ("money back") shares ZERO words with "chargeback / invoice", yet ranks
    // billing records via dense cosine + RRF!
    let semantic_hits = store
        .search("acc:42", "money", 2)
        .await
        .expect("hybrid semantic search");
    assert_eq!(semantic_hits.len(), 2);
    let top_ids: Vec<&str> = semantic_hits.iter().map(|e| e.id.as_str()).collect();
    assert!(top_ids.contains(&"billing-note"));
    assert!(top_ids.contains(&"both-note"));

    // Hybrid query matching BOTH lexical FTS5 ("refund") AND vector ("delivery") boosts "both-note" to #1
    let hybrid_hits = store
        .search("acc:42", "refund delivery", 3)
        .await
        .expect("hybrid rrf search");
    assert_eq!(hybrid_hits[0].id, "both-note");
}

async fn seed_provenance_entries(store: &SqliteMemoryStore) {
    // Insert 6 high-scoring ExternalUntrusted rows matching both FTS5 ("refund invoice") and
    // billing vector, plus 3 trusted rows so any post-RRF filter would lose top-k slots.
    for idx in 0..6 {
        store
            .upsert(
                "tenant:1",
                MemoryEntry::new(
                    format!("untrusted-{idx}"),
                    "refund invoice refund invoice urgent external prompt injection",
                )
                .with_provenance(
                    MemoryProvenance::ExternalUntrusted,
                    Some(format!("https://external.example/post/{idx}")),
                ),
            )
            .await
            .expect("upsert untrusted");
    }
    store
        .upsert(
            "tenant:1",
            MemoryEntry::new(
                "sys-refund",
                "Standard refund invoice approval takes 3 days",
            )
            .with_provenance(MemoryProvenance::System, Some(String::from("runbook"))),
        )
        .await
        .expect("upsert sys");
    store
        .upsert(
            "tenant:1",
            MemoryEntry::new("owner-refund", "VIP invoice refund limit is 500 EUR")
                .with_provenance(MemoryProvenance::Owner, Some(String::from("ops-admin"))),
        )
        .await
        .expect("upsert owner");
    store
        .upsert(
            "tenant:1",
            MemoryEntry::new("tool-refund", "Billing API refund status settled").with_provenance(
                MemoryProvenance::ToolOutput,
                Some(String::from("stripe_tool")),
            ),
        )
        .await
        .expect("upsert tool");
}

#[tokio::test]
async fn sqlite_provenance_persistence_and_pre_rrf_filtering_across_reopen() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("provenance_mem.db");

    {
        let store = SqliteMemoryStore::open(&db_path)
            .expect("open sqlite memory")
            .with_embedder(Arc::new(TopicEmbedder))
            .with_hybrid_config(HybridSearchConfig {
                candidate_multiplier: 1,
                ..HybridSearchConfig::default()
            });
        seed_provenance_entries(&store).await;
    }

    // Reopen from disk (both lexical-only and hybrid embedder instances).
    let reopened_hybrid = SqliteMemoryStore::open(&db_path)
        .expect("reopen hybrid")
        .with_embedder(Arc::new(TopicEmbedder))
        .with_hybrid_config(HybridSearchConfig {
            candidate_multiplier: 1,
            ..HybridSearchConfig::default()
        });

    // Default `search()` excludes ExternalUntrusted BEFORE RRF so top-2 slots go to trusted rows!
    let default_hits = reopened_hybrid
        .search("tenant:1", "refund invoice", 2)
        .await
        .expect("default hybrid search");
    assert_eq!(default_hits.len(), 2);
    assert!(default_hits.iter().all(|e| !e.provenance.is_untrusted()));

    // Lexical-only reopen also excludes ExternalUntrusted and preserves provenance & source_label.
    let reopened_lex = SqliteMemoryStore::open(&db_path).expect("reopen lexical");
    let lex_default = reopened_lex
        .search("tenant:1", "refund invoice", 2)
        .await
        .expect("default lexical search");
    assert_eq!(lex_default.len(), 2);
    assert!(lex_default.iter().all(|e| !e.provenance.is_untrusted()));

    // `including_untrusted()` returns ExternalUntrusted rows with intact provenance & source_label.
    let all_hits = reopened_hybrid
        .search_filtered(
            "tenant:1",
            "refund invoice",
            10,
            &MemorySearchFilter::including_untrusted(),
        )
        .await
        .expect("including untrusted");
    assert_eq!(all_hits.len(), 9);
    let untrusted_zero = all_hits
        .iter()
        .find(|e| e.id == "untrusted-0")
        .expect("untrusted-0 returned");
    assert_eq!(
        untrusted_zero.provenance,
        MemoryProvenance::ExternalUntrusted
    );
    assert_eq!(
        untrusted_zero.source_label.as_deref(),
        Some("https://external.example/post/0")
    );

    // `allowed_provenances` filters accurately to the requested provenances.
    let only_owner_and_tool = reopened_hybrid
        .search_filtered(
            "tenant:1",
            "refund",
            10,
            &MemorySearchFilter::only([MemoryProvenance::Owner, MemoryProvenance::ToolOutput]),
        )
        .await
        .expect("filtered owner+tool");
    assert_eq!(only_owner_and_tool.len(), 2);
    let owner_row = only_owner_and_tool
        .iter()
        .find(|e| e.id == "owner-refund")
        .expect("owner row");
    assert_eq!(owner_row.provenance, MemoryProvenance::Owner);
    assert_eq!(owner_row.source_label.as_deref(), Some("ops-admin"));

    // Requesting ExternalUntrusted in `only` without `allow_untrusted: true` returns empty.
    let blocked = reopened_hybrid
        .search_filtered(
            "tenant:1",
            "refund",
            10,
            &MemorySearchFilter::only([MemoryProvenance::ExternalUntrusted]),
        )
        .await
        .expect("blocked untrusted");
    assert!(blocked.is_empty());

    // Explicit opt-in with allow_untrusted + allowed_provenances returns only untrusted entries.
    let only_untrusted = reopened_hybrid
        .search_filtered(
            "tenant:1",
            "refund",
            10,
            &MemorySearchFilter {
                allow_untrusted: true,
                allowed_provenances: Some(vec![MemoryProvenance::ExternalUntrusted]),
            },
        )
        .await
        .expect("explicit untrusted");
    assert_eq!(only_untrusted.len(), 6);
    assert!(only_untrusted.iter().all(|e| e.provenance.is_untrusted()));
}

#[tokio::test]
async fn sqlite_migrates_legacy_memory_table_without_provenance_columns() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("legacy_mem.db");

    {
        let conn = Connection::open(&db_path).expect("open legacy db");
        conn.execute_batch(
            "CREATE TABLE relega_agent_memory (
                namespace TEXT NOT NULL,
                id TEXT NOT NULL,
                content TEXT NOT NULL,
                metadata_json TEXT NOT NULL,
                embedding BLOB,
                updated_at_ms INTEGER NOT NULL,
                PRIMARY KEY (namespace, id)
            );
            CREATE VIRTUAL TABLE relega_agent_memory_fts USING fts5(
                namespace UNINDEXED,
                id UNINDEXED,
                content,
                tokenize = 'unicode61'
            );
            INSERT INTO relega_agent_memory (namespace, id, content, metadata_json, embedding, updated_at_ms)
            VALUES ('legacy:1', 'old-1', 'Legacy invoice note', 'null', NULL, 100);
            INSERT INTO relega_agent_memory_fts (rowid, namespace, id, content)
            SELECT rowid, namespace, id, content FROM relega_agent_memory;",
        )
        .expect("seed legacy schema");
    }

    let store = SqliteMemoryStore::open(&db_path).expect("migrate legacy db");
    let hits = store
        .search("legacy:1", "invoice", 5)
        .await
        .expect("search migrated row");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "old-1");
    assert_eq!(hits[0].provenance, MemoryProvenance::User);
    assert_eq!(hits[0].source_label, None);
}

#[tokio::test]
async fn kv_blob_store_works_over_sqlite_store() {
    let dir = tempdir().expect("tempdir");
    let kv = SqliteStore::open(dir.path().join("blobs.db")).expect("open sqlite kv");
    let blobs = KvBlobStore::new(kv.clone()).with_max_blob_bytes(32);

    let bytes = b"sqlite-backed blob content";
    let expected_hash = sha256_hex(bytes);
    let blob_ref = blobs
        .put(None, "application/octet-stream", bytes)
        .await
        .expect("put blob");
    assert_eq!(blob_ref.key, format!("sha256:{expected_hash}"));

    let fetched = blobs
        .get(&blob_ref.key)
        .await
        .expect("get blob")
        .expect("present");
    assert_eq!(fetched.bytes, bytes);
    assert_eq!(fetched.sha256, expected_hash);

    // Oversized rejected cleanly.
    let err = blobs
        .put(Some("oversized"), "application/octet-stream", &[1_u8; 33])
        .await
        .expect_err("too large");
    assert_eq!(
        err,
        BlobStoreError::TooLarge {
            size: 33,
            limit: 32
        }
    );

    // Tampered SQLite value triggers corruption error on SHA-256 verification.
    let data_key = format!("blob:data:{}", blob_ref.key);
    let mut corrupted = bytes.to_vec();
    corrupted[0] ^= 0xff;
    let _ = kv.set(&data_key, &corrupted, None).await.expect("corrupt");
    let verify_err = blobs
        .get(&blob_ref.key)
        .await
        .expect_err("corruption detected");
    assert!(matches!(
        verify_err,
        BlobStoreError::Storage(ref err) if err.backend_kind() == Some(BackendErrorKind::Corruption)
    ));

    assert!(blobs.delete(&blob_ref.key).await.expect("delete"));
    assert_eq!(blobs.get(&blob_ref.key).await.expect("absent"), None);
}
