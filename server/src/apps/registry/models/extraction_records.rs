//! The extractions of Reference Documents sent as uploads (#1168 decisions 7
//! and 16): reads for delivery and file reads, the rows a registration
//! writes, and the work the extraction worker claims and settles.
use super::{AgentKnowledgeExtraction, AgentKnowledgeText};
use crate::apps::registry::serializers::contracts::Entry;
use crate::{Error, Result};
use aidash_domain::registry::{
	DocumentOriginal,
	knowledge::{
		NewExtraction,
		extraction::{DocumentExtraction, ExtractionDetails, ExtractionState},
	},
};
use reinhardt::db::backends::TransactionExecutor;
use reinhardt::db::orm::execution::convert_values;
use reinhardt::db::orm::{Model, OrmExecutor, QueryRow};
use reinhardt::query::{
	Alias, Expr, ExprTrait, LockType, PostgresQueryBuilder, Query, QueryStatementBuilder,
	SelectStatement, SimpleExpr,
};
use serde_json::{Value, json};
use uuid::Uuid;

/// The Tenant of the transaction's scope; empty outside a Tenant scope.
const SCOPE_TENANT: &str = "current_setting('aidash.tenant', true)";

fn table() -> Alias {
	Alias::new(AgentKnowledgeExtraction::table_name())
}

fn of_entry(query: &mut SelectStatement, tenant: SimpleExpr, entry: &Entry) {
	query
		.and_where(Expr::col("tenant").eq(tenant))
		.and_where(Expr::col("agent_id").eq(Expr::value(&entry.id)))
		.and_where(Expr::col("agent_version").eq(Expr::value(&entry.version)));
}

fn selected() -> SelectStatement {
	Query::select()
		.columns(
			[
				"document_index",
				"state",
				"reason",
				"details",
				"text_size",
				"text_sha256",
			]
			.map(Alias::new),
		)
		.from(table())
		.order_by(Alias::new("document_index"), reinhardt::query::Order::Asc)
		.to_owned()
}

fn parse(row: &Value) -> Result<(usize, DocumentExtraction)> {
	let invalid = || Error::Invalid("invalid Reference Document extraction".into());
	let index = row["document_index"]
		.as_u64()
		.and_then(|index| usize::try_from(index).ok())
		.ok_or_else(invalid)?;
	let state = row["state"]
		.as_str()
		.and_then(ExtractionState::parse)
		.ok_or_else(invalid)?;
	let details: ExtractionDetails =
		serde_json::from_value(row["details"].clone()).map_err(|_| invalid())?;
	Ok((
		index,
		DocumentExtraction {
			state,
			reason: row["reason"].as_str().map(str::to_owned),
			details,
			text_size: row["text_size"].as_u64(),
			text_digest: row["text_sha256"].as_str().map(str::to_owned),
		},
	))
}

/// The extractions of `entry`'s documents in `tenant`, by document index.
pub(crate) async fn read<E: OrmExecutor>(
	db: &mut E,
	tenant: &str,
	entry: &Entry,
) -> Result<Vec<(usize, DocumentExtraction)>> {
	let mut query = selected();
	of_entry(&mut query, Expr::value(tenant).into(), entry);
	let (sql, values) = query.build(PostgresQueryBuilder);
	db.fetch_all(&sql, convert_values(values))
		.await?
		.into_iter()
		.map(|row| parse(&QueryRow::from_backend_row(row).data))
		.collect()
}

/// [`read`] on a native transaction, in the Tenant of its scope.
pub(crate) async fn read_in(
	tx: &mut dyn TransactionExecutor,
	entry: &Entry,
) -> Result<Vec<(usize, DocumentExtraction)>> {
	let mut query = selected();
	of_entry(&mut query, Expr::cust(SCOPE_TENANT).into(), entry);
	let (sql, values) = query.build(PostgresQueryBuilder);
	tx.fetch_all(&sql, convert_values(values))
		.await?
		.into_iter()
		.map(|row| parse(&QueryRow::from_backend_row(row).data))
		.collect()
}

