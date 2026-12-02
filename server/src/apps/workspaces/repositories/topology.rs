//! Card reads share one authorization transaction with the Thread snapshot.
use crate::{
	Error, Result,
	authorization::{access::Access, execution::conductor::saved},
	database::native,
};
use aidash_domain::{
	RunControl, RunMetadata, RunPhase, Task, TaskModel, TaskStatus, ThreadSnapshot,
};
use reinhardt::query::{
	Alias, ColumnRef, Expr, ExprTrait, Func, Order, PostgresQueryBuilder, Query,
	QueryStatementBuilder,
};
use schemars::JsonSchema;
use serde::Serialize;
use uuid::Uuid;

#[derive(Serialize, JsonSchema)]
pub(crate) struct ThreadDetail {
	#[serde(flatten)]
	pub snapshot: ThreadSnapshot,
	#[schemars(required)]
	pub card_number: Option<i64>,
	pub from_another_node: bool,
	pub conducted: bool,
}

pub(crate) async fn detail(access: &mut Access, snapshot: ThreadSnapshot) -> Result<ThreadDetail> {
	let row = native::query(
		&Query::select()
			.columns(["card_number", "conducted"].map(Alias::new))
			.expr_as(
				Expr::col("incoming_admission").is_not_null(),
				Alias::new("from_another_node"),
			)
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(snapshot.thread.id)))
			.to_string(PostgresQueryBuilder),
	)
	.fetch_one(&mut **access.tx)
	.await?;
	Ok(ThreadDetail {
		snapshot,
		card_number: row.try_get("card_number")?,
		from_another_node: row.try_get("from_another_node")?,
		conducted: row.try_get("conducted")?,
	})
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(rename = "ThreadParticipantState")]
pub(crate) enum State {
	Awake,
	Asleep,
	WaitingOnPerson,
	Failed,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "ThreadConductor")]
pub(crate) struct Conductor {
	pub model: Option<TaskModel>,
	pub state: State,
	pub cost_nanocredits: Option<i64>,
	pub goal: super::goals::Detail,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "ParticipantWork")]
pub(crate) struct Work {
	pub id: Uuid,
	pub title: String,
	pub status: TaskStatus,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "ThreadParticipant")]
pub(crate) struct Participant {
	pub id: String,
	pub state: State,
	pub current_work: Option<Work>,
	pub cost_nanocredits: Option<i64>,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "ThreadTopologyRevision")]
pub(crate) struct TeamDocument {
	pub revision: i64,
	pub document: aidash_domain::topology::Topology,
}

#[derive(Serialize, JsonSchema)]
#[schemars(rename = "ThreadCardTopology")]
pub(crate) struct CardTopology {
	pub conducted: bool,
	pub conductor: Option<Conductor>,
	pub topology: Option<TeamDocument>,
	pub participants: Vec<Participant>,
	pub thread_ids: std::collections::BTreeMap<String, Uuid>,
	pub can_write: bool,
}

pub(super) fn root_execution(task: Uuid) -> reinhardt::query::SimpleExpr {
	Expr::col("task_id")
		.eq(Expr::value(task))
		.or(Expr::col("id").in_subquery(
			Query::select()
				.column(Alias::new("incoming_admission"))
				.from(Alias::new("threads"))
				.and_where(
					Expr::col("id").in_subquery(
						Query::select()
							.column(Alias::new("thread_id"))
							.from(Alias::new("tasks"))
							.and_where(Expr::col("id").eq(Expr::value(task)))
							.and_where(Expr::col("parent_id").is_null())
							.to_owned(),
					),
				)
				.to_owned(),
		))
}
async fn runs(access: &mut Access, task: Uuid) -> Result<Vec<RunMetadata>> {
	let sql = Query::select()
		.column(ColumnRef::Asterisk)
		.from(Alias::new("task_executions"))
		.and_where(root_execution(task))
		.order_by(Alias::new("created_at"), Order::Desc)
		.order_by(Alias::new("id"), Order::Desc)
		.to_string(PostgresQueryBuilder);
	let mut readable = Vec::new();
	for run in crate::database::query_as::<RunMetadata>(&sql)
		.fetch_all(&mut **access.tx)
		.await?
	{
		if access.run_visible(&run).await? {
			readable.push(run);
		}
	}
	Ok(readable)
}

