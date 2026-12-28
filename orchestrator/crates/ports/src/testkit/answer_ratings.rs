//! `AnswerRatingStore` conformance cases: what the rating procedures rely on from any store, stated once and
//! run against the in-memory store, the Postgres store and the SQLite store.
//!
//! Counts are over every thread of a store, so an implementation supplies a **fresh** store to each case.

use orch_core::ThreadId;
use uuid::Uuid;

use super::comments::{at, owner, thread, within};
use crate::{
    AnswerRating, AnswerRatingCount, AnswerReportCursor, AnswerThumb, RatedTexts, StoreError,
    ThreadStore,
};

fn rating(
    thread_id: ThreadId,
    message: &str,
    thumb: AnswerThumb,
    model: Option<&str>,
    second: i64,
) -> AnswerRating {
    AnswerRating {
        id: Uuid::now_v7(),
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
        store.rate_answer(&two, None).await.unwrap();
        store.rate_answer(&one, None).await.unwrap();
        assert_eq!(
            store.answer_ratings(t).await.unwrap(),
            [one.clone(), two.clone()]
        );
        // the last one counts, whole
        let changed = rating(t, "m-1", AnswerThumb::Down, Some("model-b"), 3);
        store.rate_answer(&changed, None).await.unwrap();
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
                .rate_answer(&rating(t, "m-1", AnswerThumb::Up, Some("model-a"), 1), None)
                .await
                .unwrap();
        }
        assert!(store.unrate_answer(gone, "m-1").await.unwrap());
        assert_eq!(store.answer_ratings(kept).await.unwrap().len(), 1);
        store
            .rate_answer(
                &rating(gone, "m-1", AnswerThumb::Up, Some("model-a"), 1),
                None,
            )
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
            .rate_answer(&rating(nowhere, "m-1", AnswerThumb::Up, None, 1), None)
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
            store.rate_answer(&r, None).await.unwrap();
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

fn texts(question: Option<&str>, answer: &str, due: i64) -> RatedTexts {
    RatedTexts {
        question: question.map(str::to_owned),
        answer: answer.to_owned(),
        delete_after: at(due),
    }
}

pub async fn shared_texts_are_read_by_id_until_they_are_due<S: ThreadStore>(store: S) {
    within(async {
        let t = thread(&store, &owner()).await;
        let shared = rating(t, "m-1", AnswerThumb::Down, Some("model-a"), 1);
        let said = texts(Some("When is high tide?"), "At six.", 100);
        store.rate_answer(&shared, Some(&said)).await.unwrap();
        let bare = rating(t, "m-2", AnswerThumb::Up, None, 2);
        store.rate_answer(&bare, None).await.unwrap();

        let (summary, read) = store
            .rated_answer(at(99), shared.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read, said);
        assert_eq!(
            (summary.id, summary.thumb, summary.model.as_deref()),
            (shared.id, AnswerThumb::Down, Some("model-a"))
        );
        assert_eq!((summary.at, summary.delete_after), (at(1), at(100)));
        assert!(!format!("{read:?}").contains("tide"));
        // no texts, nobody's id, and texts that are due before a sweep came by
        for (now, id) in [(99, bare.id), (99, Uuid::now_v7()), (100, shared.id)] {
            assert!(store.rated_answer(at(now), id).await.unwrap().is_none());
        }

        // a press that shares nothing deletes what the one before it shared
        let silent = rating(t, "m-1", AnswerThumb::Up, Some("model-a"), 3);
        store.rate_answer(&silent, None).await.unwrap();
        for id in [shared.id, silent.id] {
            assert!(store.rated_answer(at(50), id).await.unwrap().is_none());
        }
        store
            .rate_answer(&shared, Some(&texts(None, "At six.", 100)))
            .await
            .unwrap();
        let (_, read) = store
            .rated_answer(at(50), shared.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.question, None);
        // taken off, and gone
        assert!(store.unrate_answer(t, "m-1").await.unwrap());
        assert!(
            store
                .rated_answer(at(50), shared.id)
                .await
                .unwrap()
                .is_none()
        );
    })
    .await;
}

pub async fn the_shared_answers_are_listed_newest_first_in_pages<S: ThreadStore>(store: S) {
    within(async {
        let one = thread(&store, &owner()).await;
        let two = thread(&store, &owner()).await;
        let old = rating(one, "m-1", AnswerThumb::Up, None, 1);
        let mid = rating(two, "m-1", AnswerThumb::Down, Some("model-a"), 2);
        let new = rating(one, "m-2", AnswerThumb::Up, None, 3);
        for r in [&mid, &new, &old] {
            let said = texts(Some("q"), "a", 100);
            store.rate_answer(r, Some(&said)).await.unwrap();
        }
        store
            .rate_answer(&rating(two, "m-2", AnswerThumb::Up, None, 4), None)
            .await
            .unwrap();
        let due = rating(two, "m-3", AnswerThumb::Up, None, 5);
        store
            .rate_answer(&due, Some(&texts(None, "a", 9)))
            .await
            .unwrap();
        let ids = |thumb, after, limit| {
            let store = &store;
            async move {
                let page = store
                    .rated_answer_summaries(at(10), thumb, after, limit)
                    .await
                    .unwrap();
                page.iter()
                    .map(|s| (s.id, AnswerReportCursor::from(s)))
                    .collect::<Vec<_>>()
            }
        };
        let first = ids(None, None, 2).await;
        assert_eq!(
            first.iter().map(|s| s.0).collect::<Vec<_>>(),
            [new.id, mid.id]
        );
        let rest = ids(None, Some(first[1].1), 2).await;
        assert_eq!(rest.iter().map(|s| s.0).collect::<Vec<_>>(), [old.id]);
        let down = ids(Some(AnswerThumb::Down), None, 9).await;
        assert_eq!(down.iter().map(|s| s.0).collect::<Vec<_>>(), [mid.id]);
    })
    .await;
}

pub async fn due_texts_are_deleted_and_their_thumbs_stay<S: ThreadStore>(store: S) {
    within(async {
        let t = thread(&store, &owner()).await;
        for (message, due) in [("m-1", 10), ("m-2", 20), ("m-3", 30)] {
            let r = rating(t, message, AnswerThumb::Up, None, 1);
            store
                .rate_answer(&r, Some(&texts(Some("q"), "a", due)))
                .await
                .unwrap();
        }
        assert_eq!(store.forget_rated_texts(at(9), 10).await.unwrap(), 0);
        assert_eq!(store.forget_rated_texts(at(20), 1).await.unwrap(), 1);
        assert_eq!(store.forget_rated_texts(at(20), 10).await.unwrap(), 1);
        assert_eq!(store.forget_rated_texts(at(20), 10).await.unwrap(), 0);
        // asked as of before they were due: the texts are gone, not only hidden
        let left = store
            .rated_answer_summaries(at(2), None, None, 10)
            .await
            .unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].delete_after, at(30));
        assert_eq!(store.answer_ratings(t).await.unwrap().len(), 3);
    })
    .await;
}
