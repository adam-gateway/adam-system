//! What a person's task holds beside its words and its Kombi (ADR 0151): how each run is set up, and what starts one.
//!
//! A task is a [`Schedule`](crate::Schedule) whose timetable is [`Timetable::Triggers`](crate::Timetable::Triggers): a list
//! of at most [`MAX_TRIGGERS`], of which each cron arms the clock, each call waits for a signed request and each GitHub
//! trigger for an event of a repository. Pure: it reads no clock and checks no signature.

use std::fmt;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::ids::ThreadId;
use crate::pick::ModelPick;
use crate::schedule::{CronHandle, ScheduleRefusal, Timetable};

/// The most triggers one task has.
pub const MAX_TRIGGERS: usize = 10;

/// The most characters of a task's name.
pub const MAX_TASK_NAME_CHARS: usize = 120;

/// The most characters of the name of a caller.
pub const MAX_CALL_NAME_CHARS: usize = 60;

/// The id of a trigger in its task: 12 lowercase letters or digits. It stands in the address a call is sent to, and is no
/// secret: what lets a call in is its signature.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TriggerId(String);

impl TriggerId {
    const LEN: usize = 12;

    /// Reads an id; `None` for anything but 12 characters of `[a-z0-9]`.
    pub fn parse(text: &str) -> Option<Self> {
        let ok = text.len() == Self::LEN
            && text
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase());
        ok.then(|| TriggerId(text.to_owned()))
    }

    /// An id made of 16 bytes of entropy: the same bytes make the same id.
    pub fn from_entropy(entropy: [u8; 16]) -> Self {
        let id = crate::schedule::ScheduleId::from_entropy(entropy);
        TriggerId(id.as_str().trim_start_matches("s-").to_owned())
    }

    /// The text of the id.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TriggerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The public key a caller signs with. Whoever makes one has checked that it is a key of its kind.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CallKey {
    /// An Ed25519 key.
    Ed25519([u8; 32]),
    /// A P-256 key, as its uncompressed point.
    P256([u8; 65]),
}

impl CallKey {
    /// The kind's name.
    pub const fn kind(&self) -> &'static str {
        match self {
            CallKey::Ed25519(_) => "ed25519",
            CallKey::P256(_) => "p256",
        }
    }

    /// The key's bytes.
    pub const fn bytes(&self) -> &[u8] {
        match self {
            CallKey::Ed25519(bytes) => bytes,
            CallKey::P256(bytes) => bytes,
        }
    }

    /// The key of `kind` with these bytes; `None` for another kind or length.
    pub fn from_parts(kind: &str, bytes: &[u8]) -> Option<Self> {
        match kind {
            "ed25519" => bytes.try_into().ok().map(CallKey::Ed25519),
            "p256" => bytes.try_into().ok().map(CallKey::P256),
            _ => None,
        }
    }

    /// `<kind>:<lower-case hex>`: one text for one key, as a statement is signed for it.
    pub fn to_text(&self) -> String {
        use fmt::Write as _;
        let mut text = format!("{}:", self.kind());
        for byte in self.bytes() {
            // writing to a string cannot fail
            let _ = write!(text, "{byte:02x}");
        }
        text
    }

    /// Reads what [`to_text`](Self::to_text) wrote.
    pub fn parse(text: &str) -> Option<Self> {
        let (kind, hex) = text.split_once(':')?;
        if hex.len() % 2 != 0 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return None;
        }
        let bytes: Option<Vec<u8>> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
            .collect();
        Self::from_parts(kind, &bytes?)
    }
}

/// The most characters of a label of GitHub.
const MAX_LABEL_CHARS: usize = 50;

/// What happens on GitHub that starts a run of a task. Closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum GithubHappening {
    /// Somebody opened an issue.
    IssueOpened,
    /// Somebody opened a pull request.
    PullRequestOpened,
    /// Somebody wrote a comment on an issue or a pull request.
    Comment,
    /// Somebody handed in a review of a pull request.
    Review,
    /// Somebody pushed to the default branch.
    Push,
    /// Somebody put this label on an issue or a pull request.
    Label {
        /// The label's name.
        label: String,
    },
}

