//! A project of an account of several members (ADR 0149): the account pays for it, and whoever made it says which of the
//! account's members open it. It has no invitation codes, no pledge and no offer.
//!
//! Whether somebody still belongs to the account is not kept here: the edge checks it at every request, and whoever pays checks
//! it at every call. So a row of a person who left the account opens nothing.

use serde::{Deserialize, Serialize};

use super::{
    MAX_PROJECT_PERSON_NAME_CHARS, Project, ProjectPerson, ProjectPersonId, ProjectRefusal,
    ProjectRole, Result, Timestamp, line,
};
use crate::{AccountMember, UserId};

/// The most people of a project of an account.
pub const MAX_ACCOUNT_PROJECT_PEOPLE: usize = 100;

/// Which members of the account open a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectOpenTo {
    /// All of them, and who joins the account later.
    Everyone,
    /// The people of the project alone. With nobody chosen that is whoever made it.
    Chosen,
}

impl ProjectOpenTo {
    /// The word of the contract, and of a column.
    pub const fn as_str(self) -> &'static str {
        match self {
            ProjectOpenTo::Everyone => "everyone",
            ProjectOpenTo::Chosen => "chosen",
        }
    }

    /// The value `word` spells.
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Everyone, Self::Chosen]
            .into_iter()
            .find(|open| open.as_str() == word)
    }
}

/// The account a project belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectAccount {
    /// Its id.
    pub id: String,
    /// Who of it opens the project.
    pub open_to: ProjectOpenTo,
}

/// A member of the account who is let into a project.
#[derive(Clone, PartialEq, Eq)]
pub struct ChosenPerson {
    /// Who they are, by the identity provider.
    pub person: UserId,
    /// What the others call them.
    pub name: String,
    /// Their id in the project, if they never were in it.
    pub new_id: ProjectPersonId,
}

impl Project {
    /// Refuses what a project of an account does not have.
    pub(super) fn is_a_persons(&self) -> Result<()> {
        match self.account {
            Some(_) => Err(ProjectRefusal::OfAccount),
            None => Ok(()),
        }
    }

    /// Lets the members of the account in that `open_to` and `chosen` name, and nobody else. The owner and `by` stay in, and
    /// `chosen` counts for nothing when everyone is let in: each comes in with [`enter`](Self::enter).
    ///
    /// # Errors
    /// [`ProjectRefusal::NotFound`], [`ProjectRefusal::Forbidden`] for a member, and for a manager who leaves another manager
    /// out, [`ProjectRefusal::NotOfAccount`], [`ProjectRefusal::PeopleLimit`], and [`ProjectRefusal::Invalid`] for a name or an id that is none.
    pub fn share(
        &mut self,
        by: &UserId,
        open_to: ProjectOpenTo,
        chosen: Vec<ChosenPerson>,
        now: Timestamp,
    ) -> Result<()> {
        let me = self.allowed(by, ProjectRole::manages)?;
        let (me, my_role) = (me.id, me.role);
        let account = self.account.as_mut().ok_or(ProjectRefusal::NotOfAccount)?;
        account.open_to = open_to;
        let id = account.id.clone();
        self.updated_at = now;
        if open_to == ProjectOpenTo::Everyone {
            return Ok(());
        }
        let mut keys = Vec::with_capacity(chosen.len());
        for person in chosen {
            let member =
                AccountMember::new(&id, &person.person).ok_or(ProjectRefusal::Invalid("people"))?;
            let key = member.owner();
            self.let_in(&key, person.new_id, &person.name, now)?;
            keys.push(key);
        }
        let out: Vec<(ProjectPersonId, ProjectRole)> = self
            .present()
            .into_iter()
            .filter(|p| p.role != ProjectRole::Owner && p.id != me)
            .filter(|p| p.user.as_ref().is_none_or(|user| !keys.contains(user)))
            .map(|p| (p.id, p.role))
            .collect();
        for (person, role) in out {
            // the same rule as for `remove`: a manager takes no other manager out
            if !my_role.removes(role) {
                return Err(ProjectRefusal::Forbidden);
            }
            self.put_out(person, now)?;
        }
        if self.present().len() > MAX_ACCOUNT_PROJECT_PEOPLE {
            return Err(ProjectRefusal::PeopleLimit);
        }
        Ok(())
    }