/// How many of `entry`'s documents are still being extracted; Runs of an
/// Agent version wait until none are (#1168).
pub(crate) async fn extracting<E: OrmExecutor>(
	db: &mut E,
	tenant: &str,
	entry: &Entry,
) -> Result<usize> {
	Ok(read(db, tenant, entry)
		.await?
		.iter()
		.filter(|(_, extraction)| extraction.state == ExtractionState::Extracting)
		.count())
}

/// [`extracting`] on a native transaction, in the Tenant of its scope.
pub(crate) async fn extracting_in(
	tx: &mut dyn TransactionExecutor,
	entry: &Entry,
) -> Result<usize> {
	Ok(read_in(tx, entry)
		.await?
		.iter()
		.filter(|(_, extraction)| extraction.state == ExtractionState::Extracting)
		.count())
}

/// Record the extractions a registration starts, in the Tenant of the
/// transaction's scope, each with the object keeping its original.
pub(crate) async fn insert(
	tx: &mut dyn TransactionExecutor,
	entry: &Entry,
	extractions: Vec<(NewExtraction, Uuid)>,
) -> Result<()> {
	let tenant = super::transaction_records::scope_tenant(tx).await?;
	for (extraction, object) in extractions {
		insert_row(tx, &tenant, entry, &extraction, object, chrono::Utc::now()).await?;
	}
	Ok(())
}

async fn insert_row(
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
	entry: &Entry,
	extraction: &NewExtraction,
	object: Uuid,
	now: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
	let invalid = || Error::Invalid("invalid Reference Document extraction".into());
	let index = i32::try_from(extraction.document_index).map_err(|_| invalid())?;
	let size = i64::try_from(extraction.original.size).map_err(|_| invalid())?;
	let (sql, values) = Query::insert()
		.into_table(table())
		.columns(
			[
				"tenant",
				"agent_id",
				"agent_version",
				"document_index",
				"object_id",
				"original_sha256",
				"original_size",
				"media_type",
				"state",
				"details",
				"updated_at",
			]
			.map(Alias::new),
		)
		.values_panic([
			reinhardt::query::IntoValue::into_value(tenant.to_owned()),
			reinhardt::query::IntoValue::into_value(entry.id.clone()),
			reinhardt::query::IntoValue::into_value(entry.version.clone()),
			reinhardt::query::IntoValue::into_value(index),
			reinhardt::query::IntoValue::into_value(object),
			reinhardt::query::IntoValue::into_value(extraction.original.digest.clone()),
			reinhardt::query::IntoValue::into_value(size),
			reinhardt::query::IntoValue::into_value(extraction.media_type.clone()),
			reinhardt::query::IntoValue::into_value(extraction.state.as_str().to_owned()),
			reinhardt::query::IntoValue::into_value(json!({})),
			reinhardt::query::IntoValue::into_value(now),
		])
		.build(PostgresQueryBuilder);
	tx.execute(&sql, convert_values(values)).await?;
	Ok(())
}

/// One extraction a worker holds.
#[derive(Debug, Clone)]
pub struct Claimed {
	pub(crate) tenant: String,
	pub(crate) agent_id: String,
	pub(crate) agent_version: String,
	pub(crate) document_index: i32,
	pub(crate) original: DocumentOriginal,
	pub(crate) media_type: String,
	pub(crate) claimed_until: chrono::DateTime<chrono::Utc>,
}

