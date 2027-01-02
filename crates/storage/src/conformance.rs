//! Portable key-value conformance test suite shared by in-memory, SQLite, PostgreSQL,
//! Redis, and Valkey backends.

use std::collections::BTreeSet;
use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use crate::clock::ManualClock;
use crate::kv::{
    BackendErrorKind, CasExpected, CasOutcome, FaultSchedule, FaultyStore, KeyValueStore,
    NamespacedStore, StorageError, Version,
};

/// Scan ordering guarantee verified by the key-value conformance suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanOrder {
    /// Strict ascending lexicographic order and exact page boundaries (Memory, SQLite, PostgreSQL).
    Ordered,
    /// Unordered opaque-cursor scan (Redis/Valkey native `SCAN`), verified for complete key
    /// set coverage, special-character literal prefix filtering, and multi-page error propagation.
    Unordered,
}

/// Policy describing how key [`Version`] behaves when a deleted key is recreated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VersionResetPolicy {
    /// Local single-node stores (`MemoryStore`, SQLite, PostgreSQL, Redis) remove deleted rows
    /// and restart versions at `Version(1)` upon re-creation.
    ResetToOneOnDelete,
    /// Distributed replicated KV stores (`K01`–`K06`) retain a persisted high-water version
    /// tombstone across deletes/expirations so re-creation strictly increments the version
    /// (`recreated > prior`) and stale CAS/CAD calls can never succeed after delete + recreate.
    MonotonicAcrossDelete,
}

/// Execute the full key-value conformance suite (CRUD, TTL expiry, atomic CAS/CAD,
/// prefix scanning, namespacing, and fault propagation) against any [`KeyValueStore`]
/// driven by a deterministic [`ManualClock`] with strict scan ordering.
///
/// # Panics
/// Panics with a diagnostic assertion message if the backend violates any
/// [`KeyValueStore`] contract invariant.
pub async fn verify_kv_backend<B>(store: &B, clock: &ManualClock)
where
    B: KeyValueStore + Clone,
{
    verify_kv_backend_with(store, clock, ScanOrder::Ordered).await;
}

/// Execute the key-value conformance suite with a selectable [`ScanOrder`] driven by `clock`.
///
/// # Panics
/// Panics with a diagnostic assertion message if the backend violates any
/// [`KeyValueStore`] contract invariant.
pub async fn verify_kv_backend_with<B>(store: &B, clock: &ManualClock, scan_order: ScanOrder)
where
    B: KeyValueStore + Clone,
{
    verify_kv_backend_with_policy(
        store,
        clock,
        scan_order,
        VersionResetPolicy::ResetToOneOnDelete,
    )
    .await;
}

/// Execute the key-value conformance suite with explicit [`ScanOrder`] and [`VersionResetPolicy`].
///
/// # Panics
/// Panics with a diagnostic assertion message if the backend violates any
/// [`KeyValueStore`] contract invariant.
pub async fn verify_kv_backend_with_policy<B>(
    store: &B,
    clock: &ManualClock,
    scan_order: ScanOrder,
    version_policy: VersionResetPolicy,
) where
    B: KeyValueStore + Clone,
{
    let driver = TtlDriver {
        ttl: Duration::from_millis(500),
        pre_expiry_wait: Duration::from_millis(499),
        cross_expiry_wait: Duration::from_millis(1),
        advance: |d| async move {
            clock.advance(d);
        },
    };
    verify_kv_backend_driven(store, scan_order, version_policy, &driver).await;
}

/// Execute the key-value conformance suite against a real-clock backend using native
/// server TTLs (such as Redis or Valkey `PX` expiry) driven by an async `sleep` function.
///
/// # Panics
/// Panics with a diagnostic assertion message if the backend violates any
/// [`KeyValueStore`] contract invariant.
pub async fn verify_kv_backend_realtime<B, F, Fut>(
    store: &B,
    scan_order: ScanOrder,
    short_ttl: Duration,
    wait_after_expiry: Duration,
    sleep: F,
) where
    B: KeyValueStore + Clone,
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    let driver = TtlDriver {
        ttl: short_ttl,
        pre_expiry_wait: Duration::ZERO,
        cross_expiry_wait: wait_after_expiry,
        advance: sleep,
    };
    verify_kv_backend_driven(
        store,
        scan_order,
        VersionResetPolicy::ResetToOneOnDelete,
        &driver,
    )
    .await;
}

