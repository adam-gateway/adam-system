//! When an agent summarises a long chat (`compaction/v1`, ADR 0153).
//!
//! A Kombi's form holds a [`CompactionPoint`] and its person's own words for the summary; a chat may
//! hold a point of its own, which wins. The orchestrator summarises nothing: it writes the Kombi's
//! setting into the agent's folder, and tells an agent whose live card lists the extension what the
//! chat says. It is a **hint**: an agent without the extension gets the plain message (ADR 0008).

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pick::ModelPick;

/// The URI of `compaction/v1`.
pub const COMPACTION_EXTENSION: &str = "https://agents.vymalo.com/a2a/extensions/compaction/v1";

/// The word that gives a chat back to its agent's own setting.
pub const COMPACTION_DEFAULT: &str = "default";

/// The most characters of a Kombi's own words for the summary: what the agent's folder takes.
pub const MAX_COMPACTION_KEEP_CHARS: usize = 2_000;

/// When a chat is summarised. Closed (ADR 0004).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum CompactionPoint {
    /// Sooner: shorter requests, and older details go sooner.
    Early,
    /// Near the end of what the model reads.
    #[default]
    Normal,
    /// As late as the model's window allows.
    Late,
}

impl CompactionPoint {
    /// Every point, soonest first.
    pub const ALL: [CompactionPoint; 3] = [
        CompactionPoint::Early,
        CompactionPoint::Normal,
        CompactionPoint::Late,
    ];

    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            CompactionPoint::Early => "early",
            CompactionPoint::Normal => "normal",
            CompactionPoint::Late => "late",
        }
    }

    /// The point `word` spells exactly.
    pub fn parse(word: &str) -> Option<CompactionPoint> {
        CompactionPoint::ALL
            .into_iter()
            .find(|p| p.as_str() == word)
    }
}

impl fmt::Display for CompactionPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What an agent is told of a chat: a point, or that the chat has none of its own. The agent keeps what it was
/// told last, so a chat that went back to its agent's setting says so.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionHint {
    /// As the agent does by itself.
    AgentDefault,
    /// The chat's own point.
    At(CompactionPoint),
}

impl CompactionHint {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            CompactionHint::AgentDefault => COMPACTION_DEFAULT,
            CompactionHint::At(point) => point.as_str(),
        }
    }
}

impl From<Option<CompactionPoint>> for CompactionHint {
    fn from(point: Option<CompactionPoint>) -> Self {
        point.map_or(CompactionHint::AgentDefault, CompactionHint::At)
    }
}

/// What a live card says under `compaction/v1`: the agent takes every point, and its own is `default`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionOffer {
    /// The agent's own point.
    pub default: CompactionPoint,
}

impl CompactionOffer {
    /// Reads the `params` of the card's entry: `{"when": [..], "default": ".."}`. `None` when the list
    /// lacks a point of this build or the default is not one: such a card offers nothing (ADR 0008).
    pub fn from_params(params: &Value) -> Option<CompactionOffer> {
        let when = params.get("when")?.as_array()?;
        CompactionPoint::ALL
            .iter()
            .all(|p| when.iter().any(|w| w.as_str() == Some(p.as_str())))
            .then_some(())?;
        let default = CompactionPoint::parse(params.get("default")?.as_str()?)?;
        Some(CompactionOffer { default })
    }
}

/// What a person set for one chat: the pick its messages start from, and when it is summarised. Kept as
/// one value of the thread's row; a release that predates the second member reads the first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadDefaults {
    /// The default model and reasoning effort (ADR 0086).
    #[serde(flatten)]
    pub pick: ModelPick,
    /// When the chat is summarised. Absent: as its agent does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction: Option<CompactionPoint>,
}

impl ThreadDefaults {
    /// Whether nothing is set.
    pub fn is_empty(&self) -> bool {
        self.pick.is_empty() && self.compaction.is_none()
    }
}

impl From<ModelPick> for ThreadDefaults {
    fn from(pick: ModelPick) -> Self {
        ThreadDefaults {
            pick,
            compaction: None,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_word_is_read_exactly_and_the_default_is_no_point() {
        for point in CompactionPoint::ALL {
            assert_eq!(CompactionPoint::parse(point.as_str()), Some(point));
            assert_eq!(json!(point), json!(point.as_str()));
        }
        for word in ["", "Early", "never", COMPACTION_DEFAULT] {
            assert_eq!(CompactionPoint::parse(word), None, "{word}");
        }
    }

    #[test]
    fn a_card_offers_every_point_or_nothing() {
        let good =
            json!({"when": ["early", "normal", "late", "someday"], "default": "late", "x": 1});
        assert_eq!(
            CompactionOffer::from_params(&good).map(|o| o.default),
            Some(CompactionPoint::Late)
        );
        for bad in [
            json!({}),
            json!({"when": ["early", "normal"], "default": "normal"}),
            json!({"when": "early", "default": "normal"}),
            json!({"when": ["early", "normal", "late"]}),
            json!({"when": ["early", "normal", "late"], "default": "never"}),
        ] {
            assert_eq!(CompactionOffer::from_params(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_release_that_predates_the_point_reads_the_pick_beside_it() {
        let both = ThreadDefaults {
            pick: ModelPick::model("deep").unwrap(),
            compaction: Some(CompactionPoint::Early),
        };
        let kept = json!({"model": "deep", "compaction": "early"});
        assert_eq!(serde_json::to_value(&both).unwrap(), kept);
        assert_eq!(
            serde_json::from_value::<ThreadDefaults>(kept.clone()).unwrap(),
            both
        );
        assert_eq!(
            serde_json::from_value::<ModelPick>(kept).unwrap(),
            both.pick
        );
        // and a row it wrote says nothing of the point
        let old: ThreadDefaults = serde_json::from_value(json!({"model": "deep"})).unwrap();
        assert_eq!(old, both.pick.into());
        assert!(ThreadDefaults::default().is_empty());
    }
}
