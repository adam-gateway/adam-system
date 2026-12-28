//! Which work a person signed for before it happens: a schedule of theirs, or what the events of their GitHub App start
//! (ADR 0145). Nobody is there to sign the prompt when such work begins, so the statement of a [key
//! pledge](crate::read_key_pledge) goes with it, signed for an id made here.
//!
//! **The id is a digest of the work itself.** The device signs the id, so it signs what a schedule sends, to whom and when: a
//! schedule changed by anybody else has another id, and nothing was signed for that. The person's app makes the same id from
//! the same words, so the rule below is a contract (`docs/api/config/people/key-pledges-unattended.md`).
//!
//! ```text
//! key_schedule + hex(SHA-256(CBOR["schedule/v1", agent, prompt, "cron", expression, zone])[0..20])
//! key_schedule + hex(SHA-256(CBOR["schedule/v1", agent, prompt, "at", whole seconds since the Unix epoch, ""])[0..20])
//! key_github   + hex(SHA-256(CBOR["github-app/v1", hook])[0..20])
//! key_task     + hex(SHA-256(CBOR["task/v1", agent, prompt, model, effort, chat, count of tools, ...tools, ...triggers])[0..20])
//! ```
//!
//! Every member is a text string. The identity provider gives no key an id of either shape: its own are shorter.

use std::fmt::Write as _;

use crate::binding::{head, text};
use crate::jcs::sha256;

/// The longest an unattended pledge runs from its signature, in seconds: 90 days, and a day for the clocks.
pub const MAX_UNATTENDED_LIFE_SECS: u64 = 91 * 86_400;

/// How many bytes of the digest the id holds.
const DIGEST_LEN: usize = 20;
const SCHEDULE: &str = "key_schedule";
const GITHUB: &str = "key_github";
const TASK: &str = "key_task";

/// When a schedule fires, as its owner wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When<'a> {
    /// A cron expression, and the zone it is read in.
    Cron {
        /// The expression, its fields joined by one space.
        expr: &'a str,
        /// The zone's name.
        zone: &'a str,
    },
    /// Once, in whole seconds since the Unix epoch.
    At(i64),
}

/// The id the pledge of a schedule is signed for. `agent` is the agent's own id, never an alias.
#[must_use]
pub fn schedule_pledge_id(agent: &str, prompt: &str, when: When<'_>) -> String {
    match when {
        When::Cron { expr, zone } => id(
            SCHEDULE,
            &["schedule/v1", agent, prompt, "cron", expr, zone],
        ),
        When::At(second) => id(
            SCHEDULE,
            &["schedule/v1", agent, prompt, "at", &second.to_string(), ""],
        ),
    }
}

/// The id the pledge of a GitHub App is signed for: what its events start counts towards it. `hook` is the random id in the
/// App's webhook address.
#[must_use]
pub fn github_pledge_id(hook: &str) -> String {
    id(GITHUB, &["github-app/v1", hook])
}

/// A task (ADR 0151), as its owner signs for it. Its name and the names of its callers are not signed for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskWork<'a> {
    /// The agent's own id, never an alias.
    pub agent: &'a str,
    /// The words.
    pub prompt: &'a str,
    /// The model picked; empty for the agent's own.
    pub model: &'a str,
    /// The thinking picked; empty for the model's own.
    pub effort: &'a str,
    /// Whether every run goes on in one chat.
    pub one_chat: bool,
    /// The ids of the tool servers, in any order.
    pub tools: Vec<&'a str>,
    /// What starts it, in the person's order.
    pub triggers: Vec<TaskTrigger<'a>>,
}

/// One trigger of a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskTrigger<'a> {
    /// A cron expression, its fields joined by one space, and its zone.
    Cron {
        /// The expression.
        expr: &'a str,
        /// The zone's name.
        zone: &'a str,
    },
    /// A signed call: the public key as `<kind>:<lower-case hex>`.
    Call {
        /// The key.
        key: String,
    },
    /// An event on GitHub.
    Github {
        /// `owner/name`, in lower case.
        repository: String,
        /// The event's word, and after a colon the label in lower case where it is one.
        event: String,
    },
}

/// The id the pledge of a task is signed for: whoever changes what it sends, to whom, with which model and tools, or what
/// starts it, has no pledge.
#[must_use]
pub fn task_pledge_id(work: &TaskWork<'_>) -> String {
    let mut tools = work.tools.clone();
    tools.sort_unstable();
    tools.dedup();
    let count = tools.len().to_string();
    let chat = if work.one_chat { "one" } else { "new" };
    let mut members = vec![
        "task/v1",
        work.agent,
        work.prompt,
        work.model,
        work.effort,
        chat,
        &count,
    ];
    members.extend(tools);
    for trigger in &work.triggers {
        members.extend(match trigger {
            TaskTrigger::Cron { expr, zone } => ["cron", expr, zone],
            TaskTrigger::Call { key } => ["call", key, ""],
            TaskTrigger::Github { repository, event } => ["github", repository, event],
        });
    }
    id(TASK, &members)
}

/// What starts work that nobody is there to sign for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unattended {
    /// A schedule of the person's.
    Schedule,
    /// The events of a GitHub App of the person's.
    Github,
    /// A task of the person's.
    Task,
}