struct TtlDriver<F> {
    ttl: Duration,
    pre_expiry_wait: Duration,
    cross_expiry_wait: Duration,
    advance: F,
}

impl<F, Fut> TtlDriver<F>
where
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    async fn wait_before_expiry(&self) {
        if !self.pre_expiry_wait.is_zero() {
            (self.advance)(self.pre_expiry_wait).await;
        }
    }

    async fn wait_cross_expiry(&self) {
        (self.advance)(self.cross_expiry_wait).await;
    }

    async fn wait_full_expiry(&self) {
        let total = if self.pre_expiry_wait.is_zero() {
            self.cross_expiry_wait
        } else {
            self.pre_expiry_wait.saturating_add(self.cross_expiry_wait)
        };
        (self.advance)(total).await;
    }
}

async fn verify_kv_backend_driven<B, F, Fut>(
    store: &B,
    scan_order: ScanOrder,
    version_policy: VersionResetPolicy,
    driver: &TtlDriver<F>,
) where
    B: KeyValueStore + Clone,
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    verify_basic_and_ttl(store, driver).await;
    verify_cas_and_conflicts(store, driver).await;
    verify_compare_and_delete(store, version_policy, driver).await;
    verify_scan_pagination_and_special_chars(store, scan_order, driver).await;
    verify_namespace_isolation(store).await;
}

async fn verify_basic_and_ttl<B, F, Fut>(store: &B, driver: &TtlDriver<F>)
where
    B: KeyValueStore,
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    verify_basic_crud(store).await;

    // Explicit TTL cleared by overwrite.
    store
        .set("s1:ttl-clear", b"temp", Some(driver.ttl))
        .await
        .expect("set ttl");
    store
        .set("s1:ttl-clear", b"perm", None)
        .await
        .expect("clear ttl");
    driver.wait_full_expiry().await;
    assert_eq!(
        store.get("s1:ttl-clear").await.expect("still present"),
        Some(b"perm".to_vec())
    );

    // Boundary/server TTL expiration in get, scan, and compare_and_set.
    store
        .set("s1:exp:boundary", b"alive", Some(driver.ttl))
        .await
        .expect("set boundary");
    driver.wait_before_expiry().await;
    assert_eq!(
        store.get("s1:exp:boundary").await.expect("before boundary"),
        Some(b"alive".to_vec())
    );
    driver.wait_cross_expiry().await;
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

async fn verify_basic_crud<B: KeyValueStore>(store: &B) {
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
}

async fn verify_cas_and_conflicts<B, F, Fut>(store: &B, driver: &TtlDriver<F>)
where
    B: KeyValueStore + Clone,
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    // Creation when absent, replacement on expected version, rejection on stale version.
    let CasOutcome::Applied(v1) = store
        .compare_and_set("s1:cas", CasExpected::Absent, b"v1", Some(driver.ttl))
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
            Some(Duration::from_secs(60)),
        )
        .await
        .expect("conflict is Ok(CasOutcome::Conflict), not Err");
    assert!(matches!(stale_conflict, CasOutcome::Conflict(Some(ref cur)) if cur.version == v1));

    // Confirm loser did not extend TTL past the original duration.
    driver.wait_before_expiry().await;
    assert_eq!(
        store.get("s1:cas").await.expect("still alive"),
        Some(b"v1".to_vec())
    );
    driver.wait_cross_expiry().await;
    assert_eq!(
        store.get("s1:cas").await.expect("expired on original TTL"),
        None
    );

    verify_cas_race_and_fault(store).await;
}

