//! Short live pieces (ADR 0118, amendment of 2026-12-27): the words alone, for a client that asks.
//!
//! While an agent writes, a stream carries the reply in small pieces, several a second. As a whole
//! event, each repeats the type, the message id, the subagent run and the live marker around a few
//! letters. A [`Shortener`] writes the first piece whole and each piece that only **continues** it
//! as a bare string, its `delta`. An [`Expander`] gives every event back as it was.
//!
//! | Event | On the wire |
//! |---|---|
//! | a live `TEXT_MESSAGE_CONTENT` or `REASONING_MESSAGE_CONTENT` | whole, and the reader keeps it as the base |
//! | the same event as the base but for its `delta`, at the offset where the last piece ended | its `delta`, a string |
//! | any other event | whole; the base stays |
//!
//! The rule needs no counter on the wire: both sides move the base by the same words. The base
//! belongs to one connection, so each connection has a new pair. Pure: no I/O, no clock.

use serde_json::Value;

/// The query of a call that asks for short live pieces: `/rpc/procedure.runAgent?short-pieces=true`, and `connectThread` the
/// same. It is no argument of the procedures: a new argument changes the contract, so an older server would refuse the
/// call. An older server ignores this query and answers with whole events, which [`Expander`] passes on.
pub const QUERY: &str = "short-pieces=true";

/// The metadata key of a live piece, whose `offset` says where it begins, in UTF-16 code units.
const LIVE: &str = "vymalo.live";

/// The last live piece: the event without its words, and where the next piece begins.
#[derive(Debug, Clone, PartialEq)]
struct Base {
    /// The event with an empty `delta` and an `offset` of 0.
    event: Value,
    next: u64,
}

/// The `offset` of a live piece of words that says nothing but its offset: a piece marked `final`
/// is the log's word, not a live one, and always goes whole.
fn offset(event: &Value) -> Option<u64> {
    let kind = event.get("type")?.as_str()?;
    if !matches!(kind, "TEXT_MESSAGE_CONTENT" | "REASONING_MESSAGE_CONTENT") {
        return None;
    }
    let live = event.get("metadata")?.get(LIVE)?.as_object()?;
    live.get("offset")?.as_u64().filter(|_| live.len() == 1)
}

/// `event`, a live piece, with other words at another offset.
fn with(event: &Value, start: u64, words: &str) -> Option<Value> {
    let mut event = event.clone();
    *event
        .get_mut("metadata")?
        .get_mut(LIVE)?
        .get_mut("offset")? = Value::from(start);
    *event.get_mut("delta")? = Value::from(words);
    Some(event)
}

fn utf16_len(text: &str) -> u64 {
    text.encode_utf16().map(|_| 1u64).sum()
}

impl Base {
    /// Takes `event` apart when it is a live piece: the base it makes, where it begins, its words. Any other event is only
    /// looked at, not copied: a replay holds large ones.
    fn of(event: &Value) -> Option<(Base, u64, &str)> {
        let start = offset(event)?;
        let words = event.get("delta")?.as_str()?;
        let base = Base {
            event: with(event, 0, "")?,
            next: start.checked_add(utf16_len(words))?,
        };
        Some((base, start, words))
    }
}

/// Shortens the events of one connection. See the module documentation.
#[derive(Debug, Clone, Default)]
pub struct Shortener {
    base: Option<Base>,
}

impl Shortener {
    /// A shortener that has written nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The event to write: the words alone when it continues the last live piece, else `event`.
    /// An event that is a resume point (it carries an id) goes whole: give it to [`Shortener::whole`].
    #[must_use]
    pub fn shorten(&mut self, event: Value) -> Value {
        let Some((base, start, words)) = Base::of(&event) else {
            return event;
        };
        let continues = self
            .base
            .as_ref()
            .is_some_and(|last| last.next == start && last.event == base.event);
        let words = continues.then(|| Value::from(words));
        self.base = Some(base);
        words.unwrap_or(event)
    }

    /// Notes an event that goes whole whatever it says. The reader moves its base by every whole live piece, so this side
    /// does too.
    pub fn whole(&mut self, event: &Value) {
        if let Some((base, _, _)) = Base::of(event) {
            self.base = Some(base);
        }
    }
}

/// Gives the events of one connection back as they were. See the module documentation.
#[derive(Debug, Clone, Default)]
pub struct Expander {
    base: Option<Base>,
}

impl Expander {
    /// An expander that has read nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The whole event. Give it every event of the connection, in order, resume points too. `None` for words with no piece before them, which no server writes.
    #[must_use]
    pub fn expand(&mut self, event: Value) -> Option<Value> {
        let Value::String(words) = event else {
            if let Some((base, _, _)) = Base::of(&event) {
                self.base = Some(base);
            }
            return Some(event);
        };
        let base = self.base.as_mut()?;
        let start = base.next;
        base.next = start.checked_add(utf16_len(&words))?;
        with(&base.event, start, &words)
    }
}
