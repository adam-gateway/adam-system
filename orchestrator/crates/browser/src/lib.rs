//! The `Browser` port (ADR 0154): **one call to the headless browser of a chat**, and what the page answered.
//!
//! Every chat that browses has a browser of its own, named by a [`Call::browser`] nobody can guess the chat from. It has
//! its own cookies and tabs, starts empty at the first page and is gone when it is closed, idle, or its place is needed. The
//! real one is the `browser-runner` service, which keeps an Obscura process for each; [`HttpBrowser`] (feature `http`)
//! calls it.
//!
//! **What a browser answers is untrusted**: a stranger wrote the page, and the process that read it may be the page's. An
//! adapter passes every answer through [`Answer::checked`], which holds the limits below on this side.
//!
//! The tools are Obscura's own, with its names and arguments, and no other than [`Tool`] lists: none that runs a script the
//! model wrote, reads or sets a cookie, or takes the state of a session out.

use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

#[cfg(feature = "http")]
mod http;
#[cfg(feature = "testkit")]
pub mod testkit;

#[cfg(feature = "http")]
pub use http::{HttpBrowser, SettingsError};

/// Where the service takes a call: `POST`, a [`Call`] in, an [`Answer`] out.
pub const CALL_PATH: &str = "/v1/call";
/// The most bytes of a call on the wire.
pub const MAX_CALL_BYTES: usize = 64 * 1024;
/// The most text of an answer, in bytes. The rest is cut, and the text says so.
pub const MAX_TEXT_BYTES: usize = 24 * 1024;
/// The largest picture, in bytes.
pub const MAX_PICTURE_BYTES: usize = 6 * 1024 * 1024;
/// The most bytes of an answer on the wire: a picture in base64, and the text.
pub const MAX_WIRE_BYTES: usize = 10 * 1024 * 1024;
/// The longest a page may be waited for, in seconds.
pub const MAX_WAIT_SECS: u64 = 20;

/// The first bytes of every PNG.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A tool of the browser. Closed: a tool that is not here is never called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    /// Opens a page.
    #[serde(rename = "browser_navigate")]
    Navigate,
    /// Goes back.
    #[serde(rename = "browser_back")]
    Back,
    /// The page as text, with a `ref` for each thing to click or fill.
    #[serde(rename = "browser_snapshot")]
    Snapshot,
    /// The page as Markdown.
    #[serde(rename = "browser_markdown")]
    Markdown,
    /// Finds words on the page.
    #[serde(rename = "browser_search")]
    Search,
    /// Clicks.
    #[serde(rename = "browser_click")]
    Click,
    /// Writes into a field.
    #[serde(rename = "browser_fill")]
    Fill,
    /// Picks an option of a list.
    #[serde(rename = "browser_select_option")]
    SelectOption,
    /// Presses a key.
    #[serde(rename = "browser_press_key")]
    PressKey,
    /// Scrolls.
    #[serde(rename = "browser_scroll")]
    Scroll,
    /// Waits until words are on the page.
    #[serde(rename = "browser_wait_for_text")]
    WaitForText,
    /// A picture of what the page shows.
    #[serde(rename = "browser_screenshot")]
    Screenshot,
    /// Ends the browser, its cookies included.
    #[serde(rename = "browser_close")]
    Close,
}

impl Tool {
    /// Every tool, in the order they are offered.
    pub const ALL: [Tool; 13] = [
        Tool::Navigate,
        Tool::Back,
        Tool::Snapshot,
        Tool::Markdown,
        Tool::Search,
        Tool::Click,
        Tool::Fill,
        Tool::SelectOption,
        Tool::PressKey,
        Tool::Scroll,
        Tool::WaitForText,
        Tool::Screenshot,
        Tool::Close,
    ];

