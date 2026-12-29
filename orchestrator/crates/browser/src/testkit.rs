//! What every [`Browser`] owes ([`conformance`]), and [`FakeBrowser`], which answers from a script.

use std::collections::VecDeque;
use std::sync::Arc;

use orch_cell::Cell;
use serde_json::{Map, Value, json};

use crate::{Answer, Browser, BrowserError, Call, Calling, Tool};

/// A browser that opens nothing: it keeps each call and gives the next answer it was told, or an empty [`Answer`].
#[derive(Clone, Default)]
pub struct FakeBrowser {
    calls: Arc<Cell<Vec<Call>>>,
    answers: Arc<Cell<VecDeque<Result<Answer, BrowserError>>>>,
}

impl FakeBrowser {
    /// A browser with nothing to say yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The answer of the next call that has none.
    pub fn answer(&self, answer: Result<Answer, BrowserError>) {
        self.answers.with(|answers| answers.push_back(answer));
    }

    /// The calls it was given, oldest first.
    #[must_use]
    pub fn calls(&self) -> Vec<Call> {
        self.calls.with(|calls| calls.clone())
    }
}

impl Browser for FakeBrowser {
    fn call(&self, call: Call) -> Calling<'_> {
        self.calls.with(|calls| calls.push(call));
        let answer = self.answers.with(VecDeque::pop_front);
        Box::pin(async move { answer.unwrap_or_else(|| Ok(Answer::default())) })
    }
}

/// The call of `tool` on the browser `n`, a person of its own, with `arguments`.
///
/// # Panics
/// When `arguments` is not an object.
#[must_use]
pub fn call(n: u8, tool: Tool, arguments: &Value) -> Call {
    let Some(arguments) = arguments.as_object().cloned() else {
        panic!("{arguments} is not an object");
    };
    Call {
        browser: format!("{n:064x}"),
        person: format!("{n:064x}"),
        tool,
        arguments,
    }
}

/// The promises of the port, on a real browser. `site` is the address of a page that says `cookie: none` to a visitor it does
/// not know, gives them a cookie, and says `cookie: yes` to one it does.
///
/// # Panics
/// When one is not held.
pub async fn conformance(browser: &impl Browser, site: &str) {
    let none = Map::new();
    let read = async |n: u8| match browser.call(call(n, Tool::Markdown, &json!({}))).await {
        Ok(answer) => answer.text,
        Err(error) => panic!("browser {n}: {error}"),
    };
    let open = async |n: u8| match browser
        .call(call(n, Tool::Navigate, &json!({"url": site})))
        .await
    {
        Ok(answer) => assert!(!answer.failed, "{}", answer.text),
        Err(error) => panic!("browser {n}: {error}"),
    };
    // nothing is there before a page is opened, and closing nothing is fine
    let early = browser
        .call(call(1, Tool::Snapshot, &Value::Object(none.clone())))
        .await;
    assert_eq!(early, Err(BrowserError::NoPage));
    assert!(browser.call(call(1, Tool::Close, &json!({}))).await.is_ok());
    // a browser keeps its page and cookies between calls
    open(1).await;
    assert!(read(1).await.contains("cookie: none"));
    open(1).await;
    assert!(read(1).await.contains("cookie: yes"));
    // another one has neither
    let other = browser.call(call(2, Tool::Snapshot, &json!({}))).await;
    assert_eq!(other, Err(BrowserError::NoPage));
    open(2).await;
    assert!(read(2).await.contains("cookie: none"));
    // closed, nothing of it is left
    assert!(browser.call(call(1, Tool::Close, &json!({}))).await.is_ok());
    let gone = browser.call(call(1, Tool::Markdown, &json!({}))).await;
    assert_eq!(gone, Err(BrowserError::NoPage));
    open(1).await;
    assert!(read(1).await.contains("cookie: none"));
}
