//! `KeyPayer` conformance cases: a statement is taken, or refused by its class.

use orch_core::{Classify, EdgeKeyId, ErrorClass};

use crate::{KeyPayer, KeyPayerError};

/// A payer under test, with what a case writes behind it.
pub trait KeyPayerFixture: Send + Sync + 'static {
    /// The payer under test.
    type Payer: KeyPayer;

    /// The payer.
    fn payer(&self) -> &Self::Payer;

    /// What stands behind the payer answers with `error` until `None`.
    fn fail_with(&self, error: Option<KeyPayerError>);

    /// The statements that arrived and were taken, in order: the key, the subject and the statement.
    fn kept(&self) -> Vec<(EdgeKeyId, String, String)>;
}

const STATEMENT: &str = "hEOhASagWCF-statement";

fn key() -> EdgeKeyId {
    EdgeKeyId::parse("key_tz4a98").expect("a key id")
}

/// A statement arrives whole, for its key and its person, whose subject keeps its case.
pub async fn a_statement_arrives_whole<F: KeyPayerFixture>(f: F) {
    f.payer().keep(&key(), "Ana-Sub", STATEMENT).await.unwrap();
    assert_eq!(
        f.kept(),
        [(key(), "Ana-Sub".to_owned(), STATEMENT.to_owned())]
    );
}

/// A statement that holds is taken by a check, which keeps nothing; one that was ended is told apart from an outage.
pub async fn a_check_says_whether_a_statement_holds<F: KeyPayerFixture>(f: F) {
    assert_eq!(f.payer().check(&key(), STATEMENT).await, Ok(()));
    for error in [KeyPayerError::Refused, KeyPayerError::Unavailable] {
        f.fail_with(Some(error));
        assert_eq!(f.payer().check(&key(), STATEMENT).await, Err(error));
    }
    assert!(f.kept().is_empty());
}

/// A refusal, a newer statement and an outage are told apart, and nothing is kept.
pub async fn each_failure_has_its_class<F: KeyPayerFixture>(f: F) {
    for (error, class) in [
        (KeyPayerError::Refused, ErrorClass::Invalid),
        (KeyPayerError::Stale, ErrorClass::Conflict),
        (KeyPayerError::Unavailable, ErrorClass::Transient),
    ] {
        f.fail_with(Some(error));
        let kept = f.payer().keep(&key(), "Ana-Sub", STATEMENT).await;
        let got = kept.unwrap_err();
        assert_eq!((got, got.class()), (error, class));
        let shown = format!("{got} {got:?}");
        assert!(
            !shown.contains("Ana") && !shown.contains(STATEMENT) && !shown.contains("key_"),
            "{shown}"
        );
    }
    assert!(f.kept().is_empty());
}
