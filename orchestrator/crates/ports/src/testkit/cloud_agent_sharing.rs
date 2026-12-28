//! `CloudAgentSharing` conformance cases (ADR 0131, amendment 13): invitations to a person's cloud agent
//! and the members they make. Each case takes a fresh, empty store that keeps the agents too;
//! [`cloud_agent_sharing_conformance!`](crate::cloud_agent_sharing_conformance) runs them all.

use std::collections::BTreeSet;

use orch_core::{AccountMember, CloudAgentId, UserId};
use uuid::Uuid;

use super::cloud_agent_store::{at, form, id, person};
use crate::{
    CloudAgentInvitationId, CloudAgentSharing, CloudAgentStore, InviteOutcome, KeyDigest,
    NewCloudAgentInvitation,
};

/// The digest `n`.
pub fn digest(n: u8) -> KeyDigest {
    KeyDigest::from_hex(&format!("{n:064x}")).unwrap()
}

/// The invitation `n`, made at second `n` and good until second 100.
pub fn invitation(n: u8) -> NewCloudAgentInvitation {
    NewCloudAgentInvitation {
        id: CloudAgentInvitationId(Uuid::from_u128(u128::from(n))),
        label: format!("Person {n}"),
        digest: digest(n),
        created_at: at(i64::from(n)),
        expires_at: at(100),
    }
}

/// The agent of person 1, kept in `s`.
async fn agent_of_one<S: CloudAgentStore>(s: &S) -> CloudAgentId {
    let agent = id(1, "aaaaaa");
    s.insert(&person(1), &agent, &form("One"), at(0))
        .await
        .unwrap();
    agent
}

async fn keep<S: CloudAgentSharing>(s: &S, agent: &CloudAgentId, n: u8) {
    let kept = s
        .invite(&person(1), agent, &invitation(n), 50)
        .await
        .unwrap();
    assert_eq!(kept, InviteOutcome::Kept);
}

fn only(who: UserId) -> BTreeSet<UserId> {
    BTreeSet::from([who])
}

/// An accepted invitation makes one member, and the agent is among those shared with them alone.
pub async fn an_accepted_invitation_makes_a_member<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_one(&s).await;
    keep(&s, &agent, 1).await;
    assert!(s.members(&agent).await.unwrap().people.is_empty());
    let got = s
        .accept_invitation(&digest(1), &person(2), at(10))
        .await
        .unwrap();
    assert_eq!(got, Some(agent.clone()));
    assert_eq!(s.members(&agent).await.unwrap().people, only(person(2)));
    let shared = s.shared_with(&person(2)).await.unwrap();
    assert_eq!(shared, [(agent.clone(), form("One"))]);
    for other in [person(1), person(3)] {
        assert!(s.shared_with(&other).await.unwrap().is_empty());
    }
    let listed = s.invitations(&person(1), &agent).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].label, "Person 1");
    assert_eq!(listed[0].accepted_at, Some(at(10)));
}

/// An invitation is good for one person: another gets nothing, and the one who took it may ask again.
pub async fn an_invitation_is_good_for_one_person<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_one(&s).await;
    keep(&s, &agent, 1).await;
    for n in [2, 3, 2] {
        let got = s
            .accept_invitation(&digest(1), &person(n), at(10))
            .await
            .unwrap();
        assert_eq!(got.is_some(), n == 2, "person {n}");
    }
    assert_eq!(s.members(&agent).await.unwrap().people, only(person(2)));
}

/// A digest nobody has, an expired invitation and the creator's own are one answer, and make no member.
pub async fn what_cannot_be_accepted_is_one_answer<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_one(&s).await;
    keep(&s, &agent, 1).await;
    for (n, who, when) in [(9, 2, 10), (1, 2, 100), (1, 1, 10)] {
        let got = s
            .accept_invitation(&digest(n), &person(who), at(when))
            .await
            .unwrap();
        assert_eq!(got, None, "digest {n}, person {who}, second {when}");
    }
    assert!(s.members(&agent).await.unwrap().people.is_empty());
}

/// A member who accepts a second invitation leaves it open for somebody else.
pub async fn a_member_does_not_spend_another_invitation<S: CloudAgentStore + CloudAgentSharing>(
    s: S,
) {
    let agent = agent_of_one(&s).await;
    keep(&s, &agent, 1).await;
    keep(&s, &agent, 2).await;
    for n in [1, 2] {
        let got = s
            .accept_invitation(&digest(n), &person(2), at(10))
            .await
            .unwrap();
        assert_eq!(got, Some(agent.clone()));
    }
    let got = s
        .accept_invitation(&digest(2), &person(3), at(11))
        .await
        .unwrap();
    assert_eq!(got, Some(agent.clone()));
    assert_eq!(
        s.members(&agent).await.unwrap().people,
        BTreeSet::from([person(2), person(3)])
    );
}

