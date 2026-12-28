//! `CloudAgentSharing` over SQLite: the invitations to a person's cloud agent and the members they make
//! (ADR 0131, amendment 13), the SQLite form of `store-postgres/src/cloud_agent_sharing.rs`. The table is
//! `cloud_agent_invitations` (migration `0044`), whose rows go with the agent's. Whom an agent of an account is open to is in
//! `cloud_agents.for_everyone` and `cloud_agent_people` (migration `0052`, ADR 0150).
//!
//! Each write is one transaction of the store's one writer, so of many callers at once one takes an open
//! invitation.

use std::collections::BTreeSet;

use jiff::Timestamp;
use orch_core::{AccountMember, CloudAgentForm, CloudAgentId, UserId};
use orch_ports::{
    CloudAgentInvitation, CloudAgentInvitationId, CloudAgentMembers, CloudAgentSharing,
    CloudAgentStoreError, InviteOutcome, KeyDigest, NewCloudAgentInvitation, StoreError,
};
use rusqlite::{OptionalExtension, params};
use uuid::Uuid;

use crate::SqliteStore;
use crate::cloud_agents::port_err;
use crate::codec::{from_db, to_db};
use crate::error::store_err;
use crate::store::write;

fn undecodable() -> StoreError {
    StoreError::corrupt("a row of the cloud agent invitations does not decode")
}

