//! `KeyPledges` conformance cases: what the application relies on from any store of the pledges of keys (ADR 0141), stated
//! once and run against the in-memory store and every adapter.
//!
//! An implementation supplies a fresh or shared store (`async fn() -> Option<S>`; `None` skips the suite). Each case uses
//! people and keys of its own and gives up after 60 seconds. Time is the caller's.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use orch_core::{EdgeKeyId, KeptKeyPledge, MAX_KEY_PLEDGES, Timestamp, UserId};
use uuid::Uuid;

use crate::{KeyPledges, KeyPledgesError};

const CASE_TIMEOUT: Duration = Duration::from_secs(60);
const NOW: i64 = 1_800_000_000;
const SENTINEL: &str = "sentinel-4d0a-this-must-never-be-printed";

async fn within<T>(f: impl Future<Output = T>) -> T {
    tokio::time::timeout(CASE_TIMEOUT, f)
        .await
        .expect("the case took too long")
}

fn person() -> UserId {
    UserId::new(&Uuid::now_v7().to_string())
}

fn key() -> EdgeKeyId {
    EdgeKeyId::parse(&format!("key_{}", Uuid::now_v7().simple())).expect("a key id")
}

fn at(second: i64) -> Timestamp {
    Timestamp::from_second(second).expect("a timestamp")
}

fn pledge(key: &EdgeKeyId, revision: u64) -> KeptKeyPledge {
    KeptKeyPledge {
        key: key.clone(),
        statement: format!("statement-{key}-{revision}"),
        device: "dev-1".to_owned(),
        revision,
        monthly_limit: 5_000_000,
        currency: "EUR".to_owned(),
        ends_at: at(NOW + 86_400),
        signed_at: at(NOW),
    }
}

/// A pledge reads back whole, and only for its owner.
pub async fn a_pledge_reads_back_whole_and_only_for_its_owner<S: KeyPledges>(store: S) {
    within(async {
        let (ana, ben, key) = (person(), person(), key());
        let mut kept = pledge(&key, 7);
        kept.monthly_limit = i64::MAX as u64;
        store.put(&ana, &kept, at(NOW)).await.unwrap();
        assert_eq!(store.find(&ana, &key).await.unwrap(), Some(kept.clone()));
        assert_eq!(store.list(&ana).await.unwrap(), [kept.clone()]);
        assert_eq!(store.find(&ben, &key).await.unwrap(), None);
        assert_eq!(store.list(&ben).await.unwrap(), []);
        // another person who names the same key changes nothing for its owner
        store.put(&ben, &pledge(&key, 9), at(NOW)).await.unwrap();
        assert_eq!(store.find(&ana, &key).await.unwrap(), Some(kept));
    })
    .await;
}

/// The same statement again is taken again, a higher revision replaces it, and any other is stale.
pub async fn the_highest_revision_wins<S: KeyPledges>(store: S) {
    within(async {
        let (ana, key) = (person(), key());
        store.put(&ana, &pledge(&key, 5), at(NOW)).await.unwrap();
        store.put(&ana, &pledge(&key, 5), at(NOW)).await.unwrap();
        let mut other = pledge(&key, 5);
        other.statement = "another of the same revision".to_owned();
        for stale in [other, pledge(&key, 4)] {
            let refused = store.put(&ana, &stale, at(NOW)).await;
            assert!(matches!(refused, Err(KeyPledgesError::Stale)));
        }
        store.put(&ana, &pledge(&key, 6), at(NOW)).await.unwrap();
        let held = store.find(&ana, &key).await.unwrap().unwrap();
        assert_eq!(held, pledge(&key, 6));
    })
    .await;
}

/// Of writers at once, the highest revision is the one that stays.
pub async fn writers_at_once_leave_the_highest_revision<S: KeyPledges>(store: S) {
    within(async {
        let store = Arc::new(store);
        let (ana, key) = (person(), key());
        let writers = (1..=12_u64).map(|revision| {
            let (store, ana, key) = (store.clone(), ana.clone(), key.clone());
            tokio::spawn(async move {
                match store.put(&ana, &pledge(&key, revision), at(NOW)).await {
                    Ok(()) | Err(KeyPledgesError::Stale) => {}
                    Err(error) => panic!("{error}"),
                }
            })
        });
        for writer in writers.collect::<Vec<_>>() {
            writer.await.unwrap();
        }
        assert_eq!(store.find(&ana, &key).await.unwrap().unwrap().revision, 12);
    })
    .await;
}