impl Unattended {
    /// What `key` is the pledge id of; `None` for the id of an API key.
    #[must_use]
    pub fn of_key(key: &str) -> Option<Self> {
        [
            (SCHEDULE, Self::Schedule),
            (GITHUB, Self::Github),
            (TASK, Self::Task),
        ]
        .into_iter()
        .find(|(prefix, _)| key.strip_prefix(prefix).is_some_and(is_digest))
        .map(|(_, kind)| kind)
    }
}

fn is_digest(text: &str) -> bool {
    text.len() == 2 * DIGEST_LEN && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn id(prefix: &str, members: &[&str]) -> String {
    let mut preimage = Vec::new();
    head(&mut preimage, 4, members.len());
    for member in members {
        text(&mut preimage, member);
    }
    let mut id = prefix.to_owned();
    for byte in sha256(&preimage).iter().take(DIGEST_LEN) {
        // writing to a string cannot fail
        let _ = write!(id, "{byte:02x}");
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAILY: When<'_> = When::Cron {
        expr: "0 9 * * *",
        zone: "Europe/Berlin",
    };

    /// The vectors of the contract. The person's app has the same ones.
    #[test]
    fn the_ids_are_those_of_the_contract() {
        assert_eq!(
            schedule_pledge_id("chat", "Read me the news.", DAILY),
            "key_schedule06da9295f0ae671d7719a13a4c702b1b9fd747ab"
        );
        assert_eq!(
            schedule_pledge_id("chat", "Read me the news.", When::At(1_800_000_000)),
            "key_schedule7169d4feb6274abf9e5faa1f83ab9fea3886129c"
        );
        assert_eq!(
            github_pledge_id("hk_1"),
            "key_github4efa09e7e253646eb6685ee1d90925138ae3b71b"
        );
        assert_eq!(
            task_pledge_id(&task()),
            "key_task61f0b9c9ef2885ff98602c3cb7ea1e38791546ab"
        );
        let mut on_github = task();
        on_github.triggers.push(TaskTrigger::Github {
            repository: "acme/shop".to_owned(),
            event: "label:bug".to_owned(),
        });
        assert_eq!(
            task_pledge_id(&on_github),
            "key_task4d015251e6ad4f4b5240f8c5fcd567a971fb3d21"
        );
    }

    #[test]
    fn whatever_changes_the_work_changes_the_id() {
        let signed = schedule_pledge_id("chat", "Read me the news.", DAILY);
        let hourly = When::Cron {
            expr: "0 * * * *",
            zone: "Europe/Berlin",
        };
        let elsewhere = When::Cron {
            expr: "0 9 * * *",
            zone: "UTC",
        };
        for other in [
            schedule_pledge_id("coder", "Read me the news.", DAILY),
            schedule_pledge_id("chat", "Delete my files.", DAILY),
            schedule_pledge_id("chat", "Read me the news.", hourly),
            schedule_pledge_id("chat", "Read me the news.", elsewhere),
            schedule_pledge_id("chatRead", " me the news.", DAILY),
        ] {
            assert_ne!(other, signed);
        }
        assert_ne!(github_pledge_id("a"), github_pledge_id("b"));
    }

    fn task() -> TaskWork<'static> {
        TaskWork {
            agent: "chat",
            prompt: "Read me the news.",
            model: "fast",
            effort: "low",
            one_chat: false,
            tools: vec!["search", "u-1"],
            triggers: vec![
                TaskTrigger::Cron {
                    expr: "0 9 * * *",
                    zone: "Europe/Berlin",
                },
                TaskTrigger::Call {
                    key: format!("ed25519:{}", "ab".repeat(32)),
                },
            ],
        }
    }

    #[test]
    fn whatever_changes_a_task_changes_its_id() {
        let signed = task_pledge_id(&task());
        assert_eq!(Unattended::of_key(&signed), Some(Unattended::Task));
        let turned = TaskWork {
            tools: vec!["u-1", "search", "u-1"],
            ..task()
        };
        assert_eq!(task_pledge_id(&turned), signed);
        let mut fewer = task();
        fewer.triggers.pop();
        for other in [
            TaskWork {
                agent: "coder",
                ..task()
            },
            TaskWork {
                prompt: "Delete my files.",
                ..task()
            },
            TaskWork {
                model: "",
                ..task()
            },
            TaskWork {
                effort: "",
                ..task()
            },
            TaskWork {
                one_chat: true,
                ..task()
            },
            TaskWork {
                tools: vec!["search"],
                ..task()
            },
            fewer,
        ] {
            assert_ne!(task_pledge_id(&other), signed, "{other:?}");
        }
    }

    #[test]
    fn no_api_key_has_such_an_id() {
        let schedule = schedule_pledge_id("a", "b", When::At(1));
        assert_eq!(Unattended::of_key(&schedule), Some(Unattended::Schedule));
        let github = github_pledge_id("a");
        assert_eq!(Unattended::of_key(&github), Some(Unattended::Github));
        for key in ["key_a1", "key_schedule", "key_github00", "", "key_tz4a98"] {
            assert_eq!(Unattended::of_key(key), None, "{key:?}");
        }
    }
}
