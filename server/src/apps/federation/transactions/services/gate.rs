//! Node-wide durable visibility and serialization barrier (ADR 0153).
use crate::{Error, Result};
use reinhardt::db::backends::TransactionExecutor;

pub(crate) fn lock_error(error: Error) -> Error {
	if error.has_database_code("55P03") {
		Error::TransactionPending
	} else {
		error
	}
}

/// Hold the gate's shared lock in an existing transaction until it ends, and
/// return the epoch it sees. A pending commit refuses as `TransactionPending`.
pub(crate) async fn read_in(tx: &mut crate::database::native::Transaction) -> Result<i64> {
	crate::database::visibility::share_in(&mut **tx)
		.await
		.map_err(|error| lock_error(error.into()))?
		.ok_or(Error::TransactionPending)
}

/// Non-blocking probe for durable deletion snapshots. A missing/locked gate or
/// pending decision defers mutation without aborting the caller's transaction.
/// The shared lock is retained until the caller commits when mutation is safe.
pub(crate) async fn try_read_in(tx: &mut dyn TransactionExecutor) -> Result<Option<i64>> {
	Ok(crate::database::visibility::share_in(tx).await?)
}
