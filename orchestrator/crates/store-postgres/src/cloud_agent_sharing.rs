//! `CloudAgentSharing` over Postgres: the invitations to a person's cloud agent and the members they make
//! (ADR 0131, amendment 13). The table is `cloud_agent_invitations` (migration `0093`), beside
//! `cloud_agents`, whose rows it goes with.
//!
//! - **An agent of an account** is open to everyone there (`cloud_agents.for_everyone`) or to the rows of `cloud_agent_people`
//!   (migration `0112`, ADR 0150).
//! - **Accepting is one conditional `UPDATE`**, so of many callers at once one takes an open invitation.
//! - **Every value is a bound parameter**, and a driver's error that carries a row is not kept.

use std::collections::BTreeSet;

use jiff::Timestamp;
use orch_core::{AccountMember, CloudAgentForm, CloudAgentId, UserId};
use orch_ports::{
    CloudAgentInvitation, CloudAgentInvitationId, CloudAgentMembers, CloudAgentSharing,
    CloudAgentStoreError, InviteOutcome, KeyDigest, NewCloudAgentInvitation,
};
use uuid::Uuid;

use crate::cloud_agents::{PgCloudAgents, db_err};
use crate::codec::to_db;
use crate::sql::{SqlError, Tx, query, query_as};

type InvitationRow = (Uuid, String, Timestamp, Timestamp, Option<Timestamp>);

fn undecodable() -> CloudAgentStoreError {
    CloudAgentStoreError::internal("a row of the cloud agent invitations does not decode")
}

/// Opens the agent `agent` of `owner` in `tx`. The agent's row is held first, so of two calls at once the later one stands
/// whole.
async fn open(
    tx: &mut Tx,
    owner: &UserId,
    agent: &CloudAgentId,
    everyone: bool,
    people: &BTreeSet<UserId>,
) -> Result<bool, SqlError> {
    let done = query("UPDATE cloud_agents SET for_everyone = $3 WHERE id = $1 AND owner = $2")
        .bind(agent.as_str())
        .bind(owner.as_str())
        .bind(everyone)
        .execute(&mut **tx)
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    query("DELETE FROM cloud_agent_people WHERE agent = $1")
        .bind(agent.as_str())
        .execute(&mut **tx)
        .await?;
    let people: Vec<String> = people.iter().map(|p| p.as_str().to_owned()).collect();
    query("INSERT INTO cloud_agent_people (agent, owner) SELECT $1, unnest($2::text[])")
        .bind(agent.as_str())
        .bind(people)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}

impl CloudAgentSharing for PgCloudAgents {
    async fn invite(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
        invitation: &NewCloudAgentInvitation,
        max: usize,
    ) -> Result<InviteOutcome, CloudAgentStoreError> {
        let (owned,): (bool,) =
            query_as("SELECT EXISTS (SELECT 1 FROM cloud_agents WHERE id = $1 AND owner = $2)")
                .bind(agent.as_str())
                .bind(owner.as_str())
                .fetch_one(self.pool())
                .await
                .map_err(db_err)?;
        if !owned {
            return Ok(InviteOutcome::NoAgent);
        }
        let now = to_db(invitation.created_at);
        query(
            "DELETE FROM cloud_agent_invitations \
             WHERE agent = $1 AND owner IS NULL AND expires_at <= $2",
        )
        .bind(agent.as_str())
        .bind(now)
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        // The agent is asked again: one deleted since is no agent, not a broken foreign key.
        let done = query(
            "INSERT INTO cloud_agent_invitations (id, agent, label, digest, created_at, expires_at) \
             SELECT $1, a.id, $3, $4, $5, $6 FROM cloud_agents a \
             WHERE a.id = $2 AND a.owner = $7 \
               AND (SELECT count(*) FROM cloud_agent_invitations WHERE agent = $2) < $8",
        )
        .bind(invitation.id.0)
        .bind(agent.as_str())
        .bind(invitation.label.as_str())
        .bind(invitation.digest.as_str())
        .bind(now)
        .bind(to_db(invitation.expires_at))
        .bind(owner.as_str())
        .bind(i64::try_from(max).unwrap_or(i64::MAX))
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(if done.rows_affected() == 0 {
            InviteOutcome::Full
        } else {
            InviteOutcome::Kept
        })
    }

    async fn invitations(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
    ) -> Result<Vec<CloudAgentInvitation>, CloudAgentStoreError> {
        let rows: Vec<InvitationRow> = query_as(
            "SELECT i.id, i.label, i.created_at, i.expires_at, i.accepted_at \
             FROM cloud_agent_invitations i JOIN cloud_agents a ON a.id = i.agent \
             WHERE a.id = $1 AND a.owner = $2 ORDER BY i.created_at, i.id",
        )
        .bind(agent.as_str())
        .bind(owner.as_str())
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        Ok(rows
            .into_iter()
            .map(
                |(id, label, created_at, expires_at, accepted_at)| CloudAgentInvitation {
                    id: CloudAgentInvitationId(id),
                    label,
                    created_at,
                    expires_at,
                    accepted_at,
                },
            )
            .collect())
    }

