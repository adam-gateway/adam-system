//! `AccountSharing` over SQLite (ADR 0152), the SQLite form of `store-postgres/src/account_sharing.rs`: the table
//! `account_sharing` (migration `0055`).

use orch_core::Visibility;
use orch_ports::{AccountSharing, AccountSharingError, StoreError};
use rusqlite::{OptionalExtension, params};

use crate::SqliteStore;
use crate::error::store_err;
use crate::store::write;

impl AccountSharing for SqliteStore {
    async fn widest(&self, account: &str) -> Result<Option<Visibility>, AccountSharingError> {
        let account = account.to_owned();
        let name = self
            .call(move |conn| {
                conn.query_row(
                    "SELECT widest FROM account_sharing WHERE account = ?1",
                    params![account],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(store_err)
            })
            .await
            .map_err(port_err)?;
        name.map(|name| {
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
        let account = account.to_owned();
        self.call(move |conn| {
            write(conn, |tx| {
                tx.execute(
                    "INSERT INTO account_sharing (account, widest) VALUES (?1, ?2) \
                     ON CONFLICT (account) DO UPDATE SET widest = excluded.widest",
                    params![account, widest.as_str()],
                )
                .map_err(store_err)?;
                Ok(())
            })
        })
        .await
        .map_err(port_err)
    }
}

/// A store failure as the port says it: `Unavailable`, with a sentence that names nothing.
fn port_err(err: StoreError) -> AccountSharingError {
    let detail = match err {
        StoreError::Unavailable { .. } => "the table is locked by another writer; try again",
        _ => "the database refused the request",
    };
    AccountSharingError::unavailable(detail).with_source(err)
}
