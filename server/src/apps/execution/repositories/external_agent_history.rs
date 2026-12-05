//! Immutable, paged ACP reports. The service holds the execution's access transaction.

use reinhardt::db::{
	backends::TransactionExecutor,
	orm::{Model, execution::convert_values},
};
use reinhardt::query::{
	Alias, Expr, ExprTrait, IntoValue, OnConflict, Order, PostgresQueryBuilder, Query,
	QueryStatementBuilder,
};
use uuid::Uuid;

use super::super::{
	models::external_agent_history::ExternalAgentExchange,
	serializers::external_agent_history::{Exchange, Page, Report},
};
use crate::{Error, Result, database::native};

const PAGE_SIZE: u64 = 25;

pub(crate) async fn page(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	before: Option<Uuid>,
) -> Result<Page> {
	let mut select = Query::select();
	select
		.columns(["id", "exchange_id", "captured_at", "record_count"].map(Alias::new))
		.from(Alias::new(ExternalAgentExchange::table_name()))
		.and_where(Expr::col("tenant").eq(Expr::value(tenant)))
		.and_where(Expr::col("run_id").eq(Expr::value(run)))
		.order_by(Alias::new("id"), Order::Desc)
		.limit(PAGE_SIZE + 1);
	if let Some(before) = before {
		select.and_where(Expr::col("id").lt(Expr::value(before)));
	}
	let mut rows = native::query(&select.to_string(PostgresQueryBuilder))
		.fetch_all(&mut **tx)
		.await?;
	let next_before = if rows.len() > PAGE_SIZE as usize {
		rows.pop();
		Some(rows.last().expect("nonempty history page").try_get("id")?)
	} else {
		None
	};
	let exchanges = rows
		.into_iter()
		.map(|row| {
			Ok(Exchange {
				exchange_id: row.try_get("exchange_id")?,
				captured_at: row.try_get("captured_at")?,
				record_count: row.try_get("record_count")?,
			})
		})
		.collect::<Result<_>>()?;
	Ok(Page {
		exchanges,
		next_before,
	})
}

pub(crate) async fn get(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	exchange: Uuid,
) -> Result<Report> {
	let payload = native::query_scalar::<String>(
		&Query::select()
			.column(Alias::new("records"))
			.from(Alias::new(ExternalAgentExchange::table_name()))
			.and_where(Expr::col("tenant").eq(Expr::value(tenant)))
			.and_where(Expr::col("run_id").eq(Expr::value(run)))
			.and_where(Expr::col("exchange_id").eq(Expr::value(exchange)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **tx)
	.await?
	.ok_or_else(|| Error::NotFound("ACP history report".into()))?;
	Ok(Report {
		records: serde_json::from_str(&payload)?,
	})
}

pub(crate) async fn capture(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	exchange: Uuid,
	records: Vec<serde_json::Value>,
) -> Result<()> {
	let report: Report = serde_json::from_value(serde_json::json!({"records": records}))?;
	report.validate()?;
	insert(tx, tenant, run, exchange, &report).await
}

pub(crate) async fn insert(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	exchange: Uuid,
	report: &Report,
) -> Result<()> {
	let payload = serde_json::to_string(&report.records)?;
	let count = i32::try_from(report.records.len())
		.map_err(|_| Error::Invalid("too many ACP records".into()))?;
	let (sql, values) = Query::insert()
		.into_table(Alias::new(ExternalAgentExchange::table_name()))
		.columns(
			[
				"id",
				"tenant",
				"run_id",
				"exchange_id",
				"captured_at",
				"record_count",
				"records",
			]
			.map(Alias::new),
		)
		.values_panic([
			IntoValue::into_value(Uuid::now_v7()),
			IntoValue::into_value(tenant),
			IntoValue::into_value(run),
			IntoValue::into_value(exchange),
			IntoValue::into_value(chrono::Utc::now()),
			IntoValue::into_value(count),
			IntoValue::into_value(payload),
		])
		.on_conflict(
			OnConflict::columns(["tenant", "run_id", "exchange_id"].map(Alias::new))
				.do_nothing()
				.to_owned(),
		)
		.build(PostgresQueryBuilder);
	let inserted = TransactionExecutor::execute(tx, &sql, convert_values(values)).await?;
	if inserted.rows_affected == 0
		&& get(tx, tenant, run, exchange).await?.records != report.records
	{
		return Err(Error::Conflict(
			"ACP history report differs from the saved exchange".into(),
		));
	}
	Ok(())
}