    /// Its name, which is Obscura's.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Tool::Navigate => "browser_navigate",
            Tool::Back => "browser_back",
            Tool::Snapshot => "browser_snapshot",
            Tool::Markdown => "browser_markdown",
            Tool::Search => "browser_search",
            Tool::Click => "browser_click",
            Tool::Fill => "browser_fill",
            Tool::SelectOption => "browser_select_option",
            Tool::PressKey => "browser_press_key",
            Tool::Scroll => "browser_scroll",
            Tool::WaitForText => "browser_wait_for_text",
            Tool::Screenshot => "browser_screenshot",
            Tool::Close => "browser_close",
        }
    }

    /// The tool called `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    /// The JSON Schema of its arguments: Obscura's, without what is of no use here.
    #[must_use]
    pub fn input_schema(self) -> Value {
        let text = |what: &str| json!({"type": "string", "description": what});
        let element = "The ref of the element in the last browser_snapshot, such as e1-3";
        let selector = "A CSS selector, when there is no ref";
        let (properties, required) = match self {
            Tool::Navigate => (
                json!({"url": text("An http or https address on the public internet")}),
                json!(["url"]),
            ),
            Tool::Back | Tool::Screenshot | Tool::Close => (json!({}), json!([])),
            Tool::Snapshot | Tool::Markdown => (
                json!({"max_chars": {"type": "integer", "minimum": 1, "maximum": 20000,
                    "description": "How much of the page, in characters (default 4000)"}}),
                json!([]),
            ),
            Tool::Search => (
                json!({"query": text("The words to find")}),
                json!(["query"]),
            ),
            Tool::Click => (
                json!({"ref": text(element), "selector": text(selector)}),
                json!([]),
            ),
            Tool::Fill => (
                json!({"ref": text(element), "selector": text(selector), "value": text("What the field holds then")}),
                json!(["value"]),
            ),
            Tool::SelectOption => (
                json!({"selector": text("The CSS selector of the select element"), "value": text("The option, by its value or text")}),
                json!(["selector", "value"]),
            ),
            Tool::PressKey => (
                json!({"key": text("Such as Enter, Tab or Escape"), "selector": text("The CSS selector of the element that gets it")}),
                json!(["key"]),
            ),
            Tool::Scroll => (
                json!({"direction": {"type": "string", "enum": ["top", "bottom", "up", "down", "left", "right"]},
                    "ref": text("An element to scroll to instead")}),
                json!([]),
            ),
            Tool::WaitForText => (
                json!({"text": text("The words"), "timeout": {"type": "integer", "minimum": 1, "maximum": MAX_WAIT_SECS,
                    "description": "Seconds (default 20)"}}),
                json!(["text"]),
            ),
        };
        json!({"type": "object", "additionalProperties": false, "properties": properties, "required": required})
    }

    /// The arguments as the browser gets them, or `None` when they are not what [`Tool::input_schema`] says.
    #[must_use]
    pub fn arguments(self, mut given: Map<String, Value>) -> Option<Map<String, Value>> {
        let schema = self.input_schema();
        let known = schema["properties"].as_object()?;
        for (name, value) in &given {
            let rule = known.get(name)?;
            let fits = match rule["type"].as_str()? {
                "integer" => value.as_u64().is_some_and(|n| {
                    n >= rule["minimum"].as_u64().unwrap_or(0)
                        && n <= rule["maximum"].as_u64().unwrap_or(u64::MAX)
                }),
                _ => {
                    value.is_string() && rule["enum"].as_array().is_none_or(|of| of.contains(value))
                }
            };
            if !fits {
                return None;
            }
        }
        let required = schema["required"].as_array()?;
        if required
            .iter()
            .any(|name| !given.contains_key(name.as_str().unwrap_or_default()))
        {
            return None;
        }
        match self {
            Tool::Navigate => {
                let url = url::Url::parse(given.get("url")?.as_str()?).ok()?;
                if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
                    return None;
                }
            }
            Tool::Click | Tool::Fill
                if !given.contains_key("ref") && !given.contains_key("selector") =>
            {
                return None;
            }
            Tool::WaitForText => {
                given
                    .entry("timeout")
                    .or_insert_with(|| json!(MAX_WAIT_SECS));
            }
            _ => {}
        }
        Some(given)
    }
}

/// One call to one browser.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Call {
    /// Which browser: [`is_key`]. The chat's, and it says nothing of the chat.
    pub browser: String,
    /// Whose it is: [`is_key`]. One person has only so many browsers at once.
    pub person: String,
    /// What to do.
    pub tool: Tool,
    /// With what.
    #[serde(default)]
    pub arguments: Map<String, Value>,
}

impl std::fmt::Debug for Call {
    /// Never an argument: an address or a text is a person's.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Call")
            .field("tool", &self.tool)
            .finish_non_exhaustive()
    }
}

/// What the browser said.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Answer {
    /// What the page says, or why the tool failed.
    #[serde(default)]
    pub text: String,
    /// The tool failed: no such element, a page that does not open.
    #[serde(default)]
    pub failed: bool,
    /// A PNG.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "base64_bytes"
    )]
    pub picture: Option<Vec<u8>>,
}

impl std::fmt::Debug for Answer {
    /// Never what the page says.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Answer")
            .field("bytes", &self.text.len())
            .field("failed", &self.failed)
            .field("picture", &self.picture.as_ref().map(Vec::len))
            .finish()
    }
}

impl Answer {
    /// The answer within the limits: its text cut, and `None` for a picture that is too large or not a PNG.
    #[must_use]
    pub fn checked(mut self) -> Option<Self> {
        if let Some(picture) = &self.picture
            && (picture.len() > MAX_PICTURE_BYTES || !picture.starts_with(PNG))
        {
            return None;
        }
        if self.text.len() > MAX_TEXT_BYTES {
            let mut end = MAX_TEXT_BYTES - 64;
            while !self.text.is_char_boundary(end) {
                end -= 1;
            }
            let rest = self.text.len() - end;
            self.text.truncate(end);
            self.text
                .push_str(&format!("\n[... {rest} bytes left out ...]"));
        }
        Some(self)
    }
}

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BrowserError {
    /// Every place is taken by a browser at work.
    #[error("every browser is in use")]
    Busy,
    /// The chat has no page open: none was opened, or its browser is gone.
    #[error("no page is open")]
    NoPage,
    /// The browser took too long or too much and was ended, with its page and cookies.
    #[error("the browser was ended")]
    Ended,
    /// No service, or it did not answer in time.
    #[error("the browser service could not be reached")]
    Unreachable,
    /// The call is not one the service takes.
    #[error("the browser service refused the call")]
    Refused,
    /// The answer is over a limit or not an answer.
    #[error("the browser service's answer is not one")]
    BadAnswer,
}

