//! What a person signs for their API keys, and the messages those keys send (ADR 0141; `putKeyPledge`, `listKeyPledges`).
//! **Off unless the deployment has a `keyPledges` section**: both then answer `key_pledges_off`, and the edge's authenticator
//! lets no key in.
//!
//! The identity provider makes a key and says what it may do. A key that writes needs more: a script has no device, so
//! nobody signs what it sends. The person's device signs once, for the key, how much it may use a month and until when. The
//! orchestrator reads that statement, hands it to whoever counts ([`KeyPayer`]), keeps it, and sends it in place of a
//! message's signature with every message the key writes ([`App::key_statement`]). It checks no signature itself.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use orch_core::{
    Classify as _, EdgeKeyId, ErrorClass, KeptKeyPledge, KeyPledgeRefusal, Timestamp, UserId,
};
use orch_ports::{
    Clock as _, KeyPayer, KeyPayerError, KeyPledges, KeyPledgesError, Ports, Principal,
};
use orch_prompt_envelope::{MAX_UNATTENDED_LIFE_SECS, Unattended, read_key_pledge};

use super::App;
use crate::AppError;

type Boxed<'a, T, E> = Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

/// The store, object safe, so that the application does not carry the adapter's type. Every [`KeyPledges`] is one.
pub trait KeyPledgeStore: Send + Sync + 'static {
    /// See [`KeyPledges::put`].
    fn put<'a>(
        &'a self,
        owner: &'a UserId,
        pledge: &'a KeptKeyPledge,
        now: Timestamp,
    ) -> Boxed<'a, (), KeyPledgesError>;
    /// See [`KeyPledges::find`].
    fn find<'a>(
        &'a self,
        owner: &'a UserId,
        key: &'a EdgeKeyId,
    ) -> Boxed<'a, Option<KeptKeyPledge>, KeyPledgesError>;
    /// See [`KeyPledges::list`].
    fn list<'a>(&'a self, owner: &'a UserId) -> Boxed<'a, Vec<KeptKeyPledge>, KeyPledgesError>;
    /// See [`KeyPledges::remove`].
    fn remove<'a>(
        &'a self,
        owner: &'a UserId,
        key: &'a EdgeKeyId,
    ) -> Boxed<'a, bool, KeyPledgesError>;
    /// See [`KeyPledges::erase_person`].
    fn erase_person<'a>(&'a self, person: &'a UserId) -> Boxed<'a, u64, KeyPledgesError>;
}

impl<S: KeyPledges> KeyPledgeStore for S {
    fn put<'a>(
        &'a self,
        owner: &'a UserId,
        pledge: &'a KeptKeyPledge,
        now: Timestamp,
    ) -> Boxed<'a, (), KeyPledgesError> {
        Box::pin(KeyPledges::put(self, owner, pledge, now))
    }
    fn find<'a>(
        &'a self,
        owner: &'a UserId,
        key: &'a EdgeKeyId,
    ) -> Boxed<'a, Option<KeptKeyPledge>, KeyPledgesError> {
        Box::pin(KeyPledges::find(self, owner, key))
    }
    fn list<'a>(&'a self, owner: &'a UserId) -> Boxed<'a, Vec<KeptKeyPledge>, KeyPledgesError> {
        Box::pin(KeyPledges::list(self, owner))
    }
    fn remove<'a>(
        &'a self,
        owner: &'a UserId,
        key: &'a EdgeKeyId,
    ) -> Boxed<'a, bool, KeyPledgesError> {
        Box::pin(KeyPledges::remove(self, owner, key))
    }
    fn erase_person<'a>(&'a self, person: &'a UserId) -> Boxed<'a, u64, KeyPledgesError> {
        Box::pin(KeyPledges::erase_person(self, person))
    }
}

/// The payer, object safe. Every [`KeyPayer`] is one.
trait Payer: Send + Sync + 'static {
    fn keep<'a>(
        &'a self,
        key: &'a EdgeKeyId,
        subject: &'a str,
        statement: &'a str,
    ) -> Boxed<'a, (), KeyPayerError>;
    fn check<'a>(&'a self, key: &'a EdgeKeyId, statement: &'a str) -> Boxed<'a, (), KeyPayerError>;
}

impl<P: KeyPayer> Payer for P {
    fn keep<'a>(
        &'a self,
        key: &'a EdgeKeyId,
        subject: &'a str,
        statement: &'a str,
    ) -> Boxed<'a, (), KeyPayerError> {
        Box::pin(KeyPayer::keep(self, key, subject, statement))
    }
    fn check<'a>(&'a self, key: &'a EdgeKeyId, statement: &'a str) -> Boxed<'a, (), KeyPayerError> {
        Box::pin(KeyPayer::check(self, key, statement))
    }
}