impl GithubHappening {
    /// The wire spelling, without the label.
    pub const fn as_str(&self) -> &'static str {
        match self {
            GithubHappening::IssueOpened => "issue_opened",
            GithubHappening::PullRequestOpened => "pull_request_opened",
            GithubHappening::Comment => "comment",
            GithubHappening::Review => "review",
            GithubHappening::Push => "push",
            GithubHappening::Label { .. } => "label",
        }
    }

    /// The label, where it is one.
    pub fn label(&self) -> Option<&str> {
        match self {
            GithubHappening::Label { label } => Some(label),
            GithubHappening::IssueOpened
            | GithubHappening::PullRequestOpened
            | GithubHappening::Comment
            | GithubHappening::Review
            | GithubHappening::Push => None,
        }
    }

    /// Reads the wire spelling. A label is needed for `label`, and wrong for any other; `None` for both and for a word that
    /// is none.
    pub fn parse(event: &str, label: Option<&str>) -> Option<Self> {
        if let Some(label) = label.map(str::trim) {
            let ok = event == "label"
                && !label.is_empty()
                && label.chars().count() <= MAX_LABEL_CHARS
                && !label.chars().any(char::is_control);
            return ok.then(|| GithubHappening::Label {
                label: label.to_owned(),
            });
        }
        [
            GithubHappening::IssueOpened,
            GithubHappening::PullRequestOpened,
            GithubHappening::Comment,
            GithubHappening::Review,
            GithubHappening::Push,
        ]
        .into_iter()
        .find(|one| one.as_str() == event)
    }

    /// Whether `other` is the same happening. GitHub's labels are the same in any case.
    pub fn is(&self, other: &GithubHappening) -> bool {
        self.as_str() == other.as_str()
            && self.label().map(str::to_lowercase) == other.label().map(str::to_lowercase)
    }
}

/// What starts a run of a task. Closed: a new kind is a new variant, so every match must say what it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerKind {
    /// At the times of a cron expression in a zone.
    Cron {
        /// The expression, its fields joined by one space.
        expr: String,
        /// `UTC`, or an IANA zone name.
        zone: String,
        /// The parse of `expr`.
        parsed: CronHandle,
    },
    /// Whenever the holder of the key's private half sends a signed request.
    Call {
        /// What the person calls the caller.
        name: Option<String>,
        /// The public half.
        key: CallKey,
    },
    /// Whenever this happens in a repository that an App of the person's is installed on (ADR 0136).
    Github {
        /// `owner/name`.
        repository: String,
        /// What happens.
        happening: GithubHappening,
    },
}

impl TriggerKind {
    /// A GitHub trigger.
    ///
    /// # Errors
    /// [`ScheduleRefusal::BadRepository`] unless `repository` is `owner/name`.
    pub fn github(repository: &str, happening: GithubHappening) -> Result<Self, ScheduleRefusal> {
        let repository = repository.trim();
        if !crate::is_safe_repository(repository) {
            return Err(ScheduleRefusal::BadRepository);
        }
        Ok(TriggerKind::Github {
            repository: repository.to_owned(),
            happening,
        })
    }

    /// Whether `happening` in `repository` starts a run by this trigger. GitHub's names are the same in any case.
    pub fn waits_for(&self, repository: &str, happening: &GithubHappening) -> bool {
        match self {
            TriggerKind::Github {
                repository: of,
                happening: what,
            } => of.eq_ignore_ascii_case(repository) && what.is(happening),
            TriggerKind::Cron { .. } | TriggerKind::Call { .. } => false,
        }
    }

    /// Whether both start a run for the same reason, whatever they are called.
    fn same_as(&self, other: &TriggerKind) -> bool {
        match (self, other) {
            (TriggerKind::Call { key, .. }, TriggerKind::Call { key: other, .. }) => key == other,
            (
                TriggerKind::Github { .. },
                TriggerKind::Github {
                    repository,
                    happening,
                },
            ) => self.waits_for(repository, happening),
            _ => self == other,
        }
    }