/// A revoked invitation ends the membership and cannot be accepted again; the others stand. Only the
/// creator revokes, and only for the agent the invitation is to.
pub async fn a_revoked_member_is_out<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_one(&s).await;
    let second = id(1, "bbbbbb");
    s.insert(&person(1), &second, &form("Two"), at(0))
        .await
        .unwrap();
    for (n, who) in [(1, 2), (2, 3)] {
        keep(&s, &agent, n).await;
        s.accept_invitation(&digest(n), &person(who), at(10))
            .await
            .unwrap()
            .unwrap();
    }
    let first = invitation(1).id;
    assert!(
        !s.revoke_invitation(&person(2), &agent, first)
            .await
            .unwrap()
    );
    assert!(
        !s.revoke_invitation(&person(1), &second, first)
            .await
            .unwrap()
    );
    assert_eq!(s.members(&agent).await.unwrap().people.len(), 2);
    assert!(
        s.revoke_invitation(&person(1), &agent, first)
            .await
            .unwrap()
    );
    assert!(
        !s.revoke_invitation(&person(1), &agent, first)
            .await
            .unwrap()
    );
    assert_eq!(s.members(&agent).await.unwrap().people, only(person(3)));
    assert!(s.shared_with(&person(2)).await.unwrap().is_empty());
    let again = s
        .accept_invitation(&digest(1), &person(2), at(11))
        .await
        .unwrap();
    assert_eq!(again, None);
}

/// Another person's agent takes no invitation and shows none.
pub async fn only_the_creator_invites_and_lists<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_one(&s).await;
    keep(&s, &agent, 1).await;
    let refused = s
        .invite(&person(2), &agent, &invitation(2), 50)
        .await
        .unwrap();
    assert_eq!(refused, InviteOutcome::NoAgent);
    let absent = s
        .invite(&person(1), &id(1, "zzzzzz"), &invitation(2), 50)
        .await
        .unwrap();
    assert_eq!(absent, InviteOutcome::NoAgent);
    assert!(s.invitations(&person(2), &agent).await.unwrap().is_empty());
    assert_eq!(s.invitations(&person(1), &agent).await.unwrap().len(), 1);
}

/// Open and accepted invitations count towards the most an agent has; an expired one nobody took does not.
pub async fn an_agent_has_so_many_invitations<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_one(&s).await;
    keep(&s, &agent, 1).await;
    keep(&s, &agent, 2).await;
    s.accept_invitation(&digest(1), &person(2), at(10))
        .await
        .unwrap()
        .unwrap();
    let full = s
        .invite(&person(1), &agent, &invitation(3), 2)
        .await
        .unwrap();
    assert_eq!(full, InviteOutcome::Full);
    let later = NewCloudAgentInvitation {
        created_at: at(200),
        expires_at: at(300),
        ..invitation(3)
    };
    // The second one is expired by now, and the member of the first stays.
    let kept = s.invite(&person(1), &agent, &later, 2).await.unwrap();
    assert_eq!(kept, InviteOutcome::Kept);
    let listed = s.invitations(&person(1), &agent).await.unwrap();
    let ids: Vec<_> = listed.iter().map(|i| i.id).collect();
    assert_eq!(ids, [invitation(1).id, invitation(3).id]);
    assert_eq!(s.members(&agent).await.unwrap().people, only(person(2)));
}

/// Deleting the agent takes its invitations and its members with it.
pub async fn a_deleted_agent_has_no_members<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_one(&s).await;
    keep(&s, &agent, 1).await;
    keep(&s, &agent, 2).await;
    s.accept_invitation(&digest(1), &person(2), at(10))
        .await
        .unwrap()
        .unwrap();
    assert!(s.delete(&person(1), &agent).await.unwrap());
    assert!(s.members(&agent).await.unwrap().people.is_empty());
    assert!(s.shared_with(&person(2)).await.unwrap().is_empty());
    let late = s
        .accept_invitation(&digest(2), &person(3), at(11))
        .await
        .unwrap();
    assert_eq!(late, None);
}