async fn verify_cas_race_and_fault<B: KeyValueStore + Clone>(store: &B) {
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

    // Zero-duration CAS expiry (used by ReservationStore::release fencing).
    let CasOutcome::Applied(zver) = store
        .compare_and_set("s1:zero-ttl", CasExpected::Absent, b"held", None)
        .await
        .expect("init zero-ttl")
    else {
        panic!("expected zero-ttl create");
    };
    let rel = store
        .compare_and_set(
            "s1:zero-ttl",
            CasExpected::Version(zver),
            b"released",
            Some(Duration::ZERO),
        )
        .await
        .expect("zero-ttl cas");
    assert!(matches!(rel, CasOutcome::Applied(_)));
    assert_eq!(store.get("s1:zero-ttl").await.expect("expired zero"), None);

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

async fn join2<F1, F2>(f1: F1, f2: F2) -> (F1::Output, F2::Output)
where
    F1: Future,
    F2: Future,
{
    let mut f1 = pin!(f1);
    let mut f2 = pin!(f2);
    let mut out1: Option<F1::Output> = None;
    let mut out2: Option<F2::Output> = None;
    poll_fn(|cx| {
        if out1.is_none()
            && let Poll::Ready(val) = f1.as_mut().poll(cx)
        {
            out1 = Some(val);
        }
        if out2.is_none()
            && let Poll::Ready(val) = f2.as_mut().poll(cx)
        {
            out2 = Some(val);
        }
        if out1.is_some()
            && out2.is_some()
            && let (Some(v1), Some(v2)) = (out1.take(), out2.take())
        {
            Poll::Ready((v1, v2))
        } else {
            Poll::Pending
        }
    })
    .await
}

async fn verify_compare_and_delete<B, F, Fut>(
    store: &B,
    version_policy: VersionResetPolicy,
    driver: &TtlDriver<F>,
) where
    B: KeyValueStore + Clone,
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    verify_compare_and_delete_ttl(store, driver).await;
    verify_compare_and_delete_match(store, version_policy).await;
    verify_compare_and_delete_races(store).await;
}

async fn verify_compare_and_delete_ttl<B, F, Fut>(store: &B, driver: &TtlDriver<F>)
where
    B: KeyValueStore,
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    // Invalid keys and missing keys.
    assert_eq!(
        store.compare_and_delete("", Version(1)).await,
        Err(StorageError::InvalidKey)
    );
    assert_eq!(
        store.compare_and_delete("bad\0key", Version(1)).await,
        Err(StorageError::InvalidKey)
    );
    assert_eq!(
        store.compare_and_delete("s1:cad:missing", Version(1)).await,
        Ok(false)
    );

    // Wrong version returns Ok(false) and preserves both value and original TTL.
    let ttl_ver = store
        .set("s1:cad:wrong-ver", b"keep-me", Some(driver.ttl))
        .await
        .expect("set cad wrong-ver");
    let bogus_ver = Version(ttl_ver.0.saturating_add(99));
    assert_eq!(
        store
            .compare_and_delete("s1:cad:wrong-ver", bogus_ver)
            .await,
        Ok(false)
    );
    driver.wait_before_expiry().await;
    assert_eq!(
        store
            .get("s1:cad:wrong-ver")
            .await
            .expect("value preserved before expiry"),
        Some(b"keep-me".to_vec())
    );
    driver.wait_cross_expiry().await;
    assert_eq!(
        store
            .get("s1:cad:wrong-ver")
            .await
            .expect("original TTL preserved"),
        None
    );

    // Expired key at exact boundary returns Ok(false).
    let exp_ver = store
        .set("s1:cad:expired", b"ephemeral", Some(driver.ttl))
        .await
        .expect("set cad expired");
    driver.wait_before_expiry().await;
    assert_eq!(
        store
            .get("s1:cad:expired")
            .await
            .expect("live before boundary"),
        Some(b"ephemeral".to_vec())
    );
    driver.wait_cross_expiry().await;
    assert_eq!(
        store.compare_and_delete("s1:cad:expired", exp_ver).await,
        Ok(false)
    );
    assert_eq!(
        store.get("s1:cad:expired").await.expect("expired absent"),
        None
    );
}

