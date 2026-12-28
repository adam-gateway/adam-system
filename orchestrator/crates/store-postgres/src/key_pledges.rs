//! `KeyPledges` over Postgres: what people signed for their API keys (ADR 0141, migration `0105`).
//!
//! - **A write takes the owner's lock** (`pg_advisory_xact_lock(KEY_OWNER_LOCK_CLASS, hashtext(owner))`) before it reads, so
//!   of two writers the higher revision stays and the count is never passed.
//! - **Every value is a bound parameter**, and no error keeps a row: the source is the driver's message and SQLSTATE.

use std::time::Duration;

use orch_core::{EdgeKeyId, KeptKeyPledge, MAX_KEY_PLEDGES, Timestamp, UserId};
use orch_ports::{KeyPledges, KeyPledgesError};

use crate::codec::to_db;
use crate::error::{DbFailure, SqlError};
use crate::sql::{PgPool, Tx, query, query_as, query_scalar};

/// How long a write waits for a lock before it gives up as [`KeyPledgesError::Unavailable`].
const LOCK_TIMEOUT: Duration = Duration::from_secs(2);
/// The class of the owner's advisory lock: `kplg`, a key space of its own.
const KEY_OWNER_LOCK_CLASS: i32 = 0x6b70_6c67;

/// key_id, statement, device, revision, monthly_limit, currency, ends_at, signed_at
type Row = (
    String,
    String,
    String,
    i64,
    i64,
    String,
    Timestamp,
    Timestamp,
);

const COLUMNS: &str =
    "key_id, statement, device, revision, monthly_limit, currency, ends_at, signed_at";

/// [`KeyPledges`] in the orchestrator's own Postgres: `key_pledges`, created by
/// [`PgStore::migrate`](crate::PgStore::migrate) (migration `0105`). Cheap to clone: clones share the pool.
#[derive(Clone, Debug)]
pub struct PgKeyPledges {
    pool: PgPool,
}

impl PgKeyPledges {
    /// The store over `pool`. This does not migrate.
    pub fn from_pool(pool: PgPool) -> Self {
        PgKeyPledges { pool }
    }

    /// Writes `pledge` in `tx`, which holds no lock yet.
    async fn write(
        tx: &mut Tx,
        owner: &UserId,
        pledge: &KeptKeyPledge,
        now: Timestamp,
    ) -> Result<(), KeyPledgesError> {
        query(format!(
            "SET LOCAL lock_timeout = '{}ms'",
            LOCK_TIMEOUT.as_millis()
        ))
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
        query("SELECT pg_advisory_xact_lock($1, hashtext($2))")
            .bind(KEY_OWNER_LOCK_CLASS)
            .bind(owner.as_str())
            .execute(&mut **tx)
            .await
            .map_err(db_err)?;
        let held: Option<(i64, String)> = query_as(
            "SELECT revision, statement FROM key_pledges WHERE owner = $1 AND key_id = $2",
        )
        .bind(owner.as_str())
        .bind(pledge.key.as_str())
        .fetch_optional(&mut **tx)
        .await
        .map_err(db_err)?;
        match held {
            Some((_, statement)) if statement == pledge.statement => return Ok(()),
            Some((revision, _)) if revision >= big(pledge.revision) => {
                return Err(KeyPledgesError::Stale);
            }
            Some(_) => {}
            None => {
                query("DELETE FROM key_pledges WHERE owner = $1 AND ends_at <= $2")
                    .bind(owner.as_str())
                    .bind(to_db(now))
                    .execute(&mut **tx)
                    .await
                    .map_err(db_err)?;
                let count: i64 = query_scalar("SELECT count(*) FROM key_pledges WHERE owner = $1")
                    .bind(owner.as_str())
                    .fetch_one(&mut **tx)
                    .await
                    .map_err(db_err)?;
                if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_KEY_PLEDGES {
                    return Err(KeyPledgesError::TooMany);
                }
            }
        }
        query(
            "INSERT INTO key_pledges \
             (owner, key_id, statement, device, revision, monthly_limit, currency, ends_at, signed_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT (owner, key_id) DO UPDATE SET \
             statement = excluded.statement, device = excluded.device, revision = excluded.revision, \
             monthly_limit = excluded.monthly_limit, currency = excluded.currency, \
             ends_at = excluded.ends_at, signed_at = excluded.signed_at",
        )
        .bind(owner.as_str())
        .bind(pledge.key.as_str())
        .bind(pledge.statement.as_str())
        .bind(pledge.device.as_str())
        .bind(big(pledge.revision))
        .bind(big(pledge.monthly_limit))
        .bind(pledge.currency.as_str())
        .bind(to_db(pledge.ends_at))
        .bind(to_db(pledge.signed_at))
        .execute(&mut **tx)
        .await
        .map_err(db_err)?;
        Ok(())
    }
}