/// Claim the next extraction no worker holds, across Tenants, for `lease`.
/// The caller's transaction is in a Deployment scope.
pub(crate) async fn claim(
	tx: &mut dyn TransactionExecutor,
	lease: chrono::Duration,
) -> Result<Option<Claimed>> {
	let now = chrono::Utc::now();
	let (sql, values) = Query::select()
		.columns(
			[
				"tenant",
				"agent_id",
				"agent_version",
				"document_index",
				"original_sha256",
				"original_size",
				"media_type",
			]
			.map(Alias::new),
		)
		.from(table())
		.and_where(Expr::col("state").eq(ExtractionState::Extracting.as_str()))
		.and_where(
			Expr::col("claimed_until")
				.is_null()
				.or(Expr::col("claimed_until").lt(Expr::value(now))),
		)
		.order_by(Alias::new("updated_at"), reinhardt::query::Order::Asc)
		.limit(1)
		.lock(LockType::Update)
		.lock_behavior(reinhardt::query::LockBehavior::SkipLocked)
		.build(PostgresQueryBuilder);
	let Some(row) = tx.fetch_optional(&sql, convert_values(values)).await? else {
		return Ok(None);
	};
	let row = QueryRow::from_backend_row(row).data;
	let invalid = || Error::Invalid("invalid Reference Document extraction".into());
	let claimed = Claimed {
		tenant: row["tenant"].as_str().ok_or_else(invalid)?.to_owned(),
		agent_id: row["agent_id"].as_str().ok_or_else(invalid)?.to_owned(),
		agent_version: row["agent_version"]
			.as_str()
			.ok_or_else(invalid)?
			.to_owned(),
		document_index: row["document_index"]
			.as_i64()
			.and_then(|index| i32::try_from(index).ok())
			.ok_or_else(invalid)?,
		original: DocumentOriginal {
			digest: row["original_sha256"]
				.as_str()
				.ok_or_else(invalid)?
				.to_owned(),
			size: row["original_size"].as_u64().ok_or_else(invalid)?,
		},
		media_type: row["media_type"].as_str().ok_or_else(invalid)?.to_owned(),
		claimed_until: now + lease,
	};
	let mut update = Query::update();
	update.table(table()).value(
		Alias::new("claimed_until"),
		Expr::value(claimed.claimed_until),
	);
	held(&mut update, &claimed, None);
	let (sql, values) = update.build(PostgresQueryBuilder);
	tx.execute(&sql, convert_values(values)).await?;
	Ok(Some(claimed))
}

/// Restrict `update` to the claimed row while it is still `extracting`, and,
/// with `claim`, still held by that claim.
fn held(
	update: &mut reinhardt::query::UpdateStatement,
	claimed: &Claimed,
	claim: Option<chrono::DateTime<chrono::Utc>>,
) {
	update
		.and_where(Expr::col("tenant").eq(Expr::value(&claimed.tenant)))
		.and_where(Expr::col("agent_id").eq(Expr::value(&claimed.agent_id)))
		.and_where(Expr::col("agent_version").eq(Expr::value(&claimed.agent_version)))
		.and_where(Expr::col("document_index").eq(Expr::value(claimed.document_index)))
		.and_where(Expr::col("state").eq(ExtractionState::Extracting.as_str()));
	if let Some(until) = claim {
		update.and_where(Expr::col("claimed_until").eq(Expr::value(until)));
	}
}

/// Extend the claim while the Runner works. `false` once another worker took
/// it or the row is gone.
pub(crate) async fn renew(
	tx: &mut dyn TransactionExecutor,
	claimed: &mut Claimed,
	lease: chrono::Duration,
) -> Result<bool> {
	let until = chrono::Utc::now() + lease;
	let mut update = Query::update();
	update
		.table(table())
		.value(Alias::new("claimed_until"), Expr::value(until));
	held(&mut update, claimed, Some(claimed.claimed_until));
	let (sql, values) = update.build(PostgresQueryBuilder);
	let renewed = tx
		.execute(&sql, convert_values(values))
		.await?
		.rows_affected
		== 1;
	if renewed {
		claimed.claimed_until = until;
	}
	Ok(renewed)
}

