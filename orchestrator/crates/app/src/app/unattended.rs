//! Work that starts while its person is away: a schedule or a task of theirs, or an event of their GitHub App (ADR 0145). **Off unless
//! `keyPledges.schedules`, `keyPledges.githubEvents` or `keyPledges.tasks` is on.**
//!
//! Nobody is there to sign the prompt, so the person signs beforehand how much the work may use a month, for at most 90
//! days. The statement is a key's ([`key_pledges`](super::key_pledges)), kept under an id that is a digest of the work
//! itself ([`schedule_pledge_id`], [`github_pledge_id`]): it holds for that agent, prompt and timetable, or that App, and
//! for nothing else. Here it is found and put in the place of the message's signature. Whoever counts checks it, at every
//! call.

use orch_core::{
    AgentId, EdgeKeyId, KeyPledgeRefusal, Schedule, ScheduleSpec, SignedPrompt, ThreadId,
    Timestamp, Timetable, TriggerKind, Triggers, UserId,
};
use orch_ports::{Clock as _, IdGen as _, Ports, ScheduleStore as _};
use orch_prompt_envelope::{
    Binding, Received, TaskTrigger, TaskWork, When, github_pledge_id, schedule_pledge_id,
    task_pledge_id,
};

use super::App;
use super::key_pledges::store_refusal;
use crate::AppError;

/// A message nobody signed, with the statement that pays for it.
pub(crate) struct Unsigned {
    /// The id the message is given: the statement's binding names it.
    pub(crate) message_id: String,
    /// The statement, bound to the message.
    pub(crate) prompt: SignedPrompt,
}

/// The id a statement for a schedule of `spec` is kept under. `spec.agent` is the agent's own id, never an alias.
fn schedule_key(spec: &ScheduleSpec) -> Result<EdgeKeyId, AppError> {
    let when = match &spec.timetable {
        Timetable::Cron { expr, zone, .. } => When::Cron { expr, zone },
        Timetable::At(at) => When::At(at.as_second()),
        Timetable::Triggers(triggers) => return task_key(spec, triggers),
    };
    key_of(&schedule_pledge_id(spec.agent.as_str(), &spec.prompt, when))
}

/// The id the owner of a schedule or a task of `spec` signs its limit for.
///
/// # Errors
/// [`AppError::Internal`] never happens: the digest is a key's id.
pub fn limit_key_of(spec: &ScheduleSpec) -> Result<String, AppError> {
    Ok(schedule_key(spec)?.as_str().to_owned())
}

fn signed_trigger(kind: &TriggerKind) -> TaskTrigger<'_> {
    match kind {
        TriggerKind::Cron { expr, zone, .. } => TaskTrigger::Cron { expr, zone },
        TriggerKind::Call { key, .. } => TaskTrigger::Call { key: key.to_text() },
        TriggerKind::Github {
            repository,
            happening,
        } => TaskTrigger::Github {
            repository: repository.to_lowercase(),
            event: match happening.label() {
                Some(label) => format!("{}:{}", happening.as_str(), label.to_lowercase()),
                None => happening.as_str().to_owned(),
            },
        },
    }
}

fn task_key(spec: &ScheduleSpec, triggers: &Triggers) -> Result<EdgeKeyId, AppError> {
    let pick = &spec.settings.pick;
    key_of(&task_pledge_id(&TaskWork {
        agent: spec.agent.as_str(),
        prompt: &spec.prompt,
        model: pick.model.as_ref().map_or("", |model| model.as_str()),
        effort: pick.reasoning_effort.map_or("", |effort| effort.as_str()),
        one_chat: spec.settings.one_chat,
        tools: spec.settings.tools.iter().map(String::as_str).collect(),
        triggers: triggers
            .as_slice()
            .iter()
            .map(|t| signed_trigger(&t.kind))
            .collect(),
    }))
}

fn key_of(id: &str) -> Result<EdgeKeyId, AppError> {
    EdgeKeyId::parse(id).map_err(|_| AppError::internal("the id of unattended work is no key's id"))
}

impl<P: Ports> App<P> {
    /// Whether people make tasks here, and their tasks run.
    pub fn tasks_on(&self) -> bool {
        self.cfg.key_pledges.as_ref().is_some_and(|s| s.tasks)
    }

    /// Whether a schedule of `spec` needs a signed limit of its own: a task always does.
    pub(crate) fn is_signed_for(&self, spec: &ScheduleSpec) -> bool {
        spec.is_task() || self.cfg.key_pledges.as_ref().is_some_and(|s| s.schedules)
    }

    /// What `owner` signed for `key`, if it holds at `now`.
    async fn unattended_statement(
        &self,
        owner: &UserId,
        key: &EdgeKeyId,
        now: Timestamp,
    ) -> Result<Option<String>, AppError> {
        let Some(settings) = self.cfg.key_pledges.as_ref() else {
            return Ok(None);
        };
        let kept = settings
            .store
            .find(owner, key)
            .await
            .map_err(store_refusal)?;
        Ok(kept
            .filter(|pledge| pledge.ends_at > now)
            .map(|pledge| pledge.statement))
    }