async fn state(access: &mut Access, run: Option<&RunMetadata>) -> Result<State> {
	let Some(run) = run else {
		return Ok(State::Asleep);
	};
	Ok(match run.phase {
		RunPhase::Failed | RunPhase::Cancelled => State::Failed,
		RunPhase::Waiting => {
			let waiting: bool = native::query_scalar(
				&Query::select()
					.expr(
						Expr::col("pending_human_request_id")
							.is_not_null()
							.or(super::kanban::approval_wait()),
					)
					.from(Alias::new("task_executions"))
					.and_where(Expr::col("id").eq(Expr::value(run.id)))
					.to_string(PostgresQueryBuilder),
			)
			.scalar_one(&mut **access.tx)
			.await?;
			if waiting {
				State::WaitingOnPerson
			} else {
				State::Asleep
			}
		}
		RunPhase::Completed => State::Asleep,
		_ if run.control == RunControl::Active => State::Awake,
		_ => State::Asleep,
	})
}

async fn cost(access: &mut Access, ids: Vec<Uuid>) -> Result<Option<i64>> {
	if ids.is_empty() {
		return Ok(Some(0));
	}
	let row = native::query(
		&Query::select()
			.expr_as(
				Func::count(Expr::col("attempt_id").into()),
				Alias::new("calls"),
			)
			.expr_as(
				Func::count(Expr::col("cost_nanocredits").into()),
				Alias::new("priced"),
			)
			.expr_as(
				Func::sum(Expr::col("cost_nanocredits").into()).cast_as("int8"),
				Alias::new("cost"),
			)
			.from(Alias::new("inference_usage"))
			.and_where(Expr::col("run_id").is_in(ids.into_iter().map(Expr::value)))
			.to_string(PostgresQueryBuilder),
	)
	.fetch_one(&mut **access.tx)
	.await?;
	let calls: i64 = row.try_get("calls")?;
	if calls == 0 {
		Ok(Some(0))
	} else if calls == row.try_get::<i64>("priced")? {
		Ok(row.try_get("cost")?)
	} else {
		Ok(None)
	}
}

