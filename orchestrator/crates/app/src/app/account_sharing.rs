//! What an account of several members allows of links to its chats (ADR 0152): the second of the three layers.
//!
//! What a link is served at is the narrowest of what the deployment allows (`sharing.mode`), what the account allows, and
//! what its writer chose. An account nobody set allows its members alone. A person's own thread has no second layer.
//!
//! **A read that fails never widens anything**: a link is refused, and a list says that the link is paused.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use orch_core::{AccountMember, Classify, ErrorClass, ThreadRecord, UserId, Visibility};
use orch_ports::{AccountSharing, AccountSharingError, Ports};

use super::App;
use crate::sharing::SharingMode;
use crate::{AppError, Permission, Requester};

/// What the members of an account that nobody set may share as: with each other.
const UNSET: SharingMode = SharingMode::Members;

type Boxed<'a, T> = Pin<Box<dyn Future<Output = Result<T, AccountSharingError>> + Send + 'a>>;

/// The store of the accounts' settings, object safe, so that the application does not carry the adapter's type. Every
/// [`AccountSharing`] is one.
pub trait AccountSharingStore: Send + Sync + 'static {
    /// See [`AccountSharing::widest`].
    fn widest<'a>(&'a self, account: &'a str) -> Boxed<'a, Option<Visibility>>;
    /// See [`AccountSharing::set_widest`].
    fn set_widest<'a>(&'a self, account: &'a str, widest: Visibility) -> Boxed<'a, ()>;
}

impl<S: AccountSharing> AccountSharingStore for S {
    fn widest<'a>(&'a self, account: &'a str) -> Boxed<'a, Option<Visibility>> {
        Box::pin(AccountSharing::widest(self, account))
    }
    fn set_widest<'a>(&'a self, account: &'a str, widest: Visibility) -> Boxed<'a, ()> {
        Box::pin(AccountSharing::set_widest(self, account, widest))
    }
}

/// Where the settings of accounts are kept.
#[derive(Clone)]
pub struct AccountSharingSettings {
    store: Arc<dyn AccountSharingStore>,
}

impl AccountSharingSettings {
    /// Settings kept in `store`.
    pub fn new(store: impl AccountSharing) -> Self {
        AccountSharingSettings {
            store: Arc::new(store),
        }
    }
}

impl fmt::Debug for AccountSharingSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountSharingSettings")
            .finish_non_exhaustive()
    }
}

/// Why a request about the links of an account is refused. None names an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AccountSharingRefusal {
    /// The account's managers turned sharing off: 403 `sharing_off_in_account`.
    #[error("the managers of this account turned sharing off")]
    Off,
    /// Only its owner and its admins change the setting: 403 `account_managers_only`.
    #[error("only the owner and the admins of the account may do this")]
    ManagersOnly,
    /// The person acts for themselves, or the thread is their own: 409 `sharing_not_of_account`.
    #[error("this is for an account of several members")]
    NotOfAccount,
    /// The store of the settings cannot answer: 503 `account_sharing_unavailable`.
    #[error("what the account allows cannot be read now")]
    Unavailable,
}

impl Classify for AccountSharingRefusal {
    fn class(&self) -> ErrorClass {
        match self {
            AccountSharingRefusal::Off | AccountSharingRefusal::ManagersOnly => {
                ErrorClass::Forbidden
            }
            AccountSharingRefusal::NotOfAccount => ErrorClass::Rejected,
            AccountSharingRefusal::Unavailable => ErrorClass::Transient,
        }
    }
}

/// The setting of an account as one of its members reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountSharingView {
    /// What the account allows at most, whatever the deployment does.
    pub widest: Visibility,
    /// What the deployment allows at most: the account's setting is never above it.
    pub installation: Visibility,
    /// Whether the person who asked may change it.
    pub can_change: bool,
}

/// What some threads may be served at most, read once for all of them ([`App::sharing_caps`]).
#[derive(Debug, Clone, Default)]
pub struct SharingCaps {
    installation: SharingMode,
    accounts: BTreeMap<String, SharingMode>,
}

impl SharingCaps {
    /// The cap on a thread of `owner`. An account that was not read has none: nothing is served.
    pub fn of(&self, owner: &UserId) -> SharingMode {
        if !AccountMember::is_key(owner) {
            return self.installation;
        }
        AccountMember::account_of(owner)
            .and_then(|account| self.accounts.get(account))
            .copied()
            .unwrap_or_default()
    }
}

impl<P: Ports> App<P> {
    /// What the deployment and `account` allow together.
    async fn account_cap(&self, account: &str) -> Result<SharingMode, AppError> {
        let installation = self.cfg.sharing.mode();
        if installation == SharingMode::Disabled {
            return Ok(installation);
        }
        Ok(self.account_setting(account).await?.min(installation))
    }

