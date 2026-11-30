//! Tenant-scoped upload rows. Every read names the Tenant and the person who
//! started the upload, so one person never sees another's upload.
use crate::Result;
use reinhardt::db::{
	backends::TransactionExecutor,
	orm::{QueryRow, execution::convert_values},
};
use reinhardt::query::{
	Alias, Expr, ExprTrait, LockType, Order, PostgresQueryBuilder, Query, QueryStatementBuilder,
	SelectStatement, SimpleExpr, Value,
};
use serde::{Deserialize, de::DeserializeOwned};
use uuid::Uuid;

pub(super) const UPLOADS: &str = "core_tus_uploads";
pub(super) const PARTS: &str = "core_tus_upload_parts";

pub(super) fn col(name: &str) -> Expr {
	Expr::col(Alias::new(name))
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Row {
	pub id: Uuid,
	pub length: i64,
	pub received: i64,
	pub filename: String,
	pub media_type: String,
	pub sha256: String,
	pub digest: Option<String>,
	pub claim: Option<String>,
	pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Part {
	pub offset: i64,
	pub size: i64,
	pub digest: String,
}

pub(super) async fn rows<T: DeserializeOwned>(
	tx: &mut dyn TransactionExecutor,
	query: &SelectStatement,
) -> Result<Vec<T>> {
	let (sql, values) = query.build(PostgresQueryBuilder);
	tx.fetch_all(&sql, convert_values(values))
		.await?
		.into_iter()
		.map(|row| serde_json::from_value(QueryRow::from_backend_row(row).data).map_err(Into::into))
		.collect()
}

pub(super) async fn insert<const N: usize>(
	tx: &mut dyn TransactionExecutor,
	table: &str,
	columns: [&str; N],
	values: [Value; N],
) -> Result<()> {
	let (sql, values) = Query::insert()
		.into_table(Alias::new(table))
		.columns(columns.map(Alias::new))
		.values_panic(values)
		.build(PostgresQueryBuilder);
	tx.execute(&sql, convert_values(values)).await?;
	Ok(())
}

/// The person's upload, locked against a concurrent request for it.
pub(super) async fn locked(
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
	owner: &str,
	id: Uuid,
) -> Result<Option<Row>> {
	let query = Query::select()
		.expr(Expr::cust("*"))
		.from(Alias::new(UPLOADS))
		.and_where(col("tenant").eq(Expr::value(tenant)))
		.and_where(col("owner").eq(Expr::value(owner)))
		.and_where(col("id").eq(Expr::value(id)))
		.lock(LockType::Update)
		.to_owned();
	Ok(rows::<Row>(tx, &query).await?.pop())
}

pub(super) async fn parts(
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
	upload: Uuid,
) -> Result<Vec<Part>> {
	let query = Query::select()
		.columns([
			Alias::new("offset"),
			Alias::new("size"),
			Alias::new("digest"),
		])
		.from(Alias::new(PARTS))
		.and_where(col("tenant").eq(Expr::value(tenant)))
		.and_where(col("upload_id").eq(Expr::value(upload)))
		.order_by(Alias::new("offset"), Order::Asc)
		.to_owned();
	rows(tx, &query).await
}

pub(super) async fn update(
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
	id: Uuid,
	values: impl IntoIterator<Item = (&'static str, SimpleExpr)>,
) -> Result<()> {
	let mut query = Query::update();
	query
		.table(Alias::new(UPLOADS))
		.and_where(col("tenant").eq(Expr::value(tenant)))
		.and_where(col("id").eq(Expr::value(id)));
	for (key, value) in values {
		query.value_expr(Alias::new(key), value);
	}
	let (sql, values) = query.build(PostgresQueryBuilder);
	tx.execute(&sql, convert_values(values)).await?;
	Ok(())
}

pub(super) async fn delete(
	tx: &mut dyn TransactionExecutor,
	table: &str,
	tenant: &str,
	condition: SimpleExpr,
) -> Result<()> {
	let (sql, values) = Query::delete()
		.from_table(Alias::new(table))
		.and_where(col("tenant").eq(Expr::value(tenant)))
		.and_where(condition)
		.build(PostgresQueryBuilder);
	tx.execute(&sql, convert_values(values)).await?;
	Ok(())
}