async fn verify_compare_and_delete_match<B: KeyValueStore>(
    store: &B,
    version_policy: VersionResetPolicy,
) {
    // Matching version deletes cleanly so subsequent get is None and set/CAS start fresh.
    let v1 = store
        .set("s1:cad:match", b"v1", None)
        .await
        .expect("set v1");
    let v2 = store
        .set("s1:cad:match", b"v2", None)
        .await
        .expect("set v2");
    assert!(v2 > v1);
    assert_eq!(
        store.compare_and_delete("s1:cad:match", v1).await,
        Ok(false)
    );
    assert_eq!(store.compare_and_delete("s1:cad:match", v2).await, Ok(true));
    assert_eq!(
        store.compare_and_delete("s1:cad:match", v2).await,
        Ok(false)
    );
    assert_eq!(store.get("s1:cad:match").await.expect("gone"), None);
    assert_eq!(
        store.get_versioned("s1:cad:match").await.expect("gone ver"),
        None
    );

    let CasOutcome::Applied(fresh_ver) = store
        .compare_and_set("s1:cad:match", CasExpected::Absent, b"fresh", None)
        .await
        .expect("cas absent after cad")
    else {
        panic!("expected CasExpected::Absent to succeed after compare_and_delete");
    };
    assert_eq!(
        store.get("s1:cad:match").await.expect("fresh"),
        Some(b"fresh".to_vec())
    );
    assert_eq!(
        store.compare_and_delete("s1:cad:match", fresh_ver).await,
        Ok(true)
    );
    let reseeded_ver = store
        .set("s1:cad:match", b"reseeded", None)
        .await
        .expect("set after cad");
    match version_policy {
        VersionResetPolicy::ResetToOneOnDelete => {
            assert_eq!(reseeded_ver, Version(1));
        }
        VersionResetPolicy::MonotonicAcrossDelete => {
            assert!(
                reseeded_ver > fresh_ver,
                "monotonic KV version must strictly increase after delete + recreate ({reseeded_ver:?} vs {fresh_ver:?})"
            );
            let stale_cas = store
                .compare_and_set(
                    "s1:cad:match",
                    CasExpected::Version(fresh_ver),
                    b"stale",
                    None,
                )
                .await
                .expect("stale cas after delete+recreate must conflict");
            assert!(matches!(stale_cas, CasOutcome::Conflict(Some(_))));
            assert_eq!(
                store.compare_and_delete("s1:cad:match", fresh_ver).await,
                Ok(false)
            );
        }
    }
    assert_eq!(
        store.get("s1:cad:match").await.expect("reseeded"),
        Some(b"reseeded".to_vec())
    );
}

async fn verify_compare_and_delete_races<B: KeyValueStore + Clone>(store: &B) {
    // Concurrent compare_and_delete vs compare_and_delete on same version: at most one winner.
    let cad_ver = store
        .set("s1:cad:race-cad", b"once", None)
        .await
        .expect("init cad race");
    let s1 = store.clone();
    let s2 = store.clone();
    let (d1, d2) = join2(
        s1.compare_and_delete("s1:cad:race-cad", cad_ver),
        s2.compare_and_delete("s1:cad:race-cad", cad_ver),
    )
    .await;
    let cad_winners = usize::from(d1.expect("cad 1")) + usize::from(d2.expect("cad 2"));
    assert_eq!(cad_winners, 1);
    assert_eq!(store.get("s1:cad:race-cad").await.expect("deleted"), None);

    // Concurrent compare_and_delete vs compare_and_set on same version: at most one winner.
    let update_ver = store
        .set("s1:cad:race-cas", b"initial", None)
        .await
        .expect("init cad vs cas");
    let s1 = store.clone();
    let s2 = store.clone();
    let (del_res, cas_res) = join2(
        s1.compare_and_delete("s1:cad:race-cas", update_ver),
        s2.compare_and_set(
            "s1:cad:race-cas",
            CasExpected::Version(update_ver),
            b"updated",
            None,
        ),
    )
    .await;
    let del_won = del_res.expect("cad in cad-vs-cas");
    let cas_won = matches!(cas_res.expect("cas in cad-vs-cas"), CasOutcome::Applied(_));
    assert_eq!(usize::from(del_won) + usize::from(cas_won), 1);
    let final_val = store.get("s1:cad:race-cas").await.expect("final val");
    if del_won {
        assert_eq!(final_val, None);
    } else {
        assert_eq!(final_val, Some(b"updated".to_vec()));
    }

    // FaultyStore propagates backend errors through compare_and_delete.
    let faulty = FaultyStore::new(
        store.clone(),
        FaultSchedule {
            fail_cas_on: Some(1),
            kind: Some(BackendErrorKind::Busy),
            ..FaultSchedule::default()
        },
    );
    let err = faulty
        .compare_and_delete("s1:cad:race-cas", Version(1))
        .await
        .expect_err("cad backend error");
    assert_eq!(err.backend_kind(), Some(BackendErrorKind::Busy));
}