/// A person keeps so many and no more, whoever writes at once. One that has ended makes room.
pub async fn a_person_keeps_so_many_and_no_more<S: KeyPledges>(store: S) {
    within(async {
        let store = Arc::new(store);
        let ana = person();
        let mut first = pledge(&key(), 1);
        first.ends_at = at(NOW + 10);
        store.put(&ana, &first, at(NOW)).await.unwrap();
        let writers = (0..MAX_KEY_PLEDGES + 3).map(|_| {
            let (store, ana) = (store.clone(), ana.clone());
            tokio::spawn(async move { store.put(&ana, &pledge(&key(), 1), at(NOW)).await })
        });
        let mut kept = 1;
        for writer in writers.collect::<Vec<_>>() {
            match writer.await.unwrap() {
                Ok(()) => kept += 1,
                Err(KeyPledgesError::TooMany) => {}
                Err(error) => panic!("{error}"),
            }
        }
        assert_eq!(kept, MAX_KEY_PLEDGES);
        // full: a key it knows may still change, a new one may not
        let mut again = first.clone();
        (again.revision, again.statement) = (2, "again".to_owned());
        store.put(&ana, &again, at(NOW)).await.unwrap();
        let more = pledge(&key(), 1);
        let refused = store.put(&ana, &more, at(NOW)).await;
        assert!(matches!(refused, Err(KeyPledgesError::TooMany)));
        store.put(&ana, &more, at(NOW + 10)).await.unwrap();
        assert_eq!(store.find(&ana, &first.key).await.unwrap(), None);
        let all = store.list(&ana).await.unwrap();
        assert_eq!(all.len(), MAX_KEY_PLEDGES);
        assert!(all.is_sorted_by(|a, b| a.key < b.key));
    })
    .await;
}

/// `remove` takes one key of one person, and a key that is gone is no error. What was removed may be signed again.
pub async fn remove_takes_one_key_of_one_person<S: KeyPledges>(store: S) {
    within(async {
        let (ana, ben, gone, stays) = (person(), person(), key(), key());
        for (owner, key) in [(&ana, &gone), (&ana, &stays), (&ben, &gone)] {
            store.put(owner, &pledge(key, 5), at(NOW)).await.unwrap();
        }
        assert!(store.remove(&ana, &gone).await.unwrap());
        assert!(!store.remove(&ana, &gone).await.unwrap());
        assert_eq!(store.find(&ana, &gone).await.unwrap(), None);
        assert!(store.find(&ana, &stays).await.unwrap().is_some());
        assert!(store.find(&ben, &gone).await.unwrap().is_some());
        store.put(&ana, &pledge(&gone, 1), at(NOW)).await.unwrap();
    })
    .await;
}

/// The erasure of an account takes that person's pledges and nobody else's.
pub async fn erase_person_takes_that_persons_only<S: KeyPledges>(store: S) {
    within(async {
        let (ana, ben, one) = (person(), person(), key());
        store.put(&ana, &pledge(&one, 1), at(NOW)).await.unwrap();
        store.put(&ana, &pledge(&key(), 1), at(NOW)).await.unwrap();
        store.put(&ben, &pledge(&one, 1), at(NOW)).await.unwrap();
        assert_eq!(store.erase_person(&ana).await.unwrap(), 2);
        assert_eq!(store.erase_person(&ana).await.unwrap(), 0);
        assert_eq!(store.list(&ana).await.unwrap(), []);
        assert_eq!(store.list(&ben).await.unwrap().len(), 1);
    })
    .await;
}

/// Neither what is kept nor an error prints a statement or a device.
pub async fn nothing_printed_holds_a_statement<S: KeyPledges>(store: S) {
    within(async {
        let (ana, key) = (person(), key());
        let mut kept = pledge(&key, 2);
        kept.statement = SENTINEL.to_owned();
        kept.device = SENTINEL.to_owned();
        store.put(&ana, &kept, at(NOW)).await.unwrap();
        let held = store.find(&ana, &key).await.unwrap();
        let mut stale = kept.clone();
        (stale.revision, stale.statement) = (1, format!("{SENTINEL}-2"));
        let refused = store.put(&ana, &stale, at(NOW)).await.unwrap_err();
        let shown = format!("{held:?} {refused} {refused:?}");
        assert!(!shown.contains(SENTINEL), "{shown}");
    })
    .await;
}