    /// Lets `user` into a project that everyone of their account opens, under `name`. One who is in it gets that name.
    ///
    /// # Errors
    /// [`ProjectRefusal::NotFound`] for a project that is not open to them, [`ProjectRefusal::PeopleLimit`],
    /// [`ProjectRefusal::Invalid`].
    pub fn enter(
        &mut self,
        user: &UserId,
        new_id: ProjectPersonId,
        name: &str,
        now: Timestamp,
    ) -> Result<()> {
        if self.person_of(user).is_err() {
            let account = AccountMember::account_of(user);
            let open = self.account.as_ref().is_some_and(|mine| {
                mine.open_to == ProjectOpenTo::Everyone && Some(mine.id.as_str()) == account
            });
            if !open || self.closing {
                return Err(ProjectRefusal::NotFound);
            }
            if self.present().len() >= MAX_ACCOUNT_PROJECT_PEOPLE {
                return Err(ProjectRefusal::PeopleLimit);
            }
        }
        self.let_in(user, new_id, name, now)
    }

    /// `user` in the project under `name`: as they were when they are in it, and with their id when they come back.
    fn let_in(
        &mut self,
        user: &UserId,
        new_id: ProjectPersonId,
        name: &str,
        now: Timestamp,
    ) -> Result<()> {
        let name = line("name", name, MAX_PROJECT_PERSON_NAME_CHARS)?;
        let known = self
            .people
            .iter_mut()
            .find(|p| p.user.as_ref() == Some(user));
        match known {
            Some(person) => {
                person.name = name;
                if person.left_at.take().is_some() {
                    person.role = ProjectRole::Member;
                    person.joined_at = now;
                }
            }
            None => self.people.push(ProjectPerson {
                id: new_id,
                user: Some(user.clone()),
                name,
                role: ProjectRole::Member,
                joined_at: now,
                left_at: None,
                pledge: None,
            }),
        }
        Ok(())
    }

    /// Whether the project goes when `user` does: they own it, and nobody of an account is left to look after it.
    pub fn goes_with(&self, user: &UserId) -> bool {
        self.owned_by(user).is_ok() && self.next_owner(user).is_none()
    }

    /// Who looks after a project of an account once `user`, its owner, is gone: the manager who is in it longest, else the
    /// member.
    fn next_owner(&self, user: &UserId) -> Option<ProjectPersonId> {
        self.account.as_ref()?;
        let others = self.present();
        let mut others = others.iter().filter(|p| p.user.as_ref() != Some(user));
        let manager = others.clone().find(|p| p.role.manages());
        manager.or_else(|| others.next()).map(|p| p.id)
    }

    /// Takes `user` out, whose account is erased or who left the one the project belongs to. An owner hands it on first.
    ///
    /// # Errors
    /// [`ProjectRefusal::NotFound`], and [`ProjectRefusal::Forbidden`] for an owner with nobody to hand it on to.
    pub fn leave(&mut self, user: &UserId, now: Timestamp) -> Result<()> {
        self.hand_on(user);
        let me = self.person_of(user)?.id;
        self.remove(user, me, now)
    }

    /// Hands a project of an account on that `user` owned, so that they can go.
    pub(super) fn hand_on(&mut self, user: &UserId) {
        let (Ok(mine), Some(next)) = (self.owned_by(user), self.next_owner(user)) else {
            return;
        };
        for person in &mut self.people {
            if person.id == next {
                person.role = ProjectRole::Owner;
            } else if person.id == mine {
                person.role = ProjectRole::Member;
            }
        }
    }
}
