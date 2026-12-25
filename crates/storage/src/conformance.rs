//! Portable `S1` conformance test suite shared by in-memory and SQLite backends.

use std::time::Duration;

use crate::clock::ManualClock;
use crate::kv::{
    BackendErrorKind, CasExpected, CasOutcome, FaultSchedule, FaultyStore, KeyValueStore,
    NamespacedStore, StorageError,
};

/// Execute the full `S1` conformance suite (`AC-S1.1`..`AC-S1.4`) against any
/// [`KeyValueStore`] driven by `clock`.
///
/// # Panics
/// Panics with a diagnostic assertion message if the backend violates any `S1`
/// contract invariant.
pub async fn verify_kv_backend<B>(store: &B, clock: &ManualClock)
where
    B: KeyValueStore + Clone,
{
    verify_basic_and_ttl(store, clock).await;
    verify_cas_and_conflicts(store, clock).await;
    verify_scan_pagination_and_special_chars(store, clock).await;
    verify_namespace_isolation(store).await;
}

async fn verify_basic_and_ttl<B: KeyValueStore>(store: &B, clock: &ManualClock) {
    // Missing vs error.
    assert_eq!(store.get("s1:missing").await, Ok(None));
    assert_eq!(store.get("").await, Err(StorageError::InvalidKey));

    // Set, overwrite, idempotent delete.
    let v1 = store.set("s1:k1", b"one", None).await.expect("set v1");
    assert_eq!(
        store.get("s1:k1").await.expect("get k1"),
        Some(b"one".to_vec())
    );
    let v2 = store.set("s1:k1", b"two", None).await.expect("set v2");
    assert!(v2 > v1);
    assert_eq!(
        store.get("s1:k1").await.expect("get k1 v2"),
        Some(b"two".to_vec())
    );
    assert!(store.delete("s1:k1").await.expect("first delete"));
    assert!(
        !store
            .delete("s1:k1")
            .await
            .expect("second delete idempotent")
    );
    assert_eq!(store.get("s1:k1").await.expect("gone"), None);

    // Explicit TTL cleared by overwrite.
    store
        .set("s1:ttl-clear", b"temp", Some(Duration::from_secs(5)))
        .await
        .expect("set ttl");
    store
        .set("s1:ttl-clear", b"perm", None)
        .await
        .expect("clear ttl");
    clock.advance(Duration::from_secs(10));
    assert_eq!(
        store.get("s1:ttl-clear").await.expect("still present"),
        Some(b"perm".to_vec())
    );

    // Exact boundary expiration in get, scan, and compare_and_set.
    store
        .set(
            "s1:exp:boundary",
            b"alive",
            Some(Duration::from_millis(500)),
        )
        .await
        .expect("set boundary");
    clock.advance(Duration::from_millis(499));
    assert_eq!(
        store.get("s1:exp:boundary").await.expect("before boundary"),
        Some(b"alive".to_vec())
    );
    clock.advance(Duration::from_millis(1));
    assert_eq!(
        store
            .get("s1:exp:boundary")
            .await
            .expect("at exact boundary"),
        None
    );
    let scan_after = store
        .scan_all("s1:exp:", 10)
        .await
        .expect("scan after expiry");
    assert!(scan_after.is_empty());

    // Expired key acts as absent for compare_and_set(Absent).
    let recreated = store
        .compare_and_set("s1:exp:boundary", CasExpected::Absent, b"reborn", None)
        .await
        .expect("cas absent on expired");
    assert!(matches!(recreated, CasOutcome::Applied(_)));
    assert_eq!(
        store.get("s1:exp:boundary").await.expect("reborn"),
        Some(b"reborn".to_vec())
    );
}

