//! A task that the agent of a chat suggests to its person (ADR 0151, `docs/api/tasks-v1/proposal.md`).
//!
//! A suggestion makes no task. It is one event of the chat, and the person's app shows it as a card that opens its form,
//! filled in. The person picks the Kombi, the tools and the limit, and their device signs.
//!
//! An agent knows no key and may not know a zone, so both may be missing here where a [`TriggerKind`](crate::TriggerKind)
//! has them.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::project_line::{ProposalRefusal, proposal_text};
use crate::schedule::ScheduleRefusal;
use crate::task_plan::{
    GithubHappening, MAX_CALL_NAME_CHARS, MAX_TASK_NAME_CHARS, MAX_TRIGGERS, TriggerKind,
};

/// A suggested task, as the log, the stream and the tool write it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskProposal {
    /// The same suggestion, said twice in one job, has the same one.
    pub id: Uuid,
    /// What to call the task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// What it does each time.
    pub prompt: String,
    /// Whether each run is a chat of its own.
    pub new_chat: bool,
    /// What starts it.
    pub triggers: Vec<ProposedTrigger>,
}

/// A trigger of a [`TaskProposal`]. The members are those of a task's trigger on the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProposedTrigger {
    /// At the times of a cron expression.
    Cron {
        /// The expression.
        cron: String,
        /// Its zone. Missing, that of the person's device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<String>,
    },
    /// When a program of the person's calls. The person adds its public key.
    Call {
        /// What to call the program.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
    },
    /// When something happens in a repository.
    Github {
        /// `owner/name`. Missing, the person picks one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repository: Option<String>,
        /// What happens, as a task's trigger spells it.
        event: String,
        /// The label, for the event `label`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}

/// What an agent said, before it is checked.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskDraft {
    /// See [`TaskProposal::name`].
    #[serde(default)]
    pub name: Option<String>,
    /// See [`TaskProposal::prompt`].
    pub prompt: String,
    /// See [`TaskProposal::new_chat`].
    #[serde(default = "yes")]
    pub new_chat: bool,
    /// See [`TaskProposal::triggers`].
    pub triggers: Vec<ProposedTrigger>,
}

const fn yes() -> bool {
    true
}

/// Why a draft is no suggestion.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TaskDraftRefusal {
    /// The prompt is blank, too long, or holds a control character.
    #[error("the prompt: {0}")]
    Prompt(#[from] ProposalRefusal),
    /// None, or too many.
    #[error("a task has 1 to {MAX_TRIGGERS} triggers")]
    Triggers,
    /// A happening nobody waits for.
    #[error(
        "event is one of issue_opened, pull_request_opened, comment, review, push, label; label is given for label only"
    )]
    Event,
    /// A time or a repository that a task refuses too.
    #[error(transparent)]
    Trigger(#[from] ScheduleRefusal),
}

impl TaskDraft {
    /// The suggestion with the id `id`.
    ///
    /// # Errors
    /// [`TaskDraftRefusal`], which says what the agent has to change.
    pub fn checked(self, id: Uuid) -> Result<TaskProposal, TaskDraftRefusal> {
        let prompt = proposal_text(&self.prompt)?;
        if self.triggers.is_empty() || self.triggers.len() > MAX_TRIGGERS {
            return Err(TaskDraftRefusal::Triggers);
        }
        let triggers: Result<Vec<_>, _> = self.triggers.into_iter().map(checked).collect();
        Ok(TaskProposal {
            id,
            name: self.name.and_then(|name| line(&name, MAX_TASK_NAME_CHARS)),
            prompt,
            new_chat: self.new_chat,
            triggers: triggers?,
        })
    }
}

fn checked(trigger: ProposedTrigger) -> Result<ProposedTrigger, TaskDraftRefusal> {
    Ok(match trigger {
        ProposedTrigger::Cron { cron, zone } => {
            let kind = TriggerKind::cron(&cron, zone.as_deref().unwrap_or("UTC"))?;
            let cron = match kind {
                TriggerKind::Cron { expr, .. } => expr,
                TriggerKind::Call { .. } | TriggerKind::Github { .. } => cron,
            };
            ProposedTrigger::Cron { cron, zone }
        }
        ProposedTrigger::Call { name } => ProposedTrigger::Call {
            name: name.and_then(|name| line(&name, MAX_CALL_NAME_CHARS)),
        },
        ProposedTrigger::Github {
            repository,
            event,
            label,
        } => {
            let happening =
                GithubHappening::parse(&event, label.as_deref()).ok_or(TaskDraftRefusal::Event)?;
            if let Some(repository) = &repository {
                TriggerKind::github(repository, happening.clone())?;
            }
            ProposedTrigger::Github {
                repository: repository.map(|r| r.trim().to_owned()),
                event,
                label: happening.label().map(str::to_owned),
            }
        }
    })
}

/// One line of at most `max` characters, or none when nothing is left.
fn line(raw: &str, max: usize) -> Option<String> {
    let clean: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cut: String = clean.trim().chars().take(max).collect();
    Some(cut.trim_end().to_owned()).filter(|line| !line.is_empty())
}
