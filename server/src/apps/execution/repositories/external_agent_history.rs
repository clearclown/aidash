//! Immutable, paged ACP reports. The service holds the execution's access transaction.

use reinhardt::db::{
	backends::TransactionExecutor,
	orm::{Model, execution::convert_values},
};
use reinhardt::query::{
	Alias, BinOper, Condition, Expr, ExprTrait, IntoIden, IntoValue, JoinType, LockType,
	OnConflict, Order, PostgresQueryBuilder, Query, QueryStatementBuilder, SimpleExpr, TableRef,
	types::PgBinOper,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::super::{
	models::external_agent_history::ExternalAgentExchange,
	serializers::external_agent_history::{Exchange, ExchangeDetail, Page, Record, Report},
};
use crate::{Error, Result, database::native};

const PAGE_SIZE: u64 = 25;

/// Findings tied to the precise bytes published from the original delegation.
pub(crate) async fn correction_findings(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	digests: &[&str],
) -> Result<Vec<Value>> {
	let mut matches = Condition::any();
	for digest in digests {
		matches = matches.add(Expr::col("result").binary(
			BinOper::PgOperator(PgBinOper::Contains),
			Expr::value(json!({"artifacts":[{"digest":digest}]})),
		));
	}
	let query = Query::select()
		.column("id")
		.from("core_operations")
		.and_where(Expr::col("tenant").eq(Expr::value(tenant)))
		.and_where(Expr::col("run_id").eq(Expr::value(run)))
		.and_where(Expr::col("kind").eq(aidash_domain::external_agent::TOOL))
		.cond_where(matches)
		.order_by(Alias::new("created_at"), Order::Desc)
		.limit(4)
		.to_string(PostgresQueryBuilder);
	let mut notes = Vec::new();
	for exchange in native::query_scalar::<Uuid>(&query)
		.scalar_all(&mut **tx)
		.await?
	{
		match get(tx, tenant, run, exchange).await {
			Ok(report) => {
				if let Some(findings) = report.findings {
					for finding in findings.items.into_iter().take(4) {
						notes.push(json!({"run_id":run,"exchange_id":exchange,"finding":finding}));
					}
				}
			}
			Err(Error::NotFound(_)) => {}
			Err(error) => return Err(error),
		}
	}
	Ok(notes)
}

pub(crate) async fn page(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	before: Option<Uuid>,
) -> Result<Page> {
	let history = Alias::new("history");
	let operation = Alias::new("operation");
	let column = |name: &str| Expr::col((history.clone(), Alias::new(name)));
	let op = |name: &str| Expr::col((operation.clone(), Alias::new(name)));
	let op_field = |column: &str, path: &[&str]| {
		let args = std::iter::once(op(column).into())
			.chain(path.iter().map(|key| Expr::value((*key).to_owned()).into()))
			.collect();
		SimpleExpr::FunctionCall("jsonb_extract_path_text".into_iden(), args)
	};
	let is_replay =
		op_field("result", &["recovered_exchange_id"]).eq(column("exchange_id").cast_as_text());
	let mut select = Query::select();
	select
		.expr(column("id"))
		.expr(column("exchange_id"))
		.expr(column("captured_at"))
		.expr(column("record_count"))
		.expr_as(op_field("input", &["delegation_id"]), "delegation_id")
		.expr_as(
			op_field("input", &["continuation_of"]),
			"previous_exchange_id",
		)
		.expr_as(op_field("input", &["job", "harness"]), "harness")
		.expr_as(op_field("result", &["status"]), "status")
		.expr_as(op_field("result", &["model"]), "model")
		.expr_as(op_field("result", &["agent_version"]), "adapter_version")
		.expr_as(op_field("result", &["stop_reason"]), "stop_reason")
		.expr_as(
			op_field("result", &["turn_observation", "first_response_ms"]),
			"first_response_ms",
		)
		.expr_as(
			op_field("result", &["turn_observation", "turn_ms"]),
			"turn_ms",
		)
		.expr_as(
			op_field("result", &["history_recovery"]),
			"history_recovery",
		)
		.expr_as(op("id"), "operation_id")
		.expr_as(is_replay.clone(), "recovered")
		.from_as(
			Alias::new(ExternalAgentExchange::table_name()),
			history.clone(),
		)
		.join(
			JoinType::LeftJoin,
			TableRef::table_alias(Alias::new("core_operations"), operation.clone()),
			op("id")
				.eq(column("exchange_id"))
				.or(is_replay)
				.and(op("run_id").eq(column("run_id")))
				.and(op("tenant").eq(column("tenant")))
				.and(op("kind").eq(aidash_domain::external_agent::TOOL)),
		)
		.and_where(column("tenant").eq(Expr::value(tenant)))
		.and_where(column("run_id").eq(Expr::value(run)))
		.order_by_expr(column("id"), Order::Desc)
		.limit(PAGE_SIZE + 1);
	if let Some(before) = before {
		select.and_where(column("id").lt(Expr::value(before)));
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
			let delegation: Option<String> = row.try_get("delegation_id")?;
			let previous: Option<String> = row.try_get("previous_exchange_id")?;
			let operation_id: Option<Uuid> = row.try_get("operation_id")?;
			let recovered = row
				.try_get::<Option<bool>>("recovered")?
				.unwrap_or_default();
			let live_duration = |field: &str| -> Result<Option<u64>> {
				if recovered {
					return Ok(None);
				}
				Ok(row
					.try_get::<Option<String>>(field)?
					.and_then(|value| value.parse().ok()))
			};
			Ok(Exchange {
				exchange_id: row.try_get("exchange_id")?,
				captured_at: row.try_get("captured_at")?,
				record_count: row.try_get("record_count")?,
				delegation_id: delegation
					.and_then(|value| Uuid::parse_str(&value).ok())
					.or(operation_id),
				previous_exchange_id: if recovered {
					operation_id
				} else {
					previous.and_then(|value| Uuid::parse_str(&value).ok())
				},
				harness: row.try_get("harness")?,
				status: row.try_get("status")?,
				history_recovery: row.try_get("history_recovery")?,
				model: row.try_get("model")?,
				adapter_version: row.try_get("adapter_version")?,
				stop_reason: if recovered {
					None
				} else {
					row.try_get("stop_reason")?
				},
				first_response_ms: live_duration("first_response_ms")?,
				turn_ms: live_duration("turn_ms")?,
				recovered,
			})
		})
		.collect::<Result<_>>()?;
	Ok(Page {
		exchanges,
		next_before,
	})
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum StoredReport {
	Detailed(ExchangeDetail),
	Original(Vec<Record>),
}

pub(crate) async fn get(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	exchange: Uuid,
) -> Result<ExchangeDetail> {
	load(tx, tenant, run, exchange, false).await
}

async fn load(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	exchange: Uuid,
	lock: bool,
) -> Result<ExchangeDetail> {
	let mut query = Query::select();
	query
		.column(Alias::new("records"))
		.from(Alias::new(ExternalAgentExchange::table_name()))
		.and_where(Expr::col("tenant").eq(Expr::value(tenant)))
		.and_where(Expr::col("run_id").eq(Expr::value(run)))
		.and_where(Expr::col("exchange_id").eq(Expr::value(exchange)));
	if lock {
		query.lock(LockType::Update);
	}
	let payload = native::query_scalar::<String>(&query.to_string(PostgresQueryBuilder))
		.scalar_optional(&mut **tx)
		.await?
		.ok_or_else(|| Error::NotFound("ACP history report".into()))?;
	Ok(match serde_json::from_str(&payload)? {
		StoredReport::Detailed(report) => report,
		StoredReport::Original(records) => ExchangeDetail {
			records,
			findings: None,
		},
	})
}

pub(crate) fn findings_input(
	report: ExchangeDetail,
) -> aidash_application::ports::execution::ExternalAgentFindingsInput {
	aidash_application::ports::execution::ExternalAgentFindingsInput {
		saved: report.findings,
		evidence: aidash_application::external_agent::findings::evidence(
			report
				.records
				.iter()
				.map(|record| (record.sequence, record.method.as_str(), &record.payload)),
		),
	}
}

pub(crate) async fn save_findings(
	tx: &mut native::Transaction,
	tenant: &str,
	run: Uuid,
	exchange: Uuid,
	findings: aidash_application::external_agent::findings::Findings,
) -> Result<aidash_application::external_agent::findings::Findings> {
	let mut report = load(tx, tenant, run, exchange, true).await?;
	if let Some(saved) = report.findings {
		return Ok(saved);
	}
	let evidence = aidash_application::external_agent::findings::evidence(
		report
			.records
			.iter()
			.map(|record| (record.sequence, record.method.as_str(), &record.payload)),
	);
	let checked = findings.checked(&evidence)?;
	report.findings = Some(checked.clone());
	let payload = serde_json::to_string(&report)?;
	let (sql, values) = Query::update()
		.table(Alias::new(ExternalAgentExchange::table_name()))
		.value(Alias::new("records"), payload)
		.and_where(Expr::col("tenant").eq(Expr::value(tenant)))
		.and_where(Expr::col("run_id").eq(Expr::value(run)))
		.and_where(Expr::col("exchange_id").eq(Expr::value(exchange)))
		.build(PostgresQueryBuilder);
	TransactionExecutor::execute(tx, &sql, convert_values(values)).await?;
	Ok(checked)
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