    async fn revoke_invitation(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
        id: CloudAgentInvitationId,
    ) -> Result<bool, CloudAgentStoreError> {
        // The row, and every other row of the same member of the same agent.
        let done = query(
            "WITH gone AS ( \
               SELECT i.id, i.owner FROM cloud_agent_invitations i JOIN cloud_agents a ON a.id = i.agent \
               WHERE i.id = $1 AND a.id = $2 AND a.owner = $3) \
             DELETE FROM cloud_agent_invitations d USING gone \
             WHERE d.agent = $2 AND (d.id = gone.id OR d.owner = gone.owner)",
        )
        .bind(id.0)
        .bind(agent.as_str())
        .bind(owner.as_str())
        .execute(self.pool())
        .await
        .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn accept_invitation(
        &self,
        digest: &KeyDigest,
        person: &UserId,
        now: Timestamp,
    ) -> Result<Option<CloudAgentId>, CloudAgentStoreError> {
        let now = to_db(now);
        let taken: Option<(String,)> = query_as(
            "UPDATE cloud_agent_invitations i SET owner = $2, accepted_at = $3 FROM cloud_agents a \
             WHERE i.digest = $1 AND i.owner IS NULL AND i.expires_at > $3 \
               AND a.id = i.agent AND a.owner <> $2 \
               AND NOT EXISTS (SELECT 1 FROM cloud_agent_invitations m \
                               WHERE m.agent = i.agent AND m.owner = $2) \
             RETURNING i.agent",
        )
        .bind(digest.as_str())
        .bind(person.as_str())
        .bind(now)
        .fetch_optional(self.pool())
        .await
        .map_err(db_err)?;
        let found = match taken {
            Some(taken) => Some(taken),
            // Nothing was taken: the person may be a member already, by this invitation or another.
            None => query_as::<(String,)>(
                "SELECT i.agent FROM cloud_agent_invitations i \
                 WHERE i.digest = $1 AND (i.owner = $2 OR (i.owner IS NULL AND i.expires_at > $3)) \
                   AND EXISTS (SELECT 1 FROM cloud_agent_invitations m \
                               WHERE m.agent = i.agent AND m.owner = $2)",
            )
            .bind(digest.as_str())
            .bind(person.as_str())
            .bind(now)
            .fetch_optional(self.pool())
            .await
            .map_err(db_err)?,
        };
        found
            .map(|(agent,)| CloudAgentId::parse(&agent).map_err(|_| undecodable()))
            .transpose()
    }

    async fn share(
        &self,
        owner: &UserId,
        agent: &CloudAgentId,
        everyone: bool,
        people: &BTreeSet<UserId>,
    ) -> Result<bool, CloudAgentStoreError> {
        let mut tx = self.pool().begin().await.map_err(db_err)?;
        match open(&mut tx, owner, agent, everyone, people).await {
            Ok(opened) => {
                tx.commit().await.map_err(db_err)?;
                Ok(opened)
            }
            Err(error) => {
                let _ = tx.rollback().await;
                Err(db_err(error))
            }
        }
    }

    async fn members(
        &self,
        agent: &CloudAgentId,
    ) -> Result<CloudAgentMembers, CloudAgentStoreError> {
        // One statement, so the two halves are of one moment. The maker's own row says whether everyone is in.
        let rows: Vec<(String, bool)> = query_as(
            "SELECT owner, true FROM cloud_agents WHERE id = $1 AND for_everyone \
             UNION ALL \
             SELECT owner, false FROM cloud_agent_invitations WHERE agent = $1 AND owner IS NOT NULL \
             UNION ALL \
             SELECT owner, false FROM cloud_agent_people WHERE agent = $1",
        )
        .bind(agent.as_str())
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        let mut members = CloudAgentMembers::default();
        for (owner, everyone) in rows {
            let owner = UserId::new(&owner);
            if everyone {
                members.account = AccountMember::account_of(&owner).map(str::to_owned);
            } else {
                members.people.insert(owner);
            }
        }
        Ok(members)
    }

    async fn shared_with(
        &self,
        person: &UserId,
    ) -> Result<Vec<(CloudAgentId, CloudAgentForm)>, CloudAgentStoreError> {
        let rows: Vec<(String, serde_json::Value)> = query_as(
            "SELECT a.id, a.form FROM cloud_agents a \
             WHERE a.id IN (SELECT agent FROM cloud_agent_invitations WHERE owner = $1 \
                            UNION ALL SELECT agent FROM cloud_agent_people WHERE owner = $1) \
                OR (a.for_everyone AND split_part(a.owner, ':', 2) = $2 AND a.owner <> $1 \
                    AND starts_with(a.owner, 'account:')) \
             ORDER BY a.id",
        )
        .bind(person.as_str())
        .bind(AccountMember::account_of(person))
        .fetch_all(self.pool())
        .await
        .map_err(db_err)?;
        rows.into_iter()
            .map(|(id, form)| {
                Ok((
                    CloudAgentId::parse(&id).map_err(|_| undecodable())?,
                    serde_json::from_value(form).map_err(|_| undecodable())?,
                ))
            })
            .collect()
    }

    async fn forget_member(&self, person: &UserId) -> Result<u64, CloudAgentStoreError> {
        let mut gone = 0;
        for forget in [
            "DELETE FROM cloud_agent_invitations WHERE owner = $1",
            "DELETE FROM cloud_agent_people WHERE owner = $1",
        ] {
            let done = query(forget)
                .bind(person.as_str())
                .execute(self.pool())
                .await
                .map_err(db_err)?;
            gone += done.rows_affected();
        }
        Ok(gone)
    }
}