impl CloudAgentSharing for SqliteStore {
    async fn invite(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
        invitation: &NewCloudAgentInvitation,
        max: usize,
    ) -> Result<InviteOutcome, CloudAgentStoreError> {
        let (owner, agent) = (owner.as_str().to_owned(), agent.as_str().to_owned());
        let invitation = invitation.clone();
        let max = i64::try_from(max).unwrap_or(i64::MAX);
        self.call(move |conn| {
            write(conn, |tx| {
                let owned: bool = tx
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM cloud_agents WHERE id = ?1 AND owner = ?2)",
                        params![agent, owner],
                        |r| r.get(0),
                    )
                    .map_err(store_err)?;
                if !owned {
                    return Ok(InviteOutcome::NoAgent);
                }
                let now = to_db(invitation.created_at)?;
                tx.execute(
                    "DELETE FROM cloud_agent_invitations \
                     WHERE agent = ?1 AND owner IS NULL AND expires_at <= ?2",
                    params![agent, now],
                )
                .map_err(store_err)?;
                let held: i64 = tx
                    .query_row(
                        "SELECT count(*) FROM cloud_agent_invitations WHERE agent = ?1",
                        params![agent],
                        |r| r.get(0),
                    )
                    .map_err(store_err)?;
                if held >= max {
                    return Ok(InviteOutcome::Full);
                }
                tx.execute(
                    "INSERT INTO cloud_agent_invitations \
                       (id, agent, label, digest, created_at, expires_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![
                        invitation.id.0.to_string(),
                        agent,
                        invitation.label,
                        invitation.digest.as_str(),
                        now,
                        to_db(invitation.expires_at)?
                    ],
                )
                .map_err(store_err)?;
                Ok(InviteOutcome::Kept)
            })
        })
        .await
        .map_err(port_err)
    }

    async fn invitations(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
    ) -> Result<Vec<CloudAgentInvitation>, CloudAgentStoreError> {
        let (owner, agent) = (owner.as_str().to_owned(), agent.as_str().to_owned());
        self.call(move |conn| {
            let mut statement = conn
                .prepare(
                    "SELECT i.id, i.label, i.created_at, i.expires_at, i.accepted_at \
                     FROM cloud_agent_invitations i JOIN cloud_agents a ON a.id = i.agent \
                     WHERE a.id = ?1 AND a.owner = ?2 ORDER BY i.created_at, i.id",
                )
                .map_err(store_err)?;
            let rows = statement
                .query_map(params![agent, owner], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                    ))
                })
                .map_err(store_err)?;
            rows.map(|row| {
                let (id, label, created_at, expires_at, accepted_at) = row.map_err(store_err)?;
                Ok(CloudAgentInvitation {
                    id: CloudAgentInvitationId(Uuid::parse_str(&id).map_err(|_| undecodable())?),
                    label,
                    created_at: from_db(created_at)?,
                    expires_at: from_db(expires_at)?,
                    accepted_at: accepted_at.map(from_db).transpose()?,
                })
            })
            .collect()
        })
        .await
        .map_err(port_err)
    }

    async fn revoke_invitation(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
        id: CloudAgentInvitationId,
    ) -> Result<bool, CloudAgentStoreError> {
        let (owner, agent) = (owner.as_str().to_owned(), agent.as_str().to_owned());
        let id = id.0.to_string();
        self.call(move |conn| {
            write(conn, |tx| {
                let member: Option<Option<String>> = tx
                    .query_row(
                        "SELECT i.owner FROM cloud_agent_invitations i \
                         JOIN cloud_agents a ON a.id = i.agent \
                         WHERE i.id = ?1 AND a.id = ?2 AND a.owner = ?3",
                        params![id, agent, owner],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(store_err)?;
                let Some(member) = member else {
                    return Ok(false);
                };
                // The row, and every other row of the same member of the same agent.
                tx.execute(
                    "DELETE FROM cloud_agent_invitations \
                     WHERE agent = ?1 AND (id = ?2 OR owner = ?3)",
                    params![agent, id, member],
                )
                .map_err(store_err)?;
                Ok(true)
            })
        })
        .await
        .map_err(port_err)
    }

    async fn accept_invitation(
        &self,
        digest: &KeyDigest,
        person: &UserId,
        now: Timestamp,
    ) -> Result<Option<CloudAgentId>, CloudAgentStoreError> {
        let (digest, person) = (digest.as_str().to_owned(), person.as_str().to_owned());
        self.call(move |conn| {
            write(conn, |tx| {
                let now = to_db(now)?;
                // An open invitation, or one this person took already, to an agent of somebody else.
                let found: Option<(String, bool)> = tx
                    .query_row(
                        "SELECT i.agent, EXISTS (SELECT 1 FROM cloud_agent_invitations m \
                                                 WHERE m.agent = i.agent AND m.owner = ?2) \
                         FROM cloud_agent_invitations i JOIN cloud_agents a ON a.id = i.agent \
                         WHERE i.digest = ?1 AND a.owner <> ?2 \
                           AND (i.owner = ?2 OR (i.owner IS NULL AND i.expires_at > ?3))",
                        params![digest, person, now],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()
                    .map_err(store_err)?;
                let Some((agent, member)) = found else {
                    return Ok(None);
                };
                if !member {
                    tx.execute(
                        "UPDATE cloud_agent_invitations SET owner = ?2, accepted_at = ?3 \
                         WHERE digest = ?1 AND owner IS NULL",
                        params![digest, person, now],
                    )
                    .map_err(store_err)?;
                }
                CloudAgentId::parse(&agent)
                    .map(Some)
                    .map_err(|_| undecodable())
            })
        })
        .await
        .map_err(port_err)
    }

    async fn share(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
        everyone: bool,
        people: &BTreeSet<UserId>,
    ) -> Result<bool, CloudAgentStoreError> {
        let (owner, agent) = (owner.as_str().to_owned(), agent.as_str().to_owned());
        let people = people.clone();
        self.call(move |conn| {
            write(conn, |tx| {
                let owned = tx
                    .execute(
                        "UPDATE cloud_agents SET for_everyone = ?3 WHERE id = ?1 AND owner = ?2",
                        params![agent, owner, everyone],
                    )
                    .map_err(store_err)?;
                if owned == 0 {
                    return Ok(false);
                }
                tx.execute(
                    "DELETE FROM cloud_agent_people WHERE agent = ?1",
                    params![agent],
                )
                .map_err(store_err)?;
                for person in &people {
                    tx.execute(
                        "INSERT INTO cloud_agent_people (agent, owner) VALUES (?1, ?2)",
                        params![agent, person.as_str()],
                    )
                    .map_err(store_err)?;
                }
                Ok(true)
            })
        })
        .await
        .map_err(port_err)
    }

    async fn members(
        &self,
        agent: &CloudAgentId,
    ) -> Result<CloudAgentMembers, CloudAgentStoreError> {
        let agent = agent.as_str().to_owned();
        self.call(move |conn| {
            let mut statement = conn
                .prepare(
                    "SELECT owner, 1 FROM cloud_agents WHERE id = ?1 AND for_everyone \
                     UNION ALL \
                     SELECT owner, 0 FROM cloud_agent_invitations \
                       WHERE agent = ?1 AND owner IS NOT NULL \
                     UNION ALL \
                     SELECT owner, 0 FROM cloud_agent_people WHERE agent = ?1",
                )
                .map_err(store_err)?;
            let rows = statement
                .query_map(params![agent], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
                })
                .map_err(store_err)?;
            let mut members = CloudAgentMembers::default();
            for row in rows {
                let (owner, everyone) = row.map_err(store_err)?;
                let owner = UserId::new(&owner);
                if everyone {
                    members.account = AccountMember::account_of(&owner).map(str::to_owned);
                } else {
                    members.people.insert(owner);
                }
            }
            Ok(members)
        })
        .await
        .map_err(port_err)
    }

    async fn shared_with(
        &self,
        person: &UserId,
    ) -> Result<Vec<(CloudAgentId, CloudAgentForm)>, CloudAgentStoreError> {
        let account =
            AccountMember::account_of(person).map(|account| format!("account:{account}:"));
        let person = person.as_str().to_owned();
        self.call(move |conn| {
            let mut statement = conn
                .prepare(
                    "SELECT id, form FROM cloud_agents \
                     WHERE id IN (SELECT agent FROM cloud_agent_invitations WHERE owner = ?1 \
                                  UNION ALL SELECT agent FROM cloud_agent_people WHERE owner = ?1) \
                        OR (for_everyone AND substr(owner, 1, length(?2)) = ?2 AND owner <> ?1) \
                     ORDER BY id",
                )
                .map_err(store_err)?;
            let rows = statement
                .query_map(params![person, account], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .map_err(store_err)?;
            rows.map(|row| {
                let (id, form) = row.map_err(store_err)?;
                Ok((
                    CloudAgentId::parse(&id).map_err(|_| undecodable())?,
                    serde_json::from_str(&form).map_err(|_| undecodable())?,
                ))
            })
            .collect()
        })
        .await
        .map_err(port_err)
    }

    async fn forget_member(&self, person: &UserId) -> Result<u64, CloudAgentStoreError> {
        let person = person.as_str().to_owned();
        self.call(move |conn| {
            write(conn, |tx| {
                let n = tx
                    .execute(
                        "DELETE FROM cloud_agent_invitations WHERE owner = ?1",
                        params![person],
                    )
                    .map_err(store_err)?;
                let chosen = tx
                    .execute(
                        "DELETE FROM cloud_agent_people WHERE owner = ?1",
                        params![person],
                    )
                    .map_err(store_err)?;
                Ok((n + chosen) as u64)
            })
        })
        .await
        .map_err(port_err)
    }
}