    /// [`unattended_statement`](Self::unattended_statement), asked of whoever counts before work starts with it. One that was
    /// ended before its time, for example with the device that signed it, is forgotten: the person then sees that the work
    /// needs a limit, and signs again.
    async fn standing_statement(
        &self,
        owner: &UserId,
        key: &EdgeKeyId,
        now: Timestamp,
    ) -> Result<Option<String>, AppError> {
        let Some(settings) = self.cfg.key_pledges.as_ref() else {
            return Ok(None);
        };
        let Some(statement) = self.unattended_statement(owner, key, now).await? else {
            return Ok(None);
        };
        if settings.is_taken(key, &statement).await {
            return Ok(Some(statement));
        }
        // they may have signed again since it was read: that one stays, and is asked about the next time
        let kept = self.unattended_statement(owner, key, now).await?;
        if kept.as_deref() != Some(statement.as_str()) {
            return Ok(kept);
        }
        tracing::info!("a limit for unattended work was ended before its time");
        settings
            .store
            .remove(owner, key)
            .await
            .map_err(store_refusal)?;
        Ok(None)
    }

    /// What `owner` signed for a schedule of `spec`, if whoever counts still takes it: read before a firing is claimed.
    ///
    /// # Errors
    /// [`KeyPledgeRefusal::Unavailable`] when the store cannot be read or written.
    pub(crate) async fn standing_schedule_statement(
        &self,
        owner: &UserId,
        spec: &ScheduleSpec,
        now: Timestamp,
    ) -> Result<Option<String>, AppError> {
        self.standing_statement(owner, &schedule_key(spec)?, now)
            .await
    }

    /// What `owner` signed for a schedule of `spec`, if it holds at `now`.
    ///
    /// # Errors
    /// [`KeyPledgeRefusal::Unavailable`] when the store cannot be read.
    pub(crate) async fn schedule_statement(
        &self,
        owner: &UserId,
        spec: &ScheduleSpec,
        now: Timestamp,
    ) -> Result<Option<String>, AppError> {
        self.unattended_statement(owner, &schedule_key(spec)?, now)
            .await
    }

    /// The message `text` that a firing of `spec` writes to `thread`, with its statement; `None` where none is asked for.
    ///
    /// # Errors
    /// [`KeyPledgeRefusal::Missing`] when none holds.
    pub(crate) async fn sign_firing(
        &self,
        owner: &UserId,
        spec: &ScheduleSpec,
        thread: ThreadId,
        text: &str,
    ) -> Result<Option<Unsigned>, AppError> {
        if !self.is_signed_for(spec) {
            return Ok(None);
        }
        let statement = self
            .schedule_statement(owner, spec, self.ports().clock().now())
            .await?;
        let statement = statement.ok_or(KeyPledgeRefusal::Missing)?;
        Ok(Some(self.unsigned(
            statement,
            thread,
            &spec.agent,
            text,
            owner,
        )))
    }

    /// The id the owner of the App at `hook` signs a limit for; `None` where none is asked for.
    pub(crate) fn github_limit_key(&self, hook: &str) -> Option<String> {
        let settings = self.cfg.key_pledges.as_ref()?;
        settings.github_events.then(|| github_pledge_id(hook))
    }

    /// The message an event of the App at `hook` writes to `thread`, with the statement `owner` signed for the App; `None`
    /// where none holds: the run then waits for its person, as every unsigned one does.
    ///
    /// # Errors
    /// [`KeyPledgeRefusal::Unavailable`] when the store cannot be read: the event is tried again.
    pub(crate) async fn sign_github(
        &self,
        owner: &UserId,
        hook: &str,
        thread: ThreadId,
        agent: &AgentId,
        text: &str,
    ) -> Result<Option<Unsigned>, AppError> {
        let Some(id) = self.github_limit_key(hook) else {
            return Ok(None);
        };
        let key = key_of(&id)?;
        let statement = self
            .standing_statement(owner, &key, self.ports().clock().now())
            .await?;
        Ok(statement.map(|statement| self.unsigned(statement, thread, agent, text, owner)))
    }

    fn unsigned(
        &self,
        statement: String,
        thread: ThreadId,
        agent: &AgentId,
        text: &str,
        owner: &UserId,
    ) -> Unsigned {
        let message_id = self.ports().ids().new_id().to_string();
        let content = serde_json::Value::from(text);
        let binding = Binding::of(&Received {
            thread: &thread.to_string(),
            agent: agent.as_str(),
            msg: &message_id,
            content: &content,
            forwarded_props: None,
            // no statement can name an account yet (ADR 0147), so the gateway refuses the run: the person never pays for it
            account: orch_core::AccountMember::account_of(owner),
        });
        Unsigned {
            message_id,
            prompt: SignedPrompt::new(statement, binding.to_b64u()).with_message(content, None),
        }
    }

    /// Forgets what `owner` signed for a schedule of `spec` that was deleted, unless another schedule of theirs is the same.
    /// Best effort: what stays starts nothing, and ends by itself.
    pub(crate) async fn forget_schedule_statement(&self, owner: &UserId, spec: &ScheduleSpec) {
        let Some(settings) = self.cfg.key_pledges.as_ref() else {
            return;
        };
        let Ok(key) = schedule_key(spec) else {
            return;
        };
        let theirs = self
            .ports()
            .store()
            .list_schedules(owner, Some(&spec.agent));
        match theirs.await {
            Ok(rows) => {
                let same = |s: &Schedule| schedule_key(&s.spec).is_ok_and(|k| k == key);
                if rows.iter().any(|s| s.state.is_active() && same(s)) {
                    return;
                }
            }
            Err(error) => {
                tracing::warn!(error = %orch_core::report(&error), "the statement of a deleted schedule was kept");
                return;
            }
        }
        if let Err(error) = settings.store.remove(owner, &key).await {
            tracing::warn!(error = %orch_core::report(&error), "the statement of a deleted schedule was kept");
        }
    }
}