/// Store the extracted text and mark the extraction ready, if the claim still
/// holds. The caller's transaction is in the extraction's Tenant scope.
pub(crate) async fn ready(
	tx: &mut dyn TransactionExecutor,
	claimed: &Claimed,
	text: String,
	details: &ExtractionDetails,
) -> Result<bool> {
	let bytes = text.into_bytes();
	let sha256 = aidash_domain::semantic::indexing::content_digest_bytes(&bytes);
	let size = i64::try_from(bytes.len())
		.map_err(|_| Error::Invalid("REFERENCE_DOCUMENT_TOO_LARGE".into()))?;
	let mut update = Query::update();
	update
		.table(table())
		.value(Alias::new("state"), ExtractionState::Ready.as_str())
		.value(Alias::new("reason"), Expr::value(Option::<String>::None))
		.value(
			Alias::new("details"),
			Expr::value(serde_json::to_value(details)?),
		)
		.value(Alias::new("text_size"), Expr::value(size))
		.value(Alias::new("text_sha256"), Expr::value(sha256.clone()))
		.value(
			Alias::new("claimed_until"),
			Expr::value(Option::<chrono::DateTime<chrono::Utc>>::None),
		)
		.value(Alias::new("updated_at"), Expr::value(chrono::Utc::now()));
	held(&mut update, claimed, Some(claimed.claimed_until));
	let (sql, values) = update.build(PostgresQueryBuilder);
	if tx
		.execute(&sql, convert_values(values))
		.await?
		.rows_affected
		!= 1
	{
		return Ok(false);
	}
	let (sql, values) = Query::insert()
		.into_table(Alias::new(AgentKnowledgeText::table_name()))
		.columns(
			[
				"tenant",
				"agent_id",
				"agent_version",
				"document_index",
				"size",
				"sha256",
				"bytes",
			]
			.map(Alias::new),
		)
		.values_panic([
			reinhardt::query::IntoValue::into_value(claimed.tenant.clone()),
			reinhardt::query::IntoValue::into_value(claimed.agent_id.clone()),
			reinhardt::query::IntoValue::into_value(claimed.agent_version.clone()),
			reinhardt::query::IntoValue::into_value(claimed.document_index),
			reinhardt::query::IntoValue::into_value(size),
			reinhardt::query::IntoValue::into_value(sha256),
			reinhardt::query::IntoValue::into_value(bytes),
		])
		.build(PostgresQueryBuilder);
	tx.execute(&sql, convert_values(values)).await?;
	Ok(true)
}

/// Mark the extraction failed with the document's own reason, or leave it
/// `extracting` with the reason it waits and try again after `retry`.
pub(crate) async fn unfinished(
	tx: &mut dyn TransactionExecutor,
	claimed: &Claimed,
	reason: &str,
	retry: Option<chrono::Duration>,
) -> Result<bool> {
	let mut update = Query::update();
	update
		.table(table())
		.value(Alias::new("reason"), Expr::value(reason.to_owned()))
		.value(Alias::new("updated_at"), Expr::value(chrono::Utc::now()));
	match retry {
		Some(after) => {
			update.value(
				Alias::new("claimed_until"),
				Expr::value(chrono::Utc::now() + after),
			);
		}
		None => {
			update
				.value(Alias::new("state"), ExtractionState::Failed.as_str())
				.value(
					Alias::new("claimed_until"),
					Expr::value(Option::<chrono::DateTime<chrono::Utc>>::None),
				);
		}
	}
	held(&mut update, claimed, Some(claimed.claimed_until));
	let (sql, values) = update.build(PostgresQueryBuilder);
	Ok(tx
		.execute(&sql, convert_values(values))
		.await?
		.rows_affected
		== 1)
}