    async fn account_setting(&self, account: &str) -> Result<SharingMode, AppError> {
        let Some(settings) = &self.cfg.account_sharing else {
            return Ok(UNSET);
        };
        let kept = settings.store.widest(account).await.map_err(unavailable)?;
        Ok(kept.map_or(UNSET, SharingMode::of))
    }

    /// The cap on a thread of `owner`: the deployment's for a person's own, and for one of an account the narrower of
    /// the deployment's and the account's.
    ///
    /// # Errors
    /// [`AccountSharingRefusal::Unavailable`].
    pub(super) async fn sharing_cap(&self, owner: &UserId) -> Result<SharingMode, AppError> {
        if !AccountMember::is_key(owner) {
            return Ok(self.cfg.sharing.mode());
        }
        match AccountMember::account_of(owner) {
            Some(account) => self.account_cap(account).await,
            None => Ok(SharingMode::Disabled),
        }
    }

    /// The caps of `threads`, to say what each is served at ([`App::share_view`]). Each account of a shared thread is read
    /// once, and nothing is read for a list with none. A read that fails is a cap of `disabled`: a list never fails for it.
    pub async fn sharing_caps(
        &self,
        threads: impl IntoIterator<Item = &ThreadRecord>,
    ) -> SharingCaps {
        let mut caps = SharingCaps {
            installation: self.cfg.sharing.mode(),
            accounts: BTreeMap::new(),
        };
        let accounts: std::collections::BTreeSet<&str> = threads
            .into_iter()
            .filter(|thread| thread.share.is_some())
            .filter_map(|thread| AccountMember::account_of(&thread.owner))
            .collect();
        for account in accounts {
            let cap = self.account_cap(account).await.unwrap_or_default();
            caps.accounts.insert(account.to_owned(), cap);
        }
        caps
    }

    /// The setting of the account `who` acts for (`getAccountSharing`): any of its members reads it.
    ///
    /// # Errors
    /// [`AccountSharingRefusal::NotOfAccount`] for who acts for themselves, [`AccountSharingRefusal::Unavailable`].
    pub async fn account_sharing(
        &self,
        who: &impl Requester,
    ) -> Result<AccountSharingView, AppError> {
        let account =
            AccountMember::account_of(who.user()).ok_or(AccountSharingRefusal::NotOfAccount)?;
        Ok(AccountSharingView {
            widest: self.account_setting(account).await?.cap(),
            installation: self.cfg.sharing.mode().cap(),
            can_change: who.manages_account() && self.cfg.account_sharing.is_some(),
        })
    }

    /// Sets what the account `who` acts for allows at most (`setAccountSharing`). A link wider than that is served at the
    /// new level from its next read on, and a page open on it ends within [`SharingSettings::recheck`]; widening it again
    /// brings the links back.
    ///
    /// # Errors
    /// [`AccountSharingRefusal::NotOfAccount`]; [`AccountSharingRefusal::ManagersOnly`] for who is not the account's owner
    /// or one of its admins; [`AppError::SharingDisabled`] and [`AppError::OverCap`] for more than the deployment allows;
    /// [`AccountSharingRefusal::Unavailable`].
    ///
    /// [`SharingSettings::recheck`]: crate::SharingSettings::recheck
    pub async fn set_account_sharing(
        &self,
        who: &impl Requester,
        widest: Visibility,
    ) -> Result<AccountSharingView, AppError> {
        let account =
            AccountMember::account_of(who.user()).ok_or(AccountSharingRefusal::NotOfAccount)?;
        if !who.manages_account() {
            return Err(AccountSharingRefusal::ManagersOnly.into());
        }
        let installation = self.cfg.sharing.mode();
        if widest > installation.cap() {
            return Err(match installation {
                SharingMode::Disabled => AppError::SharingDisabled,
                cap => AppError::OverCap { cap },
            });
        }
        let settings = self
            .cfg
            .account_sharing
            .as_ref()
            .ok_or(AccountSharingRefusal::Unavailable)?;
        settings
            .store
            .set_widest(account, widest)
            .await
            .map_err(unavailable)?;
        self.account_sharing(who).await
    }

    /// The cap `GET /api/me` tells `who`: the one on their own threads, when their roles hold `thread.share`,
    /// else `disabled`. A hint for the client, never a check: a cap that cannot be read is `disabled` too.
    pub async fn sharing_mode_for(&self, who: &impl Requester) -> SharingMode {
        if self.access(who).has(Permission::ThreadShare) {
            self.sharing_cap(who.user()).await.unwrap_or_default()
        } else {
            SharingMode::Disabled
        }
    }
}

fn unavailable(err: AccountSharingError) -> AppError {
    tracing::warn!(error = %orch_core::report(&err), "what an account allows of links could not be read or kept");
    AccountSharingRefusal::Unavailable.into()
}