pub(crate) async fn read(access: &mut Access, id: Uuid) -> Result<CardTopology> {
	let missing = || Error::NotFound("Thread".into());
	if !access
		.allowed(id, "thread.read")
		.await
		.map_err(|e| match e {
			Error::Forbidden => missing(),
			other => other,
		})? {
		return Err(missing());
	}
	let conducted: bool = native::query_scalar(
		&Query::select()
			.column(Alias::new("conducted"))
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(id)))
			.and_where(Expr::col("deleted_at").is_null())
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **access.tx)
	.await?
	.ok_or_else(missing)?;
	let mut card = CardTopology {
		conducted,
		conductor: None,
		topology: None,
		participants: vec![],
		thread_ids: Default::default(),
		can_write: access.allowed(id, "message.create").await?,
	};
	if !conducted {
		return Ok(card);
	}
	let task = super::conducted::latest_root(access, id)
		.await?
		.ok_or_else(missing)?;
	if !access.task_visible(&task).await? {
		return Err(missing());
	}
	let root_runs = runs(access, task.id).await?;
	card.conductor = Some(Conductor {
		model: task.task_model.clone(),
		goal: super::goals::detail(&mut **access.tx, &task).await?,
		state: state(access, root_runs.first()).await?,
		cost_nanocredits: cost(access, root_runs.iter().map(|r| r.id).collect()).await?,
	});
	if let Some(saved) = saved(access, id).await? {
		let team_thread: Uuid = native::query_scalar(
			&Query::select()
				.column(Alias::new("thread_id"))
				.from(Alias::new("subnodes"))
				.and_where(Expr::col("id").eq(Expr::value(saved.subnode.map(|s| s.0))))
				.to_string(PostgresQueryBuilder),
		)
		.scalar_optional(&mut **access.tx)
		.await?
		.unwrap_or(id);
		let tasks: Vec<Task> = crate::database::query_as(
			&Query::select()
				.column(ColumnRef::Asterisk)
				.from(Alias::new("tasks"))
				.and_where(
					Expr::col("thread_id")
						.eq(Expr::value(team_thread))
						.or(Expr::col("id")
							.is_in(saved.runtime.node_tasks.keys().copied().map(Expr::value))),
				)
				.order_by(Alias::new("created_at"), Order::Desc)
				.order_by(Alias::new("id"), Order::Desc)
				.to_string(PostgresQueryBuilder),
		)
		.fetch_all(&mut **access.tx)
		.await?;
		for (name, thread) in &saved.runtime.links {
			if access.allowed(*thread, "thread.read").await? {
				card.thread_ids.insert(name.clone(), *thread);
			}
		}
		for person in saved
			.document
			.participants
			.iter()
			.filter(|p| !matches!(p, aidash_domain::topology::Participant::Person { .. }))
		{
			let member = saved.runtime.members.get(person.id());
			let mut current = None;
			let mut latest_state = None;
			let mut ids = Vec::new();
			for task in
				tasks.iter().filter(
					|task| match (member, saved.runtime.node_tasks.get(&task.id)) {
						(Some(m), _) => m.task == task.id,
						(None, Some(id)) => id == person.id(),
						(None, None) => {
							saved.runtime.members.is_empty() && saved.runtime.node_tasks.is_empty()
						}
					},
				) {
				if (saved.subnode.is_some() || task.parent_id.is_some())
					&& access.task_visible(task).await?
				{
					let work = runs(access, task.id).await?;
					if latest_state.is_none() || (current.is_none() && !task.status.is_terminal()) {
						latest_state = Some(state(access, work.first()).await?);
					}
					if current.is_none() && !task.status.is_terminal() {
						current = Some(Work {
							id: task.id,
							title: task.title.clone(),
							status: task.status,
						});
					}
					ids.extend(work.into_iter().map(|r| r.id));
				}
			}

			card.participants.push(Participant {
				id: person.id().into(),
				state: latest_state.unwrap_or(State::Asleep),
				current_work: current,
				cost_nanocredits: cost(access, ids).await?,
			});
		}
		for p in &saved.document.participants {
			if let aidash_domain::topology::Participant::Person { id, person, .. } = p {
				let subject = if person == "requester" {
					task.created_by.as_str()
				} else {
					person.as_str()
				};
				let requests: Vec<aidash_domain::HumanRequest> = crate::database::query_as(
					&Query::select()
						.column(ColumnRef::Asterisk)
						.from(Alias::new("human_requests"))
						.and_where(
							Expr::col("thread_id")
								.is_in([Expr::value(task.thread_id), Expr::value(team_thread)]),
						)
						.and_where(Expr::col("participant_recipient").eq(subject))
						.and_where(Expr::col("response").is_null())
						.to_string(PostgresQueryBuilder),
				)
				.fetch_all(&mut **access.tx)
				.await?;
				let mut pending = false;
				for request in requests {
					if access.human_visible(&request).await? {
						pending = true;
						break;
					}
				}
				card.participants.push(Participant {
					id: id.clone(),
					state: if pending {
						State::WaitingOnPerson
					} else {
						State::Asleep
					},
					current_work: None,
					cost_nanocredits: Some(0),
				});
			}
		}
		card.topology = Some(TeamDocument {
			revision: saved.revision,
			document: saved.document,
		});
	}
	Ok(card)
}
