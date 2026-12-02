//! Replay pages use the event sequence as their cursor. Every Frame is
//! projected under the current reader's lease, including historical members.
use super::topology::{CardTopology, Conductor, Participant, State, TeamDocument};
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
		conductor: conducted.then(|| Conductor {
			model: None,
			state: State::Awake,
			goal: super::goals::Detail {
				goal: None,
				edits: vec![],
				verdicts: vec![],
			},
			cost_nanocredits: None,
		}),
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
	at: DateTime<Utc>,
	conducted: bool,
) -> Result<CardTopology> {
	let mut frame = initial(conducted);
	if let Some(conductor) = &mut frame.conductor {
		let root: Option<aidash_domain::Task> = crate::database::query_as(
			&Query::select()
				.column(ColumnRef::Asterisk)
				.from(Alias::new("tasks"))
				.and_where(Expr::col("thread_id").eq(Expr::value(id)))
				.and_where(Expr::col("parent_id").is_null())
				.and_where(Expr::col("created_at").lte(Expr::value(at)))
				.order_by(Alias::new("created_at"), Order::Desc)
				.limit(1)
				.to_string(PostgresQueryBuilder),
		)
		.fetch_optional(&mut **access.tx)
		.await?;
		if let Some(task) = root
			&& access.task_visible(&task).await?
		{
			conductor.model = task.task_model.clone();
			let mut goal = super::goals::detail(&mut **access.tx, &task).await?;
			goal.edits.retain(|e| e.edited_at <= at);
			goal.verdicts.retain(|v| v.judged_at <= at);
			goal.goal = goal.edits.last().and_then(|e| e.goal.clone());
			conductor.goal = goal;
			let event: Option<Event> = crate::database::query_as(
				&Query::select()
					.column(ColumnRef::Asterisk)
					.from(Alias::new("events"))
					.and_where(Expr::col("thread_id").eq(Expr::value(id)))
					.and_where(Expr::col("sequence").lte(sequence))
					.and_where(Expr::cust("data ->> 'task_id'").eq(task.id.to_string()))
					.and_where(Expr::cust("data ->> 'phase'").is_not_null())
					.order_by(Alias::new("sequence"), Order::Desc)
					.limit(1)
					.to_string(PostgresQueryBuilder),
			)
			.fetch_optional(&mut **access.tx)
			.await?;
			if let Some(e) = event
				&& access.event_visible(&e).await?
			{
				conductor.state = member_state(e.data["phase"].as_str().unwrap_or(""), &e.kind);
			}
		}
	}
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
	if let Some(links) = update["links"].as_object() {
		for (name, value) in links {
			if let Some(id) = value.as_str().and_then(|s| s.parse::<Uuid>().ok())
				&& access.allowed(id, "thread.read").await?
			{
				frame.thread_ids.insert(name.clone(), id);
			}
		}
	}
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
		if !access.allowed(source, "thread.read").await? {
			continue;
		}
		// Person-authored edits are authorized by their message below. Other
		// events inherit the run and its recorded sources.
		let person_edit = event.kind == "topology.requested"
			&& event.data["run_id"].is_null()
			&& event.data["message_id"].is_string();
		if !person_edit && !access.event_visible(&event).await? {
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
		let snapshot = frame(access, id, event.sequence, event.created_at, conducted).await?;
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
		let request = if kind == "topology_update" {
			if let Some(request_id) = event.data["request"]
				.as_str()
				.and_then(|v| v.parse::<Uuid>().ok())
			{
				crate::authorization::execution::conductor::teams::request_message(
					access, id, request_id,
				)
				.await?
				.map(|message| message.content)
			} else {
				None
			}
		} else {
			event.data["reason"].as_str().map(str::to_owned)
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
			request,
			reasons,
			snapshot,
		});
	}
	Ok(HistoryPage {
		started_at: thread.created_at,
		initial: frame(access, id, 0, thread.created_at, conducted).await?,
		events: marks,
		next_cursor,
	})
}
