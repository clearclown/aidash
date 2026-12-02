//! Replay pages use the event sequence as their cursor. Every Frame is
//! projected under the current reader's lease, including historical members.
use super::topology::{CardTopology, Participant, State, TeamDocument};
use crate::{Error, Result, authorization::access::Access, database::native};
use aidash_domain::{Event, RunMetadata, Thread};
use chrono::{DateTime, Utc};
use reinhardt::query::{
	Alias, ColumnRef, Expr, ExprTrait, Order, PostgresQueryBuilder, Query, QueryStatementBuilder,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Deserialize, JsonSchema)]
pub(crate) struct HistoryQuery {
	pub cursor: Option<i64>,
}
#[derive(Serialize, JsonSchema)]
pub(crate) struct HistoryPage {
	started_at: DateTime<Utc>,
	initial: CardTopology,
	events: Vec<Mark>,
	next_cursor: Option<String>,
}
#[derive(Serialize, JsonSchema)]
struct Mark {
	id: Uuid,
	at: DateTime<Utc>,
	kind: String,
	summary: String,
	request: Option<String>,
	reasons: Vec<String>,
	snapshot: CardTopology,
}

fn initial(conducted: bool) -> CardTopology {
	CardTopology {
		conducted,
		conductor: None,
		topology: None,
		participants: vec![],
		thread_ids: Default::default(),
		can_write: false,
	}
}
fn member_state(phase: &str, kind: &str) -> State {
	match phase {
		"FAILED" | "CANCELLED" => State::Failed,
		_ if kind.contains("human") || kind.contains("approval") => State::WaitingOnPerson,
		"WAITING" | "COMPLETED" => State::Asleep,
		_ => State::Awake,
	}
}

async fn frame(
	access: &mut Access,
	id: Uuid,
	sequence: i64,
	conducted: bool,
) -> Result<CardTopology> {
	let mut frame = initial(conducted);
	let update: Option<Value> = native::query_scalar(
		&Query::select()
			.column(Alias::new("data"))
			.from(Alias::new("events"))
			.and_where(Expr::col("thread_id").eq(Expr::value(id)))
			.and_where(Expr::col("kind").eq("topology.updated"))
			.and_where(Expr::col("sequence").lte(sequence))
			.order_by(Alias::new("sequence"), Order::Desc)
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **access.tx)
	.await?;
	let Some(update) = update else {
		return Ok(frame);
	};
	let doc: aidash_domain::topology::Topology =
		serde_json::from_value(update["document"].clone())?;
	for person in &doc.participants {
		let mut state = State::Asleep;
		if let Some(id) = update["runs"][person.id()]
			.as_str()
			.and_then(|s| s.parse::<Uuid>().ok())
		{
			let run: Option<RunMetadata> = crate::database::query_as(
				&Query::select()
					.column(ColumnRef::Asterisk)
					.from(Alias::new("task_executions"))
					.and_where(Expr::col("id").eq(Expr::value(id)))
					.to_string(PostgresQueryBuilder),
			)
			.fetch_optional(&mut **access.tx)
			.await?;
			if let Some(run) = run
				&& access.run_visible(&run).await?
			{
				let event: Option<Event> = crate::database::query_as(
					&Query::select()
						.column(ColumnRef::Asterisk)
						.from(Alias::new("events"))
						.and_where(Expr::col("thread_id").eq(Expr::value(run.thread_id)))
						.and_where(Expr::col("sequence").lte(sequence))
						.and_where(Expr::cust("data ->> 'run_id'").eq(id.to_string()))
						.and_where(Expr::cust("data ->> 'phase'").is_not_null())
						.order_by(Alias::new("sequence"), Order::Desc)
						.limit(1)
						.to_string(PostgresQueryBuilder),
				)
				.fetch_optional(&mut **access.tx)
				.await?;
				if let Some(event) = event
					&& access.event_visible(&event).await?
				{
					state = member_state(event.data["phase"].as_str().unwrap_or(""), &event.kind);
				}
			}
		}
		frame.participants.push(Participant {
			id: person.id().into(),
			state,
			current_work: None,
			cost_nanocredits: None,
		});
	}
	frame.topology = Some(TeamDocument {
		revision: update["revision"]
			.as_i64()
			.ok_or_else(|| Error::Invalid("missing historical revision".into()))?,
		document: doc,
	});
	Ok(frame)
}