    /// A cron trigger.
    ///
    /// # Errors
    /// As [`Timetable::cron`].
    pub fn cron(expr: &str, zone: &str) -> Result<Self, ScheduleRefusal> {
        match Timetable::cron(expr, zone)? {
            Timetable::Cron { expr, zone, parsed } => Ok(TriggerKind::Cron { expr, zone, parsed }),
            Timetable::At(_) | Timetable::Triggers(_) => Err(ScheduleRefusal::CronFields),
        }
    }
}

/// One trigger of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trigger {
    /// Its id in the task.
    pub id: TriggerId,
    /// What it waits for.
    pub kind: TriggerKind,
}

/// The triggers of a task: one to [`MAX_TRIGGERS`], each with an id of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Triggers(Vec<Trigger>);

impl Triggers {
    /// Checks a list.
    ///
    /// # Errors
    /// [`ScheduleRefusal::NoTrigger`], [`ScheduleRefusal::TooManyTriggers`], [`ScheduleRefusal::RepeatedTrigger`] or
    /// [`ScheduleRefusal::NameTooLong`] (of a caller).
    pub fn new(triggers: Vec<Trigger>) -> Result<Self, ScheduleRefusal> {
        if triggers.is_empty() {
            return Err(ScheduleRefusal::NoTrigger);
        }
        if triggers.len() > MAX_TRIGGERS {
            return Err(ScheduleRefusal::TooManyTriggers);
        }
        let repeated = triggers.iter().enumerate().any(|(i, one)| {
            triggers[..i]
                .iter()
                .any(|other| other.id == one.id || other.kind.same_as(&one.kind))
        });
        if repeated {
            return Err(ScheduleRefusal::RepeatedTrigger);
        }
        let long = triggers.iter().any(|trigger| match &trigger.kind {
            TriggerKind::Call { name, .. } => name
                .as_ref()
                .is_some_and(|name| name.chars().count() > MAX_CALL_NAME_CHARS),
            TriggerKind::Cron { .. } | TriggerKind::Github { .. } => false,
        });
        if long {
            return Err(ScheduleRefusal::NameTooLong);
        }
        Ok(Triggers(triggers))
    }

    /// The triggers, in the person's order.
    pub fn as_slice(&self) -> &[Trigger] {
        &self.0
    }

    /// The trigger `id`.
    pub fn get(&self, id: &TriggerId) -> Option<&Trigger> {
        self.0.iter().find(|trigger| &trigger.id == id)
    }

    /// The first time any of the crons is due strictly after `after`.
    pub(crate) fn next_due(&self, after: Timestamp) -> Option<Timestamp> {
        self.0
            .iter()
            .filter_map(|trigger| match &trigger.kind {
                TriggerKind::Cron { zone, parsed, .. } => parsed.next_due(zone, after),
                TriggerKind::Call { .. } | TriggerKind::Github { .. } => None,
            })
            .min()
    }
}

/// How each run of a task is set up. The default is what a schedule made before ADR 0151 does: the Kombi's own model and
/// tools, and one chat for every run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSettings {
    /// The name the person gave it.
    pub name: Option<String>,
    /// The model and the thinking they picked.
    pub pick: ModelPick,
    /// The ids of the tool servers and connectors each run starts with.
    pub tools: Vec<String>,
    /// Whether every run goes on in one chat. Off, each run is a chat of its own.
    pub one_chat: bool,
}

impl Default for RunSettings {
    fn default() -> Self {
        RunSettings {
            name: None,
            pick: ModelPick::default(),
            tools: Vec::new(),
            one_chat: true,
        }
    }
}

