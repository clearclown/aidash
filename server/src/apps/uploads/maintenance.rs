//! Removes uploads that expired (tus expiration, ADR 0168). Their parts go
//! with them, and their blobs are collected once nothing else names them, so
//! an abandoned upload stops counting against Tenant storage.
use super::repository::{UPLOADS, col};
use crate::{Result, store::Store};
use aidash_application::tenancy::{DeploymentScopeReason, TenancyScope};
use chrono::Utc;
use reinhardt::db::backends::TransactionExecutor as _;
use reinhardt::db::orm::execution::convert_values;
use reinhardt::query::{
	Alias, Expr, ExprTrait, PostgresQueryBuilder, Query, QueryStatementBuilder,
};
use std::time::Duration;

const MAINTENANCE: TenancyScope =
	TenancyScope::Deployment(DeploymentScopeReason::CapabilityMaintenance);
/// Uploads removed per statement, so one sweep never holds a long lock.
const BATCH: u64 = 256;
/// How often expired uploads are looked for. An upload is removed at most
/// this long after it expires.
const SWEEP: Duration = Duration::from_secs(60);

pub(crate) async fn run(
	store: Store,
	mut stopping: tokio::sync::watch::Receiver<bool>,
) -> crate::Result<()> {
	while !*stopping.borrow() {
		if let Err(error) = sweep(&store).await {
			tracing::warn!(%error, "expired upload sweep failed");
		}
		tokio::select! {
			_ = stopping.changed() => {},
			_ = tokio::time::sleep(SWEEP) => {},
		}
	}
	Ok(())
}

/// Removes every expired upload, a batch at a time. Returns how many went.
pub(crate) async fn sweep(store: &Store) -> Result<u64> {
	let mut removed = 0;
	loop {
		let expired = Query::select()
			.column(Alias::new("id"))
			.from(Alias::new(UPLOADS))
			.and_where(col("expires_at").lte(Expr::value(Utc::now())))
			.limit(BATCH)
			.to_owned();
		let (sql, values) = Query::delete()
			.from_table(Alias::new(UPLOADS))
			.and_where(col("id").in_subquery(expired))
			.build(PostgresQueryBuilder);
		let count = store
			.pool
			.atomic(&MAINTENANCE, async |tx| {
				Ok(tx
					.execute(&sql, convert_values(values.clone()))
					.await?
					.rows_affected)
			})
			.await?;
		removed += count;
		if count < BATCH {
			return Ok(removed);
		}
	}
}