impl KeyPledges for PgKeyPledges {
    async fn put(
        &self,
        owner: &UserId,
        pledge: &KeptKeyPledge,
        now: Timestamp,
    ) -> Result<(), KeyPledgesError> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL READ COMMITTED")
            .await
            .map_err(db_err)?;
        match Self::write(&mut tx, owner, pledge, now).await {
            Ok(()) => tx.commit().await.map_err(db_err),
            Err(why) => {
                // a failed rollback is a connection that is gone, and the server has released the lock then
                let _ = tx.rollback().await;
                Err(why)
            }
        }
    }

    async fn find(
        &self,
        owner: &UserId,
        key: &EdgeKeyId,
    ) -> Result<Option<KeptKeyPledge>, KeyPledgesError> {
        let row: Option<Row> = query_as(format!(
            "SELECT {COLUMNS} FROM key_pledges WHERE owner = $1 AND key_id = $2"
        ))
        .bind(owner.as_str())
        .bind(key.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_err)?;
        row.map(pledge_of).transpose()
    }

    async fn list(&self, owner: &UserId) -> Result<Vec<KeptKeyPledge>, KeyPledgesError> {
        let rows: Vec<Row> = query_as(format!(
            "SELECT {COLUMNS} FROM key_pledges WHERE owner = $1 ORDER BY key_id COLLATE \"C\""
        ))
        .bind(owner.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(db_err)?;
        rows.into_iter().map(pledge_of).collect()
    }

    async fn remove(&self, owner: &UserId, key: &EdgeKeyId) -> Result<bool, KeyPledgesError> {
        let done = query("DELETE FROM key_pledges WHERE owner = $1 AND key_id = $2")
            .bind(owner.as_str())
            .bind(key.as_str())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(done.rows_affected() > 0)
    }

    async fn erase_person(&self, person: &UserId) -> Result<u64, KeyPledgesError> {
        let done = query("DELETE FROM key_pledges WHERE owner = $1")
            .bind(person.as_str())
            .execute(&self.pool)
            .await
            .map_err(db_err)?;
        Ok(done.rows_affected())
    }
}

fn pledge_of(row: Row) -> Result<KeptKeyPledge, KeyPledgesError> {
    let (key, statement, device, revision, monthly_limit, currency, ends_at, signed_at) = row;
    let number = |n: i64, what| u64::try_from(n).map_err(|_| KeyPledgesError::Corrupt(what));
    Ok(KeptKeyPledge {
        key: EdgeKeyId::parse(&key).map_err(|_| KeyPledgesError::Corrupt("its key"))?,
        statement,
        device,
        revision: number(revision, "its revision")?,
        monthly_limit: number(monthly_limit, "its limit")?,
        currency,
        ends_at,
        signed_at,
    })
}

/// A statement's numbers are read as at most this.
fn big(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// A driver's error as the port says it: `Unavailable`, with a sentence that names nothing.
fn db_err(err: SqlError) -> KeyPledgesError {
    let failure = DbFailure::of(&err);
    let detail = match failure.code() {
        Some(_) => "the database refused the request",
        None => "the database cannot be reached",
    };
    KeyPledgesError::unavailable(detail, Some(failure.into()))
}
