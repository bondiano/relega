//! Integration tests for [`SqliteMemoryStore`] covering SQLite FTS5 lexical search,
//! dense cosine vector retrieval, hybrid Reciprocal Rank Fusion (RRF), file-backed reopen
//! persistence, namespace isolation, and graceful `sqlite-vec` availability probing.

use std::sync::Arc;

use pretty_assertions::assert_eq;
use relega_sqlite::SqliteMemoryStore;
use relega_storage::{AgentMemoryStore as _, EmbeddingProvider, MemoryEntry, MemoryFuture};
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
