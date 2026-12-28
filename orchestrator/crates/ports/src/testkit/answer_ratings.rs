//! `AnswerRatingStore` conformance cases: what the rating procedures rely on from any store, stated once and
//! run against the in-memory store, the Postgres store and the SQLite store.
//!
//! Counts are over every thread of a store, so an implementation supplies a **fresh** store to each case.

use orch_core::ThreadId;
use uuid::Uuid;

use super::comments::{at, owner, thread, within};
use crate::{AnswerRating, AnswerRatingCount, AnswerThumb, StoreError, ThreadStore};

fn rating(
    thread_id: ThreadId,
    message: &str,
    thumb: AnswerThumb,
    model: Option<&str>,
    second: i64,
) -> AnswerRating {
    AnswerRating {
        thread_id,
        message_id: message.to_owned(),
        thumb,
        model: model.map(str::to_owned),
        at: at(second),
    }
}

pub async fn a_rating_is_kept_changed_and_taken_off<S: ThreadStore>(store: S) {
    within(async {
        let t = thread(&store, &owner()).await;
        assert!(store.answer_ratings(t).await.unwrap().is_empty());
        let two = rating(t, "m-2", AnswerThumb::Down, None, 1);
        let one = rating(t, "m-1", AnswerThumb::Up, Some("model-a"), 2);
        store.rate_answer(&two).await.unwrap();
        store.rate_answer(&one).await.unwrap();
        assert_eq!(
            store.answer_ratings(t).await.unwrap(),
            [one.clone(), two.clone()]
        );
        // the last one counts, whole
        let changed = rating(t, "m-1", AnswerThumb::Down, Some("model-b"), 3);
        store.rate_answer(&changed).await.unwrap();
        assert_eq!(
            store.answer_ratings(t).await.unwrap(),
            [changed, two.clone()]
        );
        assert!(store.unrate_answer(t, "m-1").await.unwrap());
        assert!(!store.unrate_answer(t, "m-1").await.unwrap());
        assert_eq!(store.answer_ratings(t).await.unwrap(), [two]);
    })
    .await;
}

pub async fn the_ratings_of_a_thread_are_its_own_and_go_with_it<S: ThreadStore>(store: S) {
    within(async {
        let person = owner();
        let gone = thread(&store, &person).await;
        let kept = thread(&store, &person).await;
        for t in [gone, kept] {
            store
                .rate_answer(&rating(t, "m-1", AnswerThumb::Up, Some("model-a"), 1))
                .await
                .unwrap();
        }
        assert!(store.unrate_answer(gone, "m-1").await.unwrap());
        assert_eq!(store.answer_ratings(kept).await.unwrap().len(), 1);
        store
            .rate_answer(&rating(gone, "m-1", AnswerThumb::Up, Some("model-a"), 1))
            .await
            .unwrap();
        let version = store
            .get_thread(Some(&person), gone)
            .await
            .unwrap()
            .unwrap()
            .version;
        store
            .delete_threads(&person, &[(gone, version)], crate::Removal::Deleted, at(3))
            .await
            .unwrap();
        assert!(store.answer_ratings(gone).await.unwrap().is_empty());
        assert_eq!(store.answer_ratings(kept).await.unwrap().len(), 1);
        let counts = store.answer_rating_counts(at(0)).await.unwrap();
        assert_eq!((counts.len(), counts[0].up), (1, 1), "{counts:?}");
    })
    .await;
}

pub async fn a_thread_that_does_not_exist_takes_no_rating<S: ThreadStore>(store: S) {
    within(async {
        let nowhere = ThreadId(Uuid::now_v7());
        let refused = store
            .rate_answer(&rating(nowhere, "m-1", AnswerThumb::Up, None, 1))
            .await;
        assert!(matches!(refused, Err(StoreError::NotFound)), "{refused:?}");
        assert!(!store.unrate_answer(nowhere, "m-1").await.unwrap());
        assert!(store.answer_ratings(nowhere).await.unwrap().is_empty());
    })
    .await;
}

pub async fn ratings_are_counted_by_model_from_a_time_on<S: ThreadStore>(store: S) {
    within(async {
        assert!(store.answer_rating_counts(at(0)).await.unwrap().is_empty());
        let one = thread(&store, &owner()).await;
        let two = thread(&store, &owner()).await;
        for r in [
            rating(one, "m-1", AnswerThumb::Up, Some("model-b"), 10),
            rating(one, "m-2", AnswerThumb::Down, Some("model-b"), 11),
            rating(two, "m-1", AnswerThumb::Up, Some("model-b"), 12),
            rating(two, "m-2", AnswerThumb::Down, Some("model-a"), 12),
            rating(two, "m-3", AnswerThumb::Down, None, 12),
            // before the time that is asked for
            rating(two, "m-4", AnswerThumb::Down, Some("model-a"), 9),
        ] {
            store.rate_answer(&r).await.unwrap();
        }
        let count = |model: Option<&str>, up, down| AnswerRatingCount {
            model: model.map(str::to_owned),
            up,
            down,
        };
        assert_eq!(
            store.answer_rating_counts(at(10)).await.unwrap(),
            [
                count(Some("model-b"), 2, 1),
                count(None, 0, 1),
                count(Some("model-a"), 0, 1)
            ]
        );
    })
    .await;
}