/// An erase of a person ends their memberships and nobody else's.
pub async fn an_erase_ends_the_memberships_of_one_person<S: CloudAgentStore + CloudAgentSharing>(
    s: S,
) {
    let agent = agent_of_one(&s).await;
    for (n, who) in [(1, 2), (2, 3)] {
        keep(&s, &agent, n).await;
        s.accept_invitation(&digest(n), &person(who), at(10))
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(s.forget_member(&person(2)).await.unwrap(), 1);
    assert_eq!(s.forget_member(&person(2)).await.unwrap(), 0);
    assert_eq!(s.members(&agent).await.unwrap().people, only(person(3)));
    // What the person took is spent: it opens for nobody.
    let again = s
        .accept_invitation(&digest(1), &person(4), at(11))
        .await
        .unwrap();
    assert_eq!(again, None);
}

/// The member `n` of the account `account`.
fn member(account: &str, n: u8) -> UserId {
    AccountMember::new(account, &person(n)).unwrap().owner()
}

/// The agent of the member 1 of `org-1`, kept in `s`.
async fn agent_of_an_account<S: CloudAgentStore>(s: &S) -> CloudAgentId {
    let agent = id(1, "aaaaaa");
    s.insert(&member("org-1", 1), &agent, &form("One"), at(0))
        .await
        .unwrap();
    agent
}

/// The members its maker chose use an agent, and they alone; choosing again replaces them.
pub async fn the_chosen_members_use_an_agent<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_an_account(&s).await;
    let ana = member("org-1", 1);
    for chosen in [vec![2, 3], vec![3, 4], vec![]] {
        let people: BTreeSet<UserId> = chosen.iter().map(|n| member("org-1", *n)).collect();
        assert!(s.share(&ana, &agent, false, &people).await.unwrap());
        let members = s.members(&agent).await.unwrap();
        assert_eq!((members.people, members.account), (people, None));
        for n in 2..=4 {
            let shared = s.shared_with(&member("org-1", n)).await.unwrap();
            assert_eq!(shared.len(), usize::from(chosen.contains(&n)), "{n}");
        }
        assert!(s.shared_with(&person(3)).await.unwrap().is_empty());
    }
}

/// An agent that everyone of the account uses is open to who joins later, to nobody of another account, and is no shared one
/// for its maker.
pub async fn everyone_of_the_account_uses_an_agent<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_an_account(&s).await;
    let ana = member("org-1", 1);
    let nobody = BTreeSet::new();
    assert!(s.share(&ana, &agent, true, &nobody).await.unwrap());
    let members = s.members(&agent).await.unwrap();
    assert_eq!(members.account.as_deref(), Some("org-1"));
    assert!(members.lets_in(&member("org-1", 9)));
    let shared = s.shared_with(&member("org-1", 9)).await.unwrap();
    assert_eq!(shared, [(agent.clone(), form("One"))]);
    // `_` is a letter of an account's id, and no wildcard
    for other in [
        ana.clone(),
        member("org-2", 2),
        member("org_1", 2),
        person(2),
    ] {
        assert!(s.shared_with(&other).await.unwrap().is_empty(), "{other}");
    }
    assert!(!members.lets_in(&member("org-2", 2)) && !members.lets_in(&person(2)));
    assert!(s.share(&ana, &agent, false, &nobody).await.unwrap());
    assert!(s.members(&agent).await.unwrap().is_empty());
}

/// Only its maker opens an agent, and one of a person is open to no account.
pub async fn only_the_maker_opens_an_agent<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_an_account(&s).await;
    let ben = member("org-1", 2);
    let people = only(ben.clone());
    assert!(!s.share(&ben, &agent, true, &people).await.unwrap());
    assert!(s.members(&agent).await.unwrap().is_empty());
    let own = id(3, "bbbbbb");
    s.insert(&person(3), &own, &form("Two"), at(0))
        .await
        .unwrap();
    assert!(
        s.share(&person(3), &own, true, &BTreeSet::new())
            .await
            .unwrap()
    );
    assert_eq!(s.members(&own).await.unwrap().account, None);
    assert!(s.shared_with(&person(4)).await.unwrap().is_empty());
}

/// Who is erased is chosen no more, and a deleted agent is open to nobody.
pub async fn what_is_erased_is_open_to_nobody<S: CloudAgentStore + CloudAgentSharing>(s: S) {
    let agent = agent_of_an_account(&s).await;
    let (ana, ben, cleo) = (member("org-1", 1), member("org-1", 2), member("org-1", 3));
    let both = BTreeSet::from([ben.clone(), cleo.clone()]);
    assert!(s.share(&ana, &agent, false, &both).await.unwrap());
    assert_eq!(s.forget_member(&ben).await.unwrap(), 1);
    assert_eq!(s.members(&agent).await.unwrap().people, only(cleo.clone()));
    assert!(s.delete(&ana, &agent).await.unwrap());
    assert!(s.members(&agent).await.unwrap().is_empty());
    assert!(s.shared_with(&cleo).await.unwrap().is_empty());
}
