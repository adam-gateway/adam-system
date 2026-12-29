//! `AccountSharing` over Postgres: what an account of several members allows of links to its chats (ADR 0152).

use orch_core::Visibility;
use orch_ports::{AccountSharing, AccountSharingError};

use crate::error::{DbFailure, SqlError};
use crate::sql::{PgPool, query, query_as};

/// [`AccountSharing`] in the orchestrator's own Postgres: one row per account in `account_sharing`, created by
/// [`PgStore::migrate`](crate::PgStore::migrate) (migration `0116`). Cheap to clone: clones share the pool.
#[derive(Clone, Debug)]
pub struct PgAccountSharing {
    pool: PgPool,
}

impl PgAccountSharing {
    /// The store over `pool`. The table is created by [`PgStore::migrate`](crate::PgStore::migrate); this does
    /// not migrate.
    pub fn from_pool(pool: PgPool) -> Self {
        PgAccountSharing { pool }
    }
}

impl AccountSharing for PgAccountSharing {
    async fn widest(&self, account: &str) -> Result<Option<Visibility>, AccountSharingError> {
        let row: Option<(String,)> =
            query_as("SELECT widest FROM account_sharing WHERE account = $1")
                .bind(account)
                .fetch_optional(&self.pool)
                .await
                .map_err(db_err)?;
        row.map(|(name,)| {
            Visibility::parse(&name)
                .ok_or_else(|| AccountSharingError::unavailable("a row holds no visibility"))
        })
        .transpose()
    }

    async fn set_widest(
        &self,
        account: &str,
        widest: Visibility,
    ) -> Result<(), AccountSharingError> {
        query(
            "INSERT INTO account_sharing (account, widest) VALUES ($1, $2) \
             ON CONFLICT (account) DO UPDATE SET widest = EXCLUDED.widest, set_at = now()",
        )
        .bind(account)
        .bind(widest.as_str())
        .execute(&self.pool)
        .await
        .map_err(db_err)?;
        Ok(())
    }
}

/// A driver's error as the port says it: `Unavailable`, with a sentence that names nothing.
fn db_err(err: SqlError) -> AccountSharingError {
    let failure = DbFailure::of(&err);
    let detail = match failure.code() {
        Some(_) => "the database refused the request",
        None => "the database cannot be reached",
    };
    AccountSharingError::unavailable(detail).with_source(failure)
}