/// Where the statements are kept, and who counts. `None` in [`AppConfig`](crate::AppConfig) (the default): no key writes.
#[derive(Clone)]
pub struct KeyPledgeSettings {
    pub(super) store: Arc<dyn KeyPledgeStore>,
    payer: Arc<dyn Payer>,
    pub(super) schedules: bool,
    pub(super) github_events: bool,
    pub(super) tasks: bool,
}

impl KeyPledgeSettings {
    /// Statements kept in `store`, counted by `payer`.
    pub fn new(store: impl KeyPledges, payer: impl KeyPayer) -> Self {
        KeyPledgeSettings {
            store: Arc::new(store),
            payer: Arc::new(payer),
            schedules: false,
            github_events: false,
            tasks: false,
        }
    }

    /// Whether a schedule needs a signed limit of its own, which pays for what it starts (ADR 0145). Off by default.
    #[must_use]
    pub fn with_schedules(mut self, on: bool) -> Self {
        self.schedules = on;
        self
    }

    /// Whether what the events of a person's GitHub App start is paid by a signed limit for that App (ADR 0145). Off by
    /// default.
    #[must_use]
    pub fn with_github_events(mut self, on: bool) -> Self {
        self.github_events = on;
        self
    }

    /// Whether people make tasks (ADR 0151), each with a signed limit of its own. Off by default. An older build cannot read
    /// a task, so every replica runs one that can before this is on.
    #[must_use]
    pub fn with_tasks(mut self, on: bool) -> Self {
        self.tasks = on;
        self
    }

    /// Whether whoever counts still takes `statement` for `key`. Only a clear no is one: when it does not say, the run starts,
    /// and its first call meets the same check.
    pub(super) async fn is_taken(&self, key: &EdgeKeyId, statement: &str) -> bool {
        !matches!(
            self.payer.check(key, statement).await,
            Err(KeyPayerError::Refused)
        )
    }

    /// Whether `key` may be signed for here, until `pledge` says: any API key, and what starts work unattended where that
    /// is switched on, for so long and no longer.
    fn check_unattended(&self, pledge: &KeptKeyPledge) -> Result<(), KeyPledgeRefusal> {
        let on = match Unattended::of_key(pledge.key.as_str()) {
            None => return Ok(()),
            Some(Unattended::Schedule) => self.schedules,
            Some(Unattended::Github) => self.github_events,
            Some(Unattended::Task) => self.tasks,
        };
        if !on {
            return Err(KeyPledgeRefusal::Off);
        }
        let life = pledge.ends_at.as_second() - pledge.signed_at.as_second();
        if u64::try_from(life).map_or(true, |life| life > MAX_UNATTENDED_LIFE_SECS) {
            tracing::info!("a limit for unattended work was refused: it holds for too long");
            return Err(KeyPledgeRefusal::BadStatement);
        }
        Ok(())
    }
}

impl fmt::Debug for KeyPledgeSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyPledgeSettings")
    }
}

/// What the store refused, for the person. What failed is logged here: the refusal says only that it did.
pub(super) fn store_refusal(error: KeyPledgesError) -> AppError {
    match error {
        KeyPledgesError::Stale => KeyPledgeRefusal::StaleRevision,
        KeyPledgesError::TooMany => KeyPledgeRefusal::TooMany,
        other => {
            tracing::warn!(error = %orch_core::report(&other), "the pledges of API keys cannot be read or written");
            KeyPledgeRefusal::Unavailable
        }
    }
    .into()
}

fn payer_refusal(error: KeyPayerError) -> KeyPledgeRefusal {
    match error.class() {
        ErrorClass::Invalid => KeyPledgeRefusal::BadStatement,
        ErrorClass::Conflict => KeyPledgeRefusal::StaleRevision,
        _ => KeyPledgeRefusal::Unavailable,
    }
}

fn moment(second: u64) -> Result<Timestamp, KeyPledgeRefusal> {
    i64::try_from(second)
        .ok()
        .and_then(|second| Timestamp::from_second(second).ok())
        .ok_or(KeyPledgeRefusal::BadStatement)
}