pub(crate) async fn history(
	access: &mut Access,
	id: Uuid,
	query: HistoryQuery,
) -> Result<HistoryPage> {
	if !access.allowed(id, "thread.read").await? {
		return Err(Error::NotFound("Thread".into()));
	}
	let thread: Thread = crate::database::query_as(
		&Query::select()
			.column(ColumnRef::Asterisk)
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(id)))
			.to_string(PostgresQueryBuilder),
	)
	.fetch_one(&mut **access.tx)
	.await?;
	let conducted = access.thread(id).await?.attributes["conducted"] == true;
	if let Some(task) = super::conducted::latest_root(access, id).await?
		&& !access.task_visible(&task).await?
	{
		return Err(Error::NotFound("Thread".into()));
	}
	let children = Query::select()
		.column(Alias::new("id"))
		.from(Alias::new("threads"))
		.and_where(Expr::col("card_thread_id").eq(Expr::value(id)))
		.to_owned();
	let sql = Query::select()
		.column(ColumnRef::Asterisk)
		.from(Alias::new("events"))
		.and_where(
			Expr::col("thread_id")
				.eq(Expr::value(id))
				.or(Expr::col("thread_id").in_subquery(children)),
		)
		.and_where(
			Expr::col("kind")
				.is_in([
					"topology.updated",
					"topology.requested",
					"topology.verdict",
					"human.requested",
				])
				.or(Expr::col("kind")
					.like("execution.%")
					.and(Expr::cust("data ->> 'phase'").is_not_null())),
		)
		.and_where(Expr::col("sequence").gt(query.cursor.unwrap_or(0)))
		.order_by(Alias::new("sequence"), Order::Asc)
		.limit(51)
		.to_string(PostgresQueryBuilder);
	let mut events: Vec<Event> = crate::database::query_as(&sql)
		.fetch_all(&mut **access.tx)
		.await?;
	let more = events.len() > 50;
	events.truncate(50);
	let next_cursor = events
		.last()
		.filter(|_| more)
		.map(|e| e.sequence.to_string());
	let mut marks = vec![];
	for event in events {
		let Some(source) = event.thread_id else {
			continue;
		};
		if !access.allowed(source, "thread.read").await? || !access.event_visible(&event).await? {
			continue;
		}
		if let Some(message) = event.data["message_id"]
			.as_str()
			.and_then(|v| v.parse::<Uuid>().ok())
		{
			let msg: Option<aidash_domain::Message> = crate::database::query_as(
				&Query::select()
					.column(ColumnRef::Asterisk)
					.from(Alias::new("messages"))
					.and_where(Expr::col("id").eq(Expr::value(message)))
					.to_string(PostgresQueryBuilder),
			)
			.fetch_optional(&mut **access.tx)
			.await?;
			if let Some(msg) = msg {
				if !access.message_visible(&msg).await? {
					continue;
				}
			} else {
				continue;
			}
		}
		let kind = match event.kind.as_str() {
			"topology.updated" => "topology_update",
			"topology.requested" => "topology_request",
			"human.requested" => "question",
			"topology.verdict" => "verdict",
			_ if event.data["phase"] == "FAILED" => "failure",
			_ => "participant_state",
		};
		let snapshot = frame(access, id, event.sequence, conducted).await?;
		let reasons = if kind == "topology_update" {
			snapshot
				.topology
				.iter()
				.flat_map(|t| {
					std::iter::once(t.document.shape.why().to_owned())
						.chain(t.document.participants.iter().map(|p| p.why().to_owned()))
						.chain(t.document.threads.iter().map(|l| l.why.clone()))
						.chain(std::iter::once(t.document.why_entry_exit.clone()))
				})
				.collect()
		} else {
			vec![]
		};
		let summary = event.data["summary"]
			.as_str()
			.or_else(|| event.data["prompt"].as_str())
			.unwrap_or(&event.kind)
			.to_owned();
		marks.push(Mark {
			id: event.id,
			at: event.created_at,
			kind: kind.into(),
			summary,
			request: event.data["request"]
				.as_str()
				.or_else(|| event.data["reason"].as_str())
				.map(str::to_owned),
			reasons,
			snapshot,
		});
	}
	Ok(HistoryPage {
		started_at: thread.created_at,
		initial: initial(conducted),
		events: marks,
		next_cursor,
	})
}