impl RunSettings {
    /// Checks what the core can: the length of the name.
    ///
    /// # Errors
    /// [`ScheduleRefusal::NameTooLong`].
    pub fn check(&self) -> Result<(), ScheduleRefusal> {
        let long = self
            .name
            .as_ref()
            .is_some_and(|name| name.chars().count() > MAX_TASK_NAME_CHARS);
        if long {
            return Err(ScheduleRefusal::NameTooLong);
        }
        Ok(())
    }
}

/// Why a run of a task began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunCause {
    /// A time of one of its crons came.
    Cron,
    /// A signed call.
    Call,
    /// An event on GitHub.
    Github,
    /// The person asked for a run now.
    Person,
}

impl RunCause {
    /// The wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            RunCause::Cron => "cron",
            RunCause::Call => "call",
            RunCause::Github => "github",
            RunCause::Person => "person",
        }
    }

    /// Reads [`as_str`](Self::as_str).
    pub fn parse(text: &str) -> Option<Self> {
        [
            RunCause::Cron,
            RunCause::Call,
            RunCause::Github,
            RunCause::Person,
        ]
        .into_iter()
        .find(|cause| cause.as_str() == text)
    }
}

/// One run of a task: when and why it began, and the chat it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRun {
    /// When it began.
    pub at: Timestamp,
    /// Why.
    pub cause: RunCause,
    /// Who or what in particular: the name of the caller, or `owner/name#number` on GitHub.
    pub label: Option<String>,
    /// The chat.
    pub thread: ThreadId,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn id(n: u8) -> TriggerId {
        TriggerId::from_entropy([n; 16])
    }

    fn cron(n: u8, expr: &str) -> Trigger {
        Trigger {
            id: id(n),
            kind: TriggerKind::cron(expr, "UTC").unwrap(),
        }
    }

    fn call(n: u8) -> Trigger {
        Trigger {
            id: id(n),
            kind: TriggerKind::Call {
                name: None,
                key: CallKey::Ed25519([n; 32]),
            },
        }
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn the_earliest_cron_arms_the_clock() {
        let triggers =
            Triggers::new(vec![cron(1, "0 9 * * *"), call(2), cron(3, "30 7 * * *")]).unwrap();
        let task = Timetable::Triggers(triggers);
        let first = task.next_due(at("2027-01-01T00:00:00Z"));
        assert_eq!(first, Some(at("2027-01-01T07:30:00Z")));
        let second = task.next_due(at("2027-01-01T07:30:00Z"));
        assert_eq!(second, Some(at("2027-01-01T09:00:00Z")));
    }

    #[test]
    fn a_task_that_only_waits_for_calls_is_never_due() {
        let task = Timetable::Triggers(Triggers::new(vec![call(1)]).unwrap());
        assert_eq!(task.next_due(at("2027-01-01T00:00:00Z")), None);
    }

    #[test]
    fn a_list_has_one_to_ten_triggers_and_none_twice() {
        assert_eq!(Triggers::new(Vec::new()), Err(ScheduleRefusal::NoTrigger));
        assert!(Triggers::new((1..=10).map(call).collect()).is_ok());
        assert_eq!(
            Triggers::new((1..=11).map(call).collect()),
            Err(ScheduleRefusal::TooManyTriggers)
        );
        let same_id = Trigger {
            id: id(1),
            ..call(2)
        };
        let same_work = Trigger {
            id: id(2),
            ..call(1)
        };
        for twin in [same_id, same_work] {
            assert_eq!(
                Triggers::new(vec![call(1), twin]),
                Err(ScheduleRefusal::RepeatedTrigger)
            );
        }
    }

    #[test]
    fn a_caller_has_a_short_name_and_its_key_once() {
        let named = |n: u8, name: &str| Trigger {
            id: id(n),
            kind: TriggerKind::Call {
                name: Some(name.to_owned()),
                key: CallKey::Ed25519([9; 32]),
            },
        };
        let triggers = Triggers::new(vec![named(1, "Build server")]).unwrap();
        assert_eq!(triggers.get(&id(1)), Some(&named(1, "Build server")));
        assert_eq!(triggers.get(&id(2)), None);
        assert_eq!(
            Triggers::new(vec![named(1, "one"), named(2, "other")]),
            Err(ScheduleRefusal::RepeatedTrigger)
        );
        assert_eq!(
            Triggers::new(vec![named(1, &"n".repeat(MAX_CALL_NAME_CHARS + 1))]),
            Err(ScheduleRefusal::NameTooLong)
        );
    }

    #[test]
    fn a_github_trigger_waits_for_one_thing_in_one_repository() {
        let label = |text: &str| GithubHappening::parse("label", Some(text)).unwrap();
        let on = |repository: &str, what| TriggerKind::github(repository, what).unwrap();
        let opened = on("Acme/Shop", GithubHappening::PullRequestOpened);
        assert!(opened.waits_for("acme/shop", &GithubHappening::PullRequestOpened));
        assert!(!opened.waits_for("acme/shop", &GithubHappening::IssueOpened));
        assert!(!opened.waits_for("acme/other", &GithubHappening::PullRequestOpened));
        assert!(on("acme/shop", label("Bug")).waits_for("acme/shop", &label("bug")));
        assert!(!on("acme/shop", label("bug")).waits_for("acme/shop", &label("docs")));
        for bad in ["", "acme", "acme/shop/x", "https://github.com/acme/shop"] {
            assert_eq!(
                TriggerKind::github(bad, GithubHappening::Push),
                Err(ScheduleRefusal::BadRepository),
                "{bad}"
            );
        }
        // the same event twice, in another case, is one trigger
        let twice = [opened, on("acme/shop", GithubHappening::PullRequestOpened)];
        let list = twice
            .into_iter()
            .zip(1..)
            .map(|(kind, n)| Trigger { id: id(n), kind });
        assert_eq!(
            Triggers::new(list.collect()),
            Err(ScheduleRefusal::RepeatedTrigger)
        );
    }

    #[test]
    fn a_happening_reads_its_own_words_and_a_label_only_with_its_name() {
        for word in [
            "issue_opened",
            "pull_request_opened",
            "comment",
            "review",
            "push",
        ] {
            assert_eq!(GithubHappening::parse(word, None).unwrap().as_str(), word);
            assert_eq!(GithubHappening::parse(word, Some("bug")), None);
        }
        let long = "l".repeat(MAX_LABEL_CHARS + 1);
        for (word, label) in [
            ("label", None),
            ("label", Some(" ")),
            ("label", Some("a\nb")),
            ("label", Some(long.as_str())),
            ("star", None),
        ] {
            assert_eq!(
                GithubHappening::parse(word, label),
                None,
                "{word} {label:?}"
            );
        }
    }

    #[test]
    fn a_key_reads_back_from_its_text() {
        for key in [CallKey::Ed25519([0xab; 32]), CallKey::P256([4; 65])] {
            assert_eq!(CallKey::parse(&key.to_text()), Some(key));
        }
        let short = format!("ed25519:{}", "ab".repeat(31));
        let upper = format!("ed25519:{}", "AB".repeat(32));
        let multibyte = format!("ed25519:{}", "é".repeat(32));
        for bad in ["", "ed25519", "rsa:abab", &short, &upper, &multibyte] {
            assert_eq!(CallKey::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_trigger_id_is_twelve_letters_or_digits() {
        assert_eq!(TriggerId::parse(id(7).as_str()), Some(id(7)));
        for bad in ["", "abc", "ABCDEFGHIJKL", "abcdefghijklm", "abc/efghijkl"] {
            assert_eq!(TriggerId::parse(bad), None);
        }
    }

    #[test]
    fn a_name_has_a_limit() {
        let named = |n: usize| RunSettings {
            name: Some("é".repeat(n)),
            ..RunSettings::default()
        };
        assert_eq!(named(MAX_TASK_NAME_CHARS).check(), Ok(()));
        assert_eq!(
            named(MAX_TASK_NAME_CHARS + 1).check(),
            Err(ScheduleRefusal::NameTooLong)
        );
    }
}
