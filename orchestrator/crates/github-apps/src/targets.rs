//! Which Kombi an App's event is for (ADR 0136, `routing.md`): [`KombiTargets`] from the event alone, and
//! [`OwnKombis`], which also knows the Kombis the person made.

use futures::future::BoxFuture;
use orch_core::{AgentId, CloudAgentKind, UserId, is_valid_agent_id};
use orch_ports::{CloudAgentStore, GithubAppsError, GithubEvent, GithubTarget, GithubTargets};

/// An App for one Kombi is for that Kombi, whatever the label says. An App for the person is for the Kombi the label `kombi:<name>` names,
/// else for the person's default agent. The name goes through the agent rules of the thread (the person must be
/// allowed to use the agent), so a label cannot reach an agent the person could not.
#[derive(Debug, Clone)]
pub struct KombiTargets {
    label: String,
    default_agent: Option<AgentId>,
}

impl KombiTargets {
    /// `label` is the start label (`kombi`), whose `<label>:<name>` form picks a Kombi; `default_agent` is where
    /// an App of a person goes when no label picks one (`None`: such an event starts nothing).
    pub fn new(label: impl Into<String>, default_agent: Option<AgentId>) -> Self {
        Self {
            label: label.into().to_lowercase(),
            default_agent,
        }
    }

    /// What the label `<label>:<name>` says, in lower case; `None` when the event has no such label.
    fn name(&self, event: &GithubEvent) -> Option<String> {
        let label = event.label.as_deref()?.to_lowercase();
        let name = label.strip_prefix(&format!("{}:", self.label))?;
        Some(name.trim().to_owned())
    }

    fn named(&self, event: &GithubEvent) -> Option<AgentId> {
        self.name(event)
            .filter(|name| is_valid_agent_id(name))
            .map(AgentId::new)
    }
}

impl GithubTargets for KombiTargets {
    fn target<'a>(
        &'a self,
        event: &'a GithubEvent,
    ) -> BoxFuture<'a, Result<Option<GithubTarget>, GithubAppsError>> {
        Box::pin(async move {
            // An App made for one Kombi is that Kombi's, whatever the label says; the label picks among the
            // Kombis of an App made for the person.
            let agent = event
                .kombi
                .as_deref()
                .filter(|k| is_valid_agent_id(k))
                .map(AgentId::new)
                .or_else(|| self.named(event))
                .or_else(|| self.default_agent.clone());
            Ok(agent.map(|agent| GithubTarget { agent, team: None }))
        })
    }
}

/// [`KombiTargets`], with the Kombis the App's owner made in `store`.
///
/// The id of a Kombi is random, so a person can't write it in a label. With an App of the person, the label
/// `kombi:<name>` picks the Kombi of that id or of that **title** (`kombi:release-notes` is "Release notes"), and
/// an event no label names a Kombi for goes to the person's first Kombi that runs commands. What the person's own
/// Kombis do not answer is answered by [`KombiTargets`]. Only the owner's own rows are read, so a label never
/// reaches another person's Kombi.
pub struct OwnKombis<S> {
    inner: KombiTargets,
    store: S,
}

impl<S: CloudAgentStore> OwnKombis<S> {
    /// `inner` answers what the rows of `store` do not.
    pub fn new(inner: KombiTargets, store: S) -> Self {
        Self { inner, store }
    }

    async fn own(&self, event: &GithubEvent) -> Result<Option<AgentId>, GithubAppsError> {
        let rows = self
            .store
            .list(&UserId::new(event.owner.as_str()))
            .await
            .map_err(|e| GithubAppsError(e.to_string()))?;
        // Oldest first, so "the first" stays the same Kombi while the person makes more.
        let found = match self.inner.name(event) {
            Some(name) => rows.iter().find(|row| row.id.as_str() == name).or_else(|| {
                let wanted = slug(&name);
                rows.iter()
                    .find(|row| !wanted.is_empty() && slug(&row.form.title) == wanted)
            }),
            None => rows
                .iter()
                .find(|row| row.form.kind == CloudAgentKind::Coder),
        };
        Ok(found.map(|row| AgentId::new(row.id.as_str())))
    }
}

impl<S> std::fmt::Debug for OwnKombis<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnKombis")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

impl<S: CloudAgentStore> GithubTargets for OwnKombis<S> {
    fn target<'a>(
        &'a self,
        event: &'a GithubEvent,
    ) -> BoxFuture<'a, Result<Option<GithubTarget>, GithubAppsError>> {
        Box::pin(async move {
            if event.kombi.is_none()
                && let Some(agent) = self.own(event).await?
            {
                return Ok(Some(GithubTarget { agent, team: None }));
            }
            self.inner.target(event).await
        })
    }
}

/// A title as a label writes it: lower case, and one `-` for everything between its letters and digits.
fn slug(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}
