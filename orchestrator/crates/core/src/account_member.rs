//! A person in an account of several members: whose key their chats there are kept under (ADR 0147). Pure.
//!
//! What a person does for such an account is kept apart from everything of their own: chats, files, notes and
//! schedules have an owner, and here the owner is a key made of the account and the person. So a list of one's own
//! chats never shows those of an account, and no other member finds them either.

use crate::UserId;

const PREFIX: &str = "account:";
/// The longest account id, in bytes: what the binding of a prompt may name (ADR-AG-0014).
const MAX_ACCOUNT: usize = 64;
/// The longest key: what an [`AccountId`](crate::AccountId) holds, for what runs for a key is metered under it.
const MAX_KEY: usize = 128;

/// One person in one account.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccountMember {
    account: String,
    person: UserId,
}

impl AccountMember {
    /// `person` in `account`. `None` when the account is not 1 to 64 of `a-z`, `0-9`, `_` and `-` (a key is lower-case,
    /// so an id that is not could name two accounts), when the person's own id is a key, or when both are too long.
    pub fn new(account: &str, person: &UserId) -> Option<Self> {
        let fits = (1..=MAX_ACCOUNT).contains(&account.len())
            && account
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
        let of_a_person = !person.as_str().is_empty()
            && !Self::is_key(person)
            && !crate::ProjectThreads::is_key(person);
        let short = PREFIX.len() + account.len() + 1 + person.as_str().len() <= MAX_KEY;
        (fits && of_a_person && short).then(|| AccountMember {
            account: account.to_owned(),
            person: person.clone(),
        })
    }

    /// Whether `owner` is a key of a member, a malformed one included: nobody signs in under one.
    pub fn is_key(owner: &UserId) -> bool {
        owner.as_str().starts_with(PREFIX)
    }

    /// The member `owner` names; `None` for a person's own key, and for a key that is not whole.
    pub fn parse(owner: &UserId) -> Option<Self> {
        let (account, person) = owner.as_str().strip_prefix(PREFIX)?.split_once(':')?;
        Self::new(account, &UserId::new(person))
    }

    /// The key what this member owns in the account is kept under.
    pub fn owner(&self) -> UserId {
        UserId::new(&format!(
            "{PREFIX}{}:{}",
            self.account,
            self.person.as_str()
        ))
    }

    /// The account.
    pub fn account(&self) -> &str {
        &self.account
    }

    /// The person.
    pub fn person(&self) -> &UserId {
        &self.person
    }

    /// The account that pays for what `owner` starts; `None` when it is the person's own, or no key that is whole.
    pub fn account_of(owner: &UserId) -> Option<&str> {
        Self::parse(owner)?;
        let (account, _) = owner.as_str().strip_prefix(PREFIX)?.split_once(':')?;
        Some(account)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_key_names_the_account_and_the_person_and_reads_back() {
        let person = UserId::new("4f2a-sub");
        let member = AccountMember::new("0b9e-team", &person).unwrap();
        let owner = member.owner();
        assert_eq!(owner.as_str(), "account:0b9e-team:4f2a-sub");
        assert!(AccountMember::is_key(&owner));
        assert_eq!(AccountMember::parse(&owner), Some(member));
        assert_eq!(AccountMember::account_of(&owner), Some("0b9e-team"));
        assert!(
            crate::AccountId::parse(owner.as_str()).is_ok(),
            "what a member starts is metered"
        );
    }

    #[test]
    fn two_people_or_two_accounts_never_share_a_key() {
        let key = |account, person: &str| {
            AccountMember::new(account, &UserId::new(person))
                .unwrap()
                .owner()
        };
        assert_ne!(key("a", "p"), key("a", "q"));
        assert_ne!(key("a", "p"), key("b", "p"));
        // a person's id may hold a colon and still says nothing about the account
        assert_eq!(AccountMember::account_of(&key("a", "b:c")), Some("a"));
    }

    #[test]
    fn what_is_no_whole_key_names_nobody() {
        let person = UserId::new("p");
        for account in ["", "A", "a:b", "a b", "ä", &"a".repeat(65)] {
            assert!(AccountMember::new(account, &person).is_none(), "{account}");
        }
        for person in ["", "account:a:p", "project:x", &"p".repeat(120)] {
            assert!(AccountMember::new("a", &UserId::new(person)).is_none());
        }
        for owner in ["p", "account:", "account:a", "account:a:", "account::p"] {
            let owner = UserId::new(owner);
            assert!(AccountMember::parse(&owner).is_none(), "{owner}");
            assert!(AccountMember::account_of(&owner).is_none());
        }
        assert!(AccountMember::is_key(&UserId::new("Account:anything")));
        assert!(!AccountMember::is_key(&person));
    }
}