/// Copy `original`'s extractions and stored texts to the installed `copy` in
/// the same Tenant, each with an object of its own for the same original, so
/// reclaiming one version's objects never takes another's (#1168). The
/// caller's transaction is in that Tenant's scope.
pub(crate) async fn copy(
	tx: &mut crate::database::native::Transaction,
	store: &crate::store::Store,
	original: &Entry,
	copy: &Entry,
) -> Result<()> {
	#[derive(serde::Deserialize)]
	struct Row {
		document_index: i32,
		original_sha256: String,
		original_size: i64,
		media_type: String,
		state: String,
		reason: Option<String>,
		details: Value,
		text_size: Option<i64>,
		text_sha256: Option<String>,
	}
	let tenant = super::transaction_records::scope_tenant(&mut **tx).await?;
	let mut query = Query::select()
		.columns(
			[
				"document_index",
				"original_sha256",
				"original_size",
				"media_type",
				"state",
				"reason",
				"details",
				"text_size",
				"text_sha256",
			]
			.map(Alias::new),
		)
		.from(table())
		.to_owned();
	of_entry(&mut query, Expr::cust(SCOPE_TENANT).into(), original);
	let (sql, values) = query.build(PostgresQueryBuilder);
	let rows = tx
		.fetch_all(&sql, convert_values(values))
		.await?
		.into_iter()
		.map(|row| serde_json::from_value::<Row>(QueryRow::from_backend_row(row).data))
		.collect::<std::result::Result<Vec<_>, _>>()?;
	let now = chrono::Utc::now();
	for row in rows {
		let size = u64::try_from(row.original_size)
			.map_err(|_| Error::Invalid("invalid Reference Document extraction".into()))?;
		// The same original in the same Tenant: a new object row names the
		// stored bytes again, counted once as the Tenant's storage dedupes them.
		let object = store
			.capabilities
			.adopt_blob(
				&mut **tx,
				&tenant,
				"reference_document",
				&row.original_sha256,
				size,
			)
			.await?;
		let state = ExtractionState::parse(&row.state)
			.ok_or_else(|| Error::Invalid("invalid Reference Document extraction".into()))?;
		let (sql, values) = Query::insert()
			.into_table(table())
			.columns(
				[
					"tenant",
					"agent_id",
					"agent_version",
					"document_index",
					"object_id",
					"original_sha256",
					"original_size",
					"media_type",
					"state",
					"reason",
					"details",
					"text_size",
					"text_sha256",
					"updated_at",
				]
				.map(Alias::new),
			)
			.values_panic([
				reinhardt::query::IntoValue::into_value(tenant.clone()),
				reinhardt::query::IntoValue::into_value(copy.id.clone()),
				reinhardt::query::IntoValue::into_value(copy.version.clone()),
				reinhardt::query::IntoValue::into_value(row.document_index),
				reinhardt::query::IntoValue::into_value(object),
				reinhardt::query::IntoValue::into_value(row.original_sha256),
				reinhardt::query::IntoValue::into_value(row.original_size),
				reinhardt::query::IntoValue::into_value(row.media_type),
				reinhardt::query::IntoValue::into_value(state.as_str().to_owned()),
				reinhardt::query::IntoValue::into_value(row.reason),
				reinhardt::query::IntoValue::into_value(row.details),
				reinhardt::query::IntoValue::into_value(row.text_size),
				reinhardt::query::IntoValue::into_value(row.text_sha256),
				reinhardt::query::IntoValue::into_value(now),
			])
			.build(PostgresQueryBuilder);
		tx.execute(&sql, convert_values(values)).await?;
	}
	Ok(())
}

/// A `reference_document` object no extraction names any more, because the
/// Agent version that kept it was purged; object reclamation removes it.
pub(crate) fn unnamed_reference_document() -> SimpleExpr {
	Expr::not_exists(
		Query::select()
			.expr(Expr::value(1_i32))
			.from_as(table(), Alias::new("e"))
			.and_where(
				SimpleExpr::from(Expr::col((Alias::new("e"), Alias::new("tenant")))).eq(Expr::col(
					(Alias::new("core_objects"), Alias::new("tenant")),
				)),
			)
			.and_where(
				SimpleExpr::from(Expr::col((Alias::new("e"), Alias::new("object_id"))))
					.eq(Expr::col((Alias::new("core_objects"), Alias::new("id")))),
			)
			.to_owned(),
	)
	.into()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_stored_extraction_reads_back_with_its_details() {
		let row = json!({"document_index": 2, "state": "ready", "reason": null,
			"details": {"pages": 3, "skipped_pages": [2]}, "text_size": 9,
			"text_sha256": "a".repeat(64)});
		let (index, extraction) = parse(&row).unwrap();
		assert_eq!(index, 2);
		assert_eq!(extraction.state, ExtractionState::Ready);
		assert_eq!(extraction.details.pages, Some(3));
		assert_eq!(extraction.details.skipped_pages, [2]);
		assert_eq!(extraction.text_size, Some(9));
		assert!(parse(&json!({"document_index": 0, "state": "pending", "details": {}})).is_err());
	}
}