async fn verify_scan_pagination_and_special_chars<B, F, Fut>(
    store: &B,
    scan_order: ScanOrder,
    driver: &TtlDriver<F>,
) where
    B: KeyValueStore + Clone,
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    let prefix = "s1:scan_%*?_";
    let expected_keys = seed_scan_fixture(store, prefix).await;
    check_scan_pages(store, prefix, &expected_keys, scan_order).await;

    // Empty page with continuation when the first page consists solely of expired keys.
    let exp_prefix = "s1:epage:";
    store
        .set("s1:epage:1", b"old1", Some(driver.ttl))
        .await
        .expect("e1");
    store
        .set("s1:epage:2", b"old2", Some(driver.ttl))
        .await
        .expect("e2");
    store.set("s1:epage:3", b"live", None).await.expect("e3");
    driver.wait_full_expiry().await;
    let collected_live = store
        .scan_all(exp_prefix, 2)
        .await
        .expect("empty page continuation");
    assert_eq!(
        collected_live,
        vec![("s1:epage:3".to_owned(), b"live".to_vec())]
    );

    verify_scan_page2_error(store, prefix, scan_order).await;
}

async fn seed_scan_fixture<B: KeyValueStore>(store: &B, prefix: &str) -> [String; 5] {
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
    // Distractor outside prefix (would match if `_`, `%`, `*`, `?` were treated as wildcards).
    store
        .set("s1:scanX%X?Xother", b"distractor", None)
        .await
        .expect("seed distractor");
    expected_keys
}