/// The future of a call.
pub type Calling<'a> = Pin<Box<dyn Future<Output = Result<Answer, BrowserError>> + Send + 'a>>;

/// The browsers of the chats.
pub trait Browser: Send + Sync + 'static {
    /// Makes `call` on its browser, which [`Tool::Navigate`] starts when there is none. Calls to one browser run one after
    /// the other. [`Tool::Close`] on no browser is a success.
    fn call(&self, call: Call) -> Calling<'_>;
}

/// Whether `key` may name a browser or a person: 64 digits of lower-case hex, a digest.
#[must_use]
pub fn is_key(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize as _, Deserializer, Serializer};

    #[allow(clippy::ref_option)] // the signature serde calls
    pub fn serialize<S: Serializer>(
        bytes: &Option<Vec<u8>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match bytes {
            Some(bytes) => serializer.serialize_str(&STANDARD.encode(bytes)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Vec<u8>>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|text| {
                STANDARD
                    .decode(text)
                    .map_err(|_| serde::de::Error::custom("not base64"))
            })
            .transpose()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_tool_has_one_name_everywhere() {
        for tool in Tool::ALL {
            assert_eq!(serde_json::to_value(tool).unwrap(), json!(tool.name()));
            assert_eq!(Tool::named(tool.name()), Some(tool));
        }
        for never in [
            "browser_evaluate",
            "browser_get_cookies",
            "browser_storage_state",
            "bash",
        ] {
            assert_eq!(Tool::named(never), None);
        }
    }

    #[test]
    fn arguments_are_what_the_schema_says_or_nothing() {
        for (tool, good) in [
            (Tool::Navigate, json!({"url": "https://example.com/a?b=c"})),
            (Tool::Snapshot, json!({"max_chars": 500})),
            (Tool::Click, json!({"ref": "e1-2"})),
            (Tool::Scroll, json!({"direction": "down"})),
            (Tool::Close, json!({})),
        ] {
            assert_eq!(tool.arguments(args(good.clone())), Some(args(good)));
        }
        assert_eq!(
            Tool::WaitForText.arguments(args(json!({"text": "Done"}))),
            Some(args(json!({"text": "Done", "timeout": 20})))
        );
        for (tool, bad) in [
            (Tool::Navigate, json!({})),
            (Tool::Navigate, json!({"url": "file:///etc/passwd"})),
            (Tool::Navigate, json!({"url": "javascript:alert(1)"})),
            (Tool::Navigate, json!({"url": "example.com"})),
            (Tool::Navigate, json!({"url": 1})),
            (Tool::Snapshot, json!({"max_chars": 9_000_000})),
            (Tool::Click, json!({})),
            (Tool::Screenshot, json!({"width": 32768})),
            (Tool::Scroll, json!({"direction": "sideways"})),
            (Tool::WaitForText, json!({"text": "x", "timeout": 600})),
        ] {
            assert_eq!(tool.arguments(args(bad.clone())), None, "{tool:?} {bad}");
        }
    }

    #[test]
    fn an_answer_is_held_to_the_limits() {
        let long = Answer {
            text: "é".repeat(MAX_TEXT_BYTES),
            ..Answer::default()
        };
        let cut = long.checked().unwrap();
        assert!(cut.text.len() <= MAX_TEXT_BYTES && cut.text.ends_with("left out ...]"));
        let picture = |bytes: Vec<u8>| {
            Answer {
                picture: Some(bytes),
                ..Answer::default()
            }
            .checked()
        };
        assert!(picture([PNG, b"x"].concat()).is_some());
        assert!(picture(b"<html>".to_vec()).is_none());
        assert!(picture([PNG, &vec![0; MAX_PICTURE_BYTES]].concat()).is_none());
    }

    #[test]
    fn nothing_of_a_person_is_in_a_debug_line() {
        let call = Call {
            browser: "a".repeat(64),
            person: "b".repeat(64),
            tool: Tool::Navigate,
            arguments: args(json!({"url": "https://secret.example"})),
        };
        assert!(!format!("{call:?}").contains("secret"));
        let answer = Answer {
            text: "secret".into(),
            ..Answer::default()
        };
        assert!(!format!("{answer:?}").contains("secret"));
        assert!(is_key(&call.browser) && !is_key("../x") && !is_key(&"A".repeat(64)));
    }
}
