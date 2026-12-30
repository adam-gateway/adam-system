//! Live text: the words of an agent's reply while it is being written (ADR 0027).
//!
//! The log holds an agent's **final** words only (`agent_message`). A [`LiveText`] is what travels
//! *before* that: a piece of the reply, relayed between processes and shown by whoever is looking
//! at the thread, never stored and never a resume point. Nothing here decides anything: these are
//! plain data, so the port that carries them (`Wakeup`, in `orch-ports`) and
//! the code that folds them into frames can agree on one shape without the core knowing about
//! either.

use crate::ids::{AgentId, ThreadId};

/// Largest piece of text one [`LiveChunk`] carries when the orchestrator relays it, in bytes. A
/// relay cuts its pieces to this size; an implementation of the port may split one further to fit
/// its transport.
pub const MAX_LIVE_PIECE_BYTES: usize = 6 * 1024;

/// Whether a piece is the end of the stream it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiveEnd {
    /// More may follow.
    Open,
    /// The agent said it is the last piece: its whole text now follows in the log.
    Last,
    /// The agent gave up on the reply (the generation failed): no final text follows from this
    /// stream, and whoever shows it should say so rather than leave it hanging.
    Abandoned,
}

impl LiveEnd {
    /// The one-letter code an implementation of the port may use on the wire: `o`, `l`, `a`.
    pub const fn code(self) -> char {
        match self {
            LiveEnd::Open => 'o',
            LiveEnd::Last => 'l',
            LiveEnd::Abandoned => 'a',
        }
    }

    /// The end a [`code`](Self::code) names.
    pub const fn from_code(code: char) -> Option<Self> {
        match code {
            'o' => Some(LiveEnd::Open),
            'l' => Some(LiveEnd::Last),
            'a' => Some(LiveEnd::Abandoned),
            _ => None,
        }
    }
}

/// What a stream is the words of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LiveKind {
    /// The agent's reply: the log states it whole as an `agent_message`.
    #[default]
    Reply,
    /// The agent's model thinking before it answers (ADR 0044, `kind: "reasoning"` of
    /// `text-stream/v1`): the log states it whole as an `agent_reasoning`.
    Reasoning,
    /// An interface the agent draws while it is still writing it (`kind: "a2ui"` of `text-stream/v1`):
    /// the text is lines, each one A2UI message as JSON. The log states the whole surface as a
    /// `ui_surface` with the same surface id.
    Surface,
    /// No words: what the agent, which is starting, waits for (ADR 0155). Every piece is a whole
    /// [`StartNotice`] at offset 0, and the log never states it.
    Start,
}

impl LiveKind {
    /// The one-letter code an implementation of the port may use on the wire: `t` for a reply (text),
    /// `r` for reasoning, `s` for a surface, `w` for a start (waking).
    pub const fn code(self) -> char {
        match self {
            LiveKind::Reply => 't',
            LiveKind::Reasoning => 'r',
            LiveKind::Surface => 's',
            LiveKind::Start => 'w',
        }
    }

    /// The kind a [`code`](Self::code) names.
    pub const fn from_code(code: char) -> Option<Self> {
        match code {
            't' => Some(LiveKind::Reply),
            'r' => Some(LiveKind::Reasoning),
            's' => Some(LiveKind::Surface),
            'w' => Some(LiveKind::Start),
            _ => None,
        }
    }
}

/// What an agent that is starting waits for, in the order it happens (ADR 0155).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StartPhase {
    /// It is asleep, or was just asked to start: nothing more is known.
    Waking,
    /// A machine is found or made for it, which can take minutes.
    Machine,
    /// It has its machine and starts on it.
    Agent,
}

impl StartPhase {
    /// The word of the wire and of the API.
    pub const fn as_str(self) -> &'static str {
        match self {
            StartPhase::Waking => "waking",
            StartPhase::Machine => "machine",
            StartPhase::Agent => "agent",
        }
    }

    /// The phase a [word](Self::as_str) names.
    pub fn parse(word: &str) -> Option<Self> {
        [StartPhase::Waking, StartPhase::Machine, StartPhase::Agent]
            .into_iter()
            .find(|phase| phase.as_str() == word)
    }
}

/// What a person who waits for a starting agent is told: the text of a [`LiveKind::Start`] piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartNotice {
    /// What the agent waits for.
    pub phase: StartPhase,
    /// How long the message has waited, in milliseconds. A length and not a time, so the clock of
    /// whoever shows it does not matter.
    pub waited_ms: u64,
}

impl StartNotice {
    /// The text of the piece: the phase and the wait, with a space between.
    pub fn to_text(self) -> String {
        format!("{} {}", self.phase.as_str(), self.waited_ms)
    }

    /// The notice a [text](Self::to_text) says.
    pub fn from_text(text: &str) -> Option<Self> {
        let (phase, waited) = text.split_once(' ')?;
        Some(StartNotice {
            phase: StartPhase::parse(phase)?,
            waited_ms: waited.parse().ok()?,
        })
    }
}

/// One piece of a streamed reply, or of the reasoning that came before it.
///
/// `message_id` is the id the agent gave the stream; the log's `agent_message` (or, for
/// [`LiveKind::Reasoning`], `agent_reasoning`) that states the whole text has the same id, which is
/// how the live text and the persisted one are matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveChunk {
    /// The stream's id, which is also the id of the message that will state its whole text.
    pub message_id: String,
    /// Where `text` begins in the whole text, counted in **UTF-8 bytes**. A piece whose offset is
    /// not the end of what a receiver already has is either an overlap (a repeat, trimmed) or a gap
    /// (something was lost, until a later piece starts from the beginning again).
    pub offset: u64,
    /// The piece itself. May be empty (the last piece of a stream often is).
    pub text: String,
    /// Whether the stream ends with this piece.
    pub end: LiveEnd,
    /// What the stream is the words of.
    pub kind: LiveKind,
}

/// A piece of live text and what it belongs to: the unit the `Wakeup` port
/// (`orch-ports`) publishes and delivers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveText {
    /// The thread whose reply this is.
    pub thread: ThreadId,
    /// The agent writing it.
    pub agent: AgentId,
    /// The piece.
    pub chunk: LiveChunk,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_round_trips_through_its_code() {
        for kind in [
            LiveKind::Reply,
            LiveKind::Reasoning,
            LiveKind::Surface,
            LiveKind::Start,
        ] {
            assert_eq!(LiveKind::from_code(kind.code()), Some(kind));
        }
        assert_eq!(LiveKind::from_code('x'), None);
        assert_eq!(LiveKind::default(), LiveKind::Reply);
    }

    #[test]
    fn a_start_notice_round_trips_through_its_text_and_nothing_else_is_one() {
        for phase in [StartPhase::Waking, StartPhase::Machine, StartPhase::Agent] {
            let notice = StartNotice {
                phase,
                waited_ms: 47_000,
            };
            assert_eq!(StartNotice::from_text(&notice.to_text()), Some(notice));
        }
        for text in [
            "",
            "machine",
            "machine x",
            "machine -1",
            "Machine 1",
            "nap 1",
        ] {
            assert_eq!(StartNotice::from_text(text), None, "{text:?}");
        }
    }

    #[test]
    fn every_end_round_trips_through_its_code() {
        for end in [LiveEnd::Open, LiveEnd::Last, LiveEnd::Abandoned] {
            assert_eq!(LiveEnd::from_code(end.code()), Some(end));
        }
        assert_eq!(LiveEnd::from_code('x'), None);
        assert_eq!(LiveEnd::from_code('O'), None);
    }
}