/// Reads `statement` as what `who` signed for `key`, on the device the request came from.
fn pledge_of(
    who: &Principal,
    key: EdgeKeyId,
    statement: &str,
    now: Timestamp,
) -> Result<KeptKeyPledge, KeyPledgeRefusal> {
    let second = u64::try_from(now.as_second()).unwrap_or_default();
    let read = read_key_pledge(statement, second).map_err(|error| {
        tracing::info!(reason = %error, "the pledge of an API key was refused");
        KeyPledgeRefusal::BadStatement
    })?;
    // The device of the request, which the edge checked: the payer learns the statement while that device's certificate
    // holds, and a statement carried off to another device is nobody's.
    let device = who.edge_client.as_ref().and_then(|c| c.device.as_ref());
    let theirs = read.key == key.as_str()
        && Some(read.person.as_str()) == who.subject.as_deref()
        && Some(read.device.as_str()) == device.map(orch_core::DeviceId::as_str);
    if !theirs {
        tracing::info!(
            reason = "another key, person or device",
            "the pledge of an API key was refused"
        );
        return Err(KeyPledgeRefusal::BadStatement);
    }
    Ok(KeptKeyPledge {
        key,
        statement: statement.to_owned(),
        device: read.device,
        revision: read.revision,
        monthly_limit: read.monthly_limit,
        currency: read.currency,
        ends_at: moment(read.end)?,
        signed_at: moment(read.iat)?,
    })
}

impl<P: Ports> App<P> {
    fn key_pledges(&self) -> Result<&KeyPledgeSettings, AppError> {
        let settings = self.cfg.key_pledges.as_ref();
        settings.ok_or_else(|| KeyPledgeRefusal::Off.into())
    }

    /// The settings, for a person on a device of theirs: no key decides what a key may use.
    fn key_pledges_of(&self, who: &Principal) -> Result<&KeyPledgeSettings, AppError> {
        let settings = self.key_pledges()?;
        if self.access(who).is_api_key() {
            return Err(KeyPledgeRefusal::Forbidden.into());
        }
        Ok(settings)
    }

    /// Keeps what the caller signed for their key `key` (`putKeyPledge`).
    ///
    /// The payer comes first: it alone checks the signature, and a statement it never saw would be refused at the key's
    /// first message. When it cannot be reached nothing is kept, and the same statement may be sent again.
    ///
    /// # Errors
    /// [`KeyPledgeRefusal`], and a blocked person's refusal.
    pub async fn put_key_pledge(
        &self,
        who: &Principal,
        key: &str,
        statement: &str,
    ) -> Result<KeptKeyPledge, AppError> {
        let settings = self.key_pledges_of(who)?;
        self.check_block(&self.access(who), who).await?;
        let key = EdgeKeyId::parse(key).map_err(|_| KeyPledgeRefusal::BadStatement)?;
        let now = self.ports().clock().now();
        let pledge = pledge_of(who, key, statement, now)?;
        settings.check_unattended(&pledge)?;
        let subject = who.subject.as_deref().unwrap_or_default();
        settings
            .payer
            .keep(&pledge.key, subject, statement)
            .await
            .map_err(payer_refusal)?;
        settings
            .store
            .put(&who.user, &pledge, now)
            .await
            .map_err(store_refusal)?;
        Ok(pledge)
    }

    /// What the caller signed for their keys, those that ended included (`listKeyPledges`).
    ///
    /// # Errors
    /// [`KeyPledgeRefusal`].
    pub async fn list_key_pledges(&self, who: &Principal) -> Result<Vec<KeptKeyPledge>, AppError> {
        let settings = self.key_pledges_of(who)?;
        settings.store.list(&who.user).await.map_err(store_refusal)
    }

    /// The statement that goes with a message the caller's key writes.
    ///
    /// Whether the key, its person or the device that signed still stand is the edge's and the payer's to say at each call:
    /// here only a statement that has ended is none.
    ///
    /// # Errors
    /// [`KeyPledgeRefusal::Missing`] when none holds, and [`KeyPledgeRefusal::Off`] for a caller that is no key of the edge.
    pub async fn key_statement(&self, who: &Principal) -> Result<String, AppError> {
        let settings = self.key_pledges()?;
        let key = who.edge_key.as_ref().ok_or(KeyPledgeRefusal::Off)?;
        let kept = settings.store.find(&who.user, &key.id).await;
        let now = self.ports().clock().now();
        Ok(kept
            .map_err(store_refusal)?
            .filter(|pledge| pledge.ends_at > now)
            .ok_or(KeyPledgeRefusal::Missing)?
            .statement)
    }

    /// Deletes what a person signed for their keys, also while the section is absent.
    pub(super) async fn erase_key_pledges_of(&self, person: &UserId) -> Result<u64, AppError> {
        let kept = self.cfg.erase_stores.as_ref().map(|s| &s.key_pledges);
        let Some(store) = kept.or_else(|| self.cfg.key_pledges.as_ref().map(|s| &s.store)) else {
            return Ok(0);
        };
        store.erase_person(person).await.map_err(store_refusal)
    }
}
