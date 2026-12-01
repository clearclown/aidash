//! Removes uploads that expired (tus expiration, ADR 0168). Their parts go
//! with them, and their blobs are collected once nothing else names them, so
//! an abandoned upload stops counting against Tenant storage. It also resumes
//! the assembly of every fully received upload no assembly finished, such as
//! one whose replica stopped while it copied.
use super::repository::{UPLOADS, col};
use crate::{Result, store::Store};
use aidash_application::tenancy::{DeploymentScopeReason, TenancyScope};
use chrono::Utc;
use reinhardt::db::backends::TransactionExecutor as _;
use reinhardt::db::orm::execution::convert_values;
use reinhardt::query::{
	Alias, Expr, ExprTrait, LockBehavior, LockType, PostgresQueryBuilder, Query,
	QueryStatementBuilder,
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
		if let Err(error) = resume_assemblies(&store).await {
			tracing::warn!(%error, "unassembled upload sweep failed");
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
		let now = Utc::now();
		// An upload a request or an assembly holds is left for the next
		// sweep rather than waited for.
		let expired = Query::select()
			.column(Alias::new("id"))
			.from(Alias::new(UPLOADS))
			.and_where(col("expires_at").lte(Expr::value(now)))
			.limit(BATCH)
			.lock(LockType::Update)
			.lock_behavior(LockBehavior::SkipLocked)
			.to_owned();
		// The expiry is checked again on the row deleted: a PATCH that
		// committed after the subquery read it may have extended it.
		let (sql, values) = Query::delete()
			.from_table(Alias::new(UPLOADS))
			.and_where(col("id").in_subquery(expired))
			.and_where(col("expires_at").lte(Expr::value(now)))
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

/// Uploads looked at per sweep for an assembly to resume.
const RESUMED: u64 = 64;

/// Starts the assembly of every fully received, unassembled upload that no
/// assembly on this replica runs. One running on another replica holds the
/// upload, so the assembly started here waits its turn and finds it done.
pub(crate) async fn resume_assemblies(store: &Store) -> Result<usize> {
	#[derive(serde::Deserialize)]
	struct Received {
		id: uuid::Uuid,
		tenant: String,
	}
	let query = Query::select()
		.columns([Alias::new("id"), Alias::new("tenant")])
		.from(Alias::new(UPLOADS))
		.and_where(col("received").equals(Alias::new("length")))
		.and_where(col("digest").is_null())
		.and_where(col("claim").is_null())
		.and_where(col("expires_at").gt(Expr::value(Utc::now())))
		.limit(RESUMED)
		.to_owned();
	let received = store
		.pool
		.atomic(&MAINTENANCE, async |tx| {
			super::repository::rows::<Received>(tx, &query).await
		})
		.await?;
	let count = received.len();
	for upload in received {
		super::service::resume(store, upload.tenant, upload.id);
	}
	Ok(count)
}
