//! `AccountSharing` conformance cases (ADR 0152): what the application relies on from any store of what accounts allow
//! of links, stated once and run against the in-memory store and every adapter.
//!
//! An implementation supplies a fresh store (`async fn() -> Option<S>`; `None` skips the suite). Each case uses
//! accounts of its own and gives up after 60 seconds.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use orch_core::Visibility;
use uuid::Uuid;

use crate::AccountSharing;

const CASE_TIMEOUT: Duration = Duration::from_secs(60);
const ALL: [Visibility; 4] = [
    Visibility::Private,
    Visibility::Members,
    Visibility::Internal,
    Visibility::Public,
];

async fn within<T>(f: impl Future<Output = T>) -> T {
    tokio::time::timeout(CASE_TIMEOUT, f)
        .await
        .expect("the case took too long")
}

fn account() -> String {
    Uuid::now_v7().to_string()
}

/// An account nobody set has no setting, which is not the same as `private`.
pub async fn an_account_nobody_set_says_nothing<S: AccountSharing>(store: S) {
    within(async {
        assert_eq!(store.widest(&account()).await.unwrap(), None);
    })
    .await;
}

/// Every visibility reads back as set, the last one stands, and another account has none of it.
pub async fn the_last_setting_of_an_account_stands_and_is_its_own<S: AccountSharing>(store: S) {
    within(async {
        let (one, other) = (account(), account());
        for widest in ALL {
            store.set_widest(&one, widest).await.unwrap();
            assert_eq!(store.widest(&one).await.unwrap(), Some(widest));
        }
        assert_eq!(store.widest(&other).await.unwrap(), None);
        store.set_widest(&other, Visibility::Private).await.unwrap();
        assert_eq!(store.widest(&one).await.unwrap(), Some(Visibility::Public));
    })
    .await;
}

/// Of many sets at once, every one succeeds and one of them stands.
pub async fn concurrent_sets_of_one_account_leave_one<S: AccountSharing>(store: S) {
    within(async {
        let (store, account) = (Arc::new(store), account());
        let mut tasks = Vec::new();
        for n in 0..12_usize {
            let (store, account) = (Arc::clone(&store), account.clone());
            tasks.push(tokio::spawn(async move {
                store.set_widest(&account, ALL[n % ALL.len()]).await
            }));
        }
        for task in tasks {
            task.await.unwrap().unwrap();
        }
        assert!(store.widest(&account).await.unwrap().is_some());
    })
    .await;
}