async fn verify_cas_and_conflicts<B: KeyValueStore + Clone>(store: &B, clock: &ManualClock) {
    // Creation when absent, replacement on expected version, rejection on stale version.
    let CasOutcome::Applied(v1) = store
        .compare_and_set(
            "s1:cas",
            CasExpected::Absent,
            b"v1",
            Some(Duration::from_secs(10)),
        )
        .await
        .expect("cas create")
    else {
        panic!("expected CAS creation to succeed");
    };

    // Stale CAS must conflict without mutating value or extending TTL.
    let stale_conflict = store
        .compare_and_set(
            "s1:cas",
            CasExpected::Absent,
            b"bad",
            Some(Duration::from_secs(999)),
        )
        .await
        .expect("conflict is Ok(CasOutcome::Conflict), not Err");
    assert!(matches!(stale_conflict, CasOutcome::Conflict(Some(ref cur)) if cur.version == v1));

    // Confirm loser did not extend TTL past the original 10 s.
    clock.advance(Duration::from_secs(9));
    assert_eq!(
        store.get("s1:cas").await.expect("still alive"),
        Some(b"v1".to_vec())
    );
    clock.advance(Duration::from_secs(1));
    assert_eq!(
        store.get("s1:cas").await.expect("expired on original TTL"),
        None
    );

    // Recreate and verify exact-version CAS + race between two writers.
    let CasOutcome::Applied(base_ver) = store
        .compare_and_set("s1:race", CasExpected::Absent, b"0", None)
        .await
        .expect("init race")
    else {
        panic!("expected init race");
    };
    let s1 = store.clone();
    let s2 = store.clone();
    let (r1, r2) = (
        s1.compare_and_set("s1:race", CasExpected::Version(base_ver), b"winner-1", None)
            .await
            .expect("race 1"),
        s2.compare_and_set("s1:race", CasExpected::Version(base_ver), b"winner-2", None)
            .await
            .expect("race 2"),
    );
    let applied = usize::from(matches!(r1, CasOutcome::Applied(_)))
        + usize::from(matches!(r2, CasOutcome::Applied(_)));
    let conflicts = usize::from(matches!(r1, CasOutcome::Conflict(_)))
        + usize::from(matches!(r2, CasOutcome::Conflict(_)));
    assert_eq!(applied, 1);
    assert_eq!(conflicts, 1);

    // Backend error preserves category and stays distinct from CAS conflict.
    let faulty = FaultyStore::new(
        store.clone(),
        FaultSchedule {
            fail_cas_on: Some(1),
            kind: Some(BackendErrorKind::Busy),
            ..FaultSchedule::default()
        },
    );
    let err = faulty
        .compare_and_set("s1:race", CasExpected::Absent, b"x", None)
        .await
        .expect_err("backend error");
    assert_eq!(err.backend_kind(), Some(BackendErrorKind::Busy));
}

async fn verify_scan_pagination_and_special_chars<B: KeyValueStore + Clone>(
    store: &B,
    clock: &ManualClock,
) {
    let prefix = "s1:scan_%*?_";
    let expected_keys = [
        format!("{prefix}a_1"),
        format!("{prefix}b%2"),
        format!("{prefix}c*3"),
        format!("{prefix}d?4"),
        format!("{prefix}e_привет_🦀"),
    ];
    for (idx, k) in expected_keys.iter().enumerate() {
        store
            .set(k, format!("val-{idx}").as_bytes(), None)
            .await
            .expect("seed scan key");
    }
    // Distractor outside prefix (would match if `_` or `%` were wildcards).
    store
        .set("s1:scanX%X?Xother", b"distractor", None)
        .await
        .expect("seed distractor");

    // Partial pages (limit 2 over 5 keys -> 2 + 2 + 1).
    let collected = store.scan_all(prefix, 2).await.expect("scan_all partial");
    let got_keys: Vec<String> = collected.into_iter().map(|(k, _)| k).collect();
    assert_eq!(got_keys, expected_keys);

    // Exact-size page (limit 5 over 5 keys).
    let exact = store.scan(prefix, None, 5).await.expect("exact page");
    assert_eq!(exact.entries.len(), 5);
    assert_eq!(exact.next_cursor, None);

    // Empty page with continuation when the first page consists solely of expired keys.
    let exp_prefix = "s1:epage:";
    store
        .set("s1:epage:1", b"old1", Some(Duration::from_millis(10)))
        .await
        .expect("e1");
    store
        .set("s1:epage:2", b"old2", Some(Duration::from_millis(10)))
        .await
        .expect("e2");
    store.set("s1:epage:3", b"live", None).await.expect("e3");
    clock.advance(Duration::from_millis(10));
    let collected_live = store
        .scan_all(exp_prefix, 2)
        .await
        .expect("empty page continuation");
    assert_eq!(
        collected_live,
        vec![("s1:epage:3".to_owned(), b"live".to_vec())]
    );

    // Error on page two propagates cleanly.
    let faulty_scan = FaultyStore::new(
        store.clone(),
        FaultSchedule {
            fail_scan_on: Some(2),
            kind: Some(BackendErrorKind::Io),
            ..FaultSchedule::default()
        },
    );
    let err = faulty_scan
        .scan_all(prefix, 2)
        .await
        .expect_err("page 2 error");
    assert_eq!(err.backend_kind(), Some(BackendErrorKind::Io));
}

async fn verify_namespace_isolation<B: KeyValueStore + Clone>(store: &B) {
    let bot_a = NamespacedStore::new(store.clone(), "bot:1").expect("ns a");
    let bot_b = NamespacedStore::new(store.clone(), "bot:2").expect("ns b");
    bot_a
        .set("user:42", b"alice", None)
        .await
        .expect("bot a set");
    bot_b.set("user:42", b"bob", None).await.expect("bot b set");
    assert_eq!(
        bot_a.get("user:42").await.expect("get a"),
        Some(b"alice".to_vec())
    );
    assert_eq!(
        bot_b.get("user:42").await.expect("get b"),
        Some(b"bob".to_vec())
    );
    assert_eq!(
        bot_a.scan_all("user:", 10).await.expect("scan a"),
        vec![("user:42".to_owned(), b"alice".to_vec())]
    );
}