async fn check_scan_pages<B: KeyValueStore>(
    store: &B,
    prefix: &str,
    expected_keys: &[String; 5],
    scan_order: ScanOrder,
) {
    match scan_order {
        ScanOrder::Ordered => {
            // Walk pages manually at limit 2: assert strict order, zero duplicates, exact sizes.
            let mut seen = BTreeSet::new();
            let mut paged_keys = Vec::new();
            let mut page_sizes = Vec::new();
            let mut cursor: Option<String> = None;
            loop {
                let page = store
                    .scan(prefix, cursor.as_deref(), 2)
                    .await
                    .expect("ordered scan page");
                page_sizes.push(page.entries.len());
                for (k, _) in page.entries {
                    assert!(
                        seen.insert(k.clone()),
                        "ordered scan emitted duplicate key {k:?}"
                    );
                    paged_keys.push(k);
                }
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            assert_eq!(page_sizes, vec![2, 2, 1]);
            assert_eq!(paged_keys, expected_keys);

            let collected = store.scan_all(prefix, 2).await.expect("scan_all partial");
            let got_keys: Vec<String> = collected.into_iter().map(|(k, _)| k).collect();
            assert_eq!(got_keys, expected_keys);

            // Exact-size page boundary on page 1 (limit == total entries).
            let exact = store.scan(prefix, None, 5).await.expect("exact page");
            assert_eq!(exact.entries.len(), 5);
            assert_eq!(exact.next_cursor, None);

            // Exact-size page boundary on a continuation page (1 + 4 == 5 entries).
            let p1 = store.scan(prefix, None, 1).await.expect("boundary p1");
            assert_eq!(p1.entries.len(), 1);
            let c1 = p1
                .next_cursor
                .expect("ordered scan page 1 of 5 at limit 1 must return continuation cursor");
            let p2 = store
                .scan(prefix, Some(&c1), 4)
                .await
                .expect("exact continuation page");
            assert_eq!(p2.entries.len(), 4);
            assert_eq!(p2.next_cursor, None);
        }
        ScanOrder::Unordered => {
            let collected = store.scan_all(prefix, 2).await.expect("scan_all partial");
            let got_keys: Vec<String> = collected.into_iter().map(|(k, _)| k).collect();
            let expected_set: BTreeSet<String> = expected_keys.iter().cloned().collect();
            let got_set: BTreeSet<String> = got_keys.into_iter().collect();
            assert_eq!(got_set, expected_set);
        }
    }
}

async fn verify_scan_page2_error<B: KeyValueStore + Clone>(
    store: &B,
    prefix: &str,
    scan_order: ScanOrder,
) {
    let mut target_prefix = prefix.to_owned();
    let mut seeded_keys: Vec<String> = Vec::new();

    match scan_order {
        ScanOrder::Ordered => {
            let first = store.scan(prefix, None, 1).await.expect("probe page 1");
            assert!(
                first.next_cursor.is_some(),
                "ordered scan with 5 keys at limit 1 must return a continuation cursor"
            );
        }
        ScanOrder::Unordered => {
            let mut has_page2 = store
                .scan(&target_prefix, None, 1)
                .await
                .expect("probe page 1")
                .next_cursor
                .is_some();
            if !has_page2 {
                // Unordered hash-table scans (for example Redis/Valkey SCAN) may return a small
                // keyset in one round-trip even at COUNT 1. Seed a dedicated multi-page prefix
                // until page 1 yields a continuation cursor so page-2 error propagation is verified.
                target_prefix = String::from("s1:scan_mp:");
                for batch in 0_usize..4 {
                    let start = batch * 64;
                    for idx in start..(start + 64) {
                        let key = format!("{target_prefix}{idx:04}");
                        store.set(&key, b"v", None).await.expect("seed mp key");
                        seeded_keys.push(key);
                    }
                    if store
                        .scan(&target_prefix, None, 1)
                        .await
                        .expect("probe mp page 1")
                        .next_cursor
                        .is_some()
                    {
                        has_page2 = true;
                        break;
                    }
                }
            }
            assert!(
                has_page2,
                "unordered scan must produce a continuation cursor for page-2 error verification"
            );
        }
    }

    let faulty_scan = FaultyStore::new(
        store.clone(),
        FaultSchedule {
            fail_scan_on: Some(2),
            kind: Some(BackendErrorKind::Io),
            ..FaultSchedule::default()
        },
    );
    let err = faulty_scan
        .scan_all(&target_prefix, 1)
        .await
        .expect_err("page 2 error");
    assert_eq!(err.backend_kind(), Some(BackendErrorKind::Io));

    for key in seeded_keys {
        let _ = store.delete(&key).await;
    }
}

async fn verify_namespace_isolation<B: KeyValueStore + Clone>(store: &B) {
    let bot_a = NamespacedStore::new(store.clone(), "bot:1").expect("ns a");
    let bot_b = NamespacedStore::new(store.clone(), "bot:2").expect("ns b");
    let ver_a = bot_a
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
    assert_eq!(bot_a.compare_and_delete("user:42", ver_a).await, Ok(true));
    assert_eq!(bot_a.get("user:42").await.expect("a deleted"), None);
    assert_eq!(
        bot_b.get("user:42").await.expect("b intact"),
        Some(b"bob".to_vec())
    );
}
