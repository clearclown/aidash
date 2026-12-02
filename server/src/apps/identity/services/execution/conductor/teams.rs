//! Conductor-owned team state. A root lock covers document replacement,
//! routing, publication and admission to the receivers' input ledgers.
use super::*;
use crate::apps::execution::models::RunInput;
use crate::apps::workspaces::models::Message;
use aidash_domain::{
	Task,
	topology::team::{Notice, Work},
};
use reinhardt::query::LockType;

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Runtime {
	pub members: BTreeMap<String, Member>,
	#[serde(default)]
	pub node_tasks: BTreeMap<Uuid, String>,
	pub links: BTreeMap<String, Uuid>,
	work: Work,
	conductor: Option<Uuid>,
	receipts: BTreeMap<String, Value>,
}

impl Runtime {
	pub(super) fn is_team(&self) -> bool {
		self.conductor.is_some()
	}
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Member {
	pub task: Uuid,
	pub run: Option<Uuid>,
	#[serde(default)]
	pending: Vec<(Uuid, String)>,
	pub allowance: Allowance,
	pub(super) agent: EntityRef,
}

async fn persist(access: &mut Access, root: Uuid, state: &Saved) -> Result<()> {
	native::query(
		&Query::update()
			.table(Alias::new("threads"))
			.value(Alias::new("topology"), serde_json::to_value(state)?)
			.and_where(Expr::col("id").eq(Expr::value(root)))
			.to_string(PostgresQueryBuilder),
	)
	.execute(&mut **access.tx)
	.await?;
	Ok(())
}

async fn lock_root(access: &mut Access, root: Uuid) -> Result<()> {
	native::query(
		&Query::select()
			.column(Alias::new("id"))
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(root)))
			.and_where(Expr::col("deleted_at").is_null())
			.and_where(Expr::col("closed_at").is_null())
			.and_where(Expr::col("archived_at").is_null())
			.lock(LockType::NoKeyUpdate)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_one(&mut **access.tx)
	.await?;
	Ok(())
}

async fn link(access: &mut Access, f: &Federation, run: &Run, name: &str) -> Result<Uuid> {
	let id = Uuid::new_v4();
	let tenant = access.identity.tenant.clone();
	let subject = access.identity.subject.clone();
	let scratch = crate::apps::workspaces::repositories::scratch::default_space_id(
		&mut **access.tx,
		&tenant,
		run.node.as_str(),
	)
	.await?;
	f.store
		.create_thread_in(
			&mut access.tx,
			crate::store::ThreadInsert {
				id,
				tenant: &tenant,
				node: &run.node,
				title: name,
				scratch_space_id: scratch,
				created_by: &subject,
				card_thread_id: Some(run.thread_id),
			},
		)
		.await?;
	f.store
		.record_thread_tenant_in(&mut access.tx, id, &tenant, &subject)
		.await?;
	Ok(id)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn conduct(
	access: &mut Access,
	f: &Federation,
	run: &Run,
	task: &Task,
	doc: Topology,
	team: BTreeMap<String, Team>,
	_previous: Option<Saved>,
	op: &str,
	input: &Value,
	key: &str,
) -> Result<Value> {
	lock_root(access, run.thread_id).await?;
	let previous = saved(access, run.thread_id).await?;
	if let Some(result) = previous.as_ref().and_then(|s| s.runtime.receipts.get(key)) {
		return Ok(result.clone());
	}
	if op == "work_handoff" {
		let mut state = previous.ok_or(Error::Forbidden)?;
		let text = content(input, "instruction")?;
		let notices = state
			.runtime
			.work
			.handoff(&state.document, text)
			.map_err(refusal)?;
		let dispatch = deliver(access, f, &mut state, run, task, key, notices).await?;
		let result = json!({"team_wait":true,"wait_seconds":3600,"dispatch":dispatch});
		state.runtime.receipts.insert(key.into(), result.clone());
		persist(access, run.thread_id, &state).await?;
		return Ok(result);
	}
	if op != "topology_apply" {
		return Err(Error::Forbidden);
	}
	let revision = previous.as_ref().map_or(0, |s| s.revision);
	if input.get("revision").and_then(Value::as_i64).unwrap_or(0) != revision {
		return Err(Error::Conflict("The Topology revision changed.".into()));
	}
	let participants: BTreeMap<_, _> = team
		.values()
		.map(|t| {
			(
				format!("{}@{}", t.agent.id, t.agent.version),
				t.agent.clone(),
			)
		})
		.collect();
	let mut runtime = Runtime::default();
	let mut management = Management {
		draft: None,
		access,
		federation: f,
		creator_authority: Allowance::default(),
		candidate_authority: Some(Allowance::default()),
		message_limit: 0,
	};
	let node = management.access.node_resource(&run.node).await?;
	management
		.access
		.require(
			&node,
			aidash_domain::identity::tenant_administration::SUBNODE_CREATE,
		)
		.await?;
	let mut existing = None;
	if let Some(state) = previous {
		runtime = state.runtime;
		for seat in &state.document.participants {
			if let Participant::Node { id, node, .. } = seat
				&& runtime.work.unfinished(id)
				&& !doc.participants.iter().any(
					|p| matches!(p,Participant::Node{id:next,node:target,..} if next==id && target==node),
				) {
				return Err(Error::Conflict(
					"A Node with unfinished work cannot be replaced.".into(),
				));
			}
		}
		if let Some(old_id) = state.subnode {
			let old = management.lock(old_id).await?.ok_or(Error::Forbidden)?;

			for (id, member) in &runtime.members {
				if team.get(id).is_none_or(|new| new.agent != member.agent)
					&& (runtime.work.unfinished(id) || member.run.is_none())
				{
					return Err(Error::Conflict(
						"A Participant with unfinished work cannot be removed.".into(),
					));
				}
			}
			if runtime.members.is_empty()
				&& let Some(leader) = old.leader.as_ref()
				&& management.member_has_active_work(&old, leader).await?
			{
				return Err(Error::Conflict(
					"Finish the current one-Agent hand-over before replacing its team.".into(),
				));
			}
			if old.state == aidash_domain::subnodes::State::Active
				&& !runtime.members.is_empty()
				&& !participants.is_empty()
			{
				for agent in participants.values() {
					if !old
						.members
						.iter()
						.any(|m| m.agent_id == agent.id && m.agent_version == agent.version)
					{
						management.add_member(&old, agent, run.id).await?;
					}
				}
				existing = Some(old);
			} else if old.state == aidash_domain::subnodes::State::Active {
				aidash_application::subnodes::dissolve(&mut management, &run.metadata(), old.id)
					.await?;
			}
		}
	}
	let node_address = format!("{}/{}", management.access.node_id, run.node);
	let subnode = if participants.is_empty() {
		None
	} else if let Some(old) = existing {
		Some(old)
	} else {
		let create = Create {
			leader: None,
			members: participants.values().cloned().collect(),
			allowance: Allowance::default(),
			title: Some(task.title.clone()),
		};
		let mut creation = Creation {
			access: &mut *management.access,
			federation: f,
			node_address,
			creator_authority: Allowance::default(),
			members: participants
				.keys()
				.map(|k| (k.clone(), Allowance::default()))
				.collect(),
		};
		Some(
			aidash_application::subnodes::create(&mut creation, &run.metadata(), key, &create)
				.await?,
		)
	};
	let subjects = management.access.subjects.clone();
	let mut members = BTreeMap::new();
	for (id, t) in team {
		if let Some(mut m) = runtime.members.remove(&id).filter(|m| m.agent == t.agent) {
			m.allowance = t.allowance;
			members.insert(id, m);
			continue;
		}
		management.access.subjects = subjects.clone();
		let instruction = format!(
			"Your Participant id is {id}. {}\nUse ask for a declared question, pass to hand work on, and work_return to answer. Your Topology is {}.",
			t.role,
			serde_json::to_string(&doc)?
		);
		management.draft = t.draft;
		let child = management
			.task_for(
				subnode.as_ref().ok_or(Error::Forbidden)?,
				&t.agent,
				&run.metadata(),
				&format!("{key}:{id}"),
				&id,
				&instruction,
				None,
				t.model,
			)
			.await?;
		let receiver: Option<Uuid> = native::query_scalar(
			&Query::select()
				.column(Alias::new("id"))
				.from(Alias::new("task_executions"))
				.and_where(Expr::col("task_id").eq(Expr::value(child)))
				.to_string(PostgresQueryBuilder),
		)
		.scalar_optional(&mut **management.access.tx)
		.await?;
		if let Some(run) = receiver {
			park(management.access, run).await?;
		} else if management.draft.is_none() {
			return Err(Error::Forbidden);
		}
		members.insert(
			id,
			Member {
				task: child,
				run: receiver,
				pending: vec![],
				agent: t.agent,
				allowance: t.allowance,
			},
		);
	}
	management.access.subjects = subjects;
	runtime.members = members;
	let mut links = BTreeMap::new();
	for written in &doc.threads {
		let thread = match runtime.links.remove(&written.id) {
			Some(id) => id,
			None => link(management.access, f, run, &written.id).await?,
		};
		links.insert(written.id.clone(), thread);
	}
	for id in runtime.links.values() {
		native::query(
			&Query::update()
				.table(Alias::new("threads"))
				.value(Alias::new("closed_at"), chrono::Utc::now())
				.and_where(Expr::col("id").eq(Expr::value(*id)))
				.to_string(PostgresQueryBuilder),
		)
		.execute(&mut **management.access.tx)
		.await?;
	}
	runtime.links = links;
	runtime.conductor = Some(run.id);
	let result = json!({"revision":revision+1,"violations":[]});
	runtime.receipts.insert(key.into(), result.clone());
	let state = Saved {
		document: doc,
		revision: revision + 1,
		subnode: subnode.map(|s| s.id),
		draft_member: None,
		key: key.into(),
		runtime,
	};
	persist(management.access, run.thread_id, &state).await?;
	f.store
		.event(
			&mut management.access.tx,
			Some(run.thread_id),
			"topology.updated",
			json!({"revision":state.revision,"document":state.document,"runs":state.runtime.members.iter().map(|(id,m)|(id,m.run)).collect::<BTreeMap<_,_>>(),"request":input.get("request")}),
		)
		.await?;
	Ok(result)
}

fn refusal(reason: &str) -> Error {
	Error::Refused(reason.into())
}
fn content<'a>(input: &'a Value, key: &str) -> Result<&'a str> {
	input[key]
		.as_str()
		.filter(|s| !s.trim().is_empty())
		.ok_or_else(|| Error::Invalid(format!("A nonempty {key} is required.")))
}

async fn park(access: &mut Access, id: Uuid) -> Result<()> {
	use aidash_domain::run_state::{ReadyState, ResumeState, RunState, WaitingState};
	let waiting = RunState::Waiting(Box::new(WaitingState::TaskWait {
		wake_at: chrono::Utc::now() + chrono::Duration::hours(1),
		cursor: 0,
		resume: ResumeState::Ready(ReadyState {}),
	}));
	let mut run = RunInput::locked_run(&mut **access.tx, id).await?;
	run.state = waiting;
	run.recovery.team_wait = true;
	native::query(
		&Query::update()
			.table(Alias::new("task_executions"))
			.value(Alias::new("phase"), "WAITING")
			.value(Alias::new("pending"), run.stored_pending()?)
			.and_where(Expr::col("id").eq(Expr::value(id)))
			.to_string(PostgresQueryBuilder),
	)
	.execute(&mut **access.tx)
	.await?;
	Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn deliver(
	access: &mut Access,
	f: &Federation,
	state: &mut Saved,
	sender: &Run,
	root: &Task,
	key: &str,
	notices: Vec<Notice>,
) -> Result<Vec<Value>> {
	let mut dispatch = vec![];
	for (i, notice) in notices.into_iter().enumerate() {
		if let Some(who) = &notice.recipient
			&& let Some(Participant::Node { node, role, .. }) =
				state.document.participants.iter().find(|p| p.id() == who)
		{
			let target = aidash_domain::nodes::NodeAddress::parse(node)?;
			let request = format!("team-node:{}:{key}:{i}", sender.id);
			let (task, model) = nodes::handoff(
				access,
				f,
				sender,
				root,
				&target,
				&request,
				&notice.messages.join("\n\n"),
				role,
			)
			.await?;
			state.runtime.node_tasks.insert(task.id, who.clone());
			dispatch.push(json!({"task_id":task.id,"node":target,"model":model}));
			continue;
		}
		let (id, source) = match &notice.recipient {
			Some(who) => {
				let member = state.runtime.members.get(who).ok_or(Error::Forbidden)?;
				let task = goals::task(&mut **access.tx, member.task, false).await?;
				(member.run, task.thread_id)
			}
			None => {
				let id = state.runtime.conductor.ok_or(Error::Forbidden)?;
				let run = RunInput::locked_run(&mut **access.tx, id).await?;
				// An admitted Conductor uses its private receiving Card here.
				let source = if run.is_local(f.config.deployment.as_str()) {
					run.thread_id
				} else {
					crate::apps::workspaces::repositories::conducted::received_root(access, id)
						.await?
						.ok_or(Error::Forbidden)?
						.thread_id
				};
				(Some(id), source)
			}
		};
		let content = notice.messages.join("\n\n");
		let key = format!("team-notice:{}:{key}:{i}", sender.id);
		let (message, _) = Message::append_keyed(
			&mut **access.tx,
			source,
			&sender
				.metadata()
				.executor_subject(f.config.deployment.as_str()),
			&content,
			&key,
			Some(sender.id),
		)
		.await?;
		if let Some(id) = id {
			admit_notice(access, f, id, &message, &key).await?;
		} else {
			let member = notice
				.recipient
				.and_then(|who| state.runtime.members.get_mut(&who))
				.ok_or(Error::Forbidden)?;
			member.pending.push((message.id, key));
		}
		crate::store::Store::insert_output_in(
			&mut access.tx,
			sender.id,
			source,
			"message",
			message.id,
		)
		.await?;
	}
	Ok(dispatch)
}

pub(super) async fn participate(
	access: &mut Access,
	f: &Federation,
	run: &Run,
	op: &str,
	input: Value,
	key: &str,
) -> Result<Value> {
	let root: Option<Uuid> = native::query_scalar(
		&Query::select()
			.column(Alias::new("card_thread_id"))
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(run.thread_id)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(&mut **access.tx)
	.await?;
	let root = root.ok_or(Error::Forbidden)?;
	lock_root(access, root).await?;
	let mut state = saved(access, root).await?.ok_or(Error::Forbidden)?;
	let who = state
		.runtime
		.members
		.iter()
		.find(|(_, m)| {
			m.run == Some(run.id)
				&& m.task == run.task_id
				&& m.agent.id == run.agent_id
				&& m.agent.version == run.agent_version
		})
		.map(|(id, _)| id.clone())
		.ok_or(Error::Forbidden)?;
	let key = format!("{}:{key}", run.id);
	if let Some(result) = state.runtime.receipts.get(&key) {
		return Ok(result.clone());
	}
	let text = content(
		&input,
		if op == "topology_request" {
			"reason"
		} else {
			"content"
		},
	)?;
	if op == "work_return"
		&& let Some(question) = input.get("question")
	{
		return nodes::reply(access, run, question, text).await;
	}
	let written = input["thread"].as_str().unwrap_or("");
	let link = state.runtime.links.get(written).copied();
	let mut posts = BTreeMap::<Uuid, Vec<String>>::new();
	if op == "pass" {
		for to in state.runtime.work.pass_targets(&state.document, &who) {
			let written = state
				.document
				.threads
				.iter()
				.find(|l| l.pass.iter().any(|[a, b]| a == &who && b == &to))
				.ok_or(Error::Forbidden)?;
			let id = *state
				.runtime
				.links
				.get(&written.id)
				.ok_or(Error::Forbidden)?;
			posts.entry(id).or_default().push(to);
		}
	}
	let mut notices = match op {
		"ask" => state
			.runtime
			.work
			.ask(&state.document, &who, written, content(&input, "to")?, text)
			.map_err(refusal)?,
		"pass" => state
			.runtime
			.work
			.pass(&state.document, &who, text)
			.map_err(refusal)?,
		"work_return" => state
			.runtime
			.work
			.answer(&state.document, &who, text)
			.map_err(refusal)?,
		"write_note" => {
			let thread = state
				.document
				.threads
				.iter()
				.find(|l| l.id == written)
				.ok_or(Error::Forbidden)?;
			let named: Vec<String> =
				serde_json::from_value(input.get("named").cloned().unwrap_or_else(|| json!([])))?;
			aidash_domain::topology::team::note_recipients(thread, &who, &named)
				.map_err(refusal)?
				.into_iter()
				.map(|id| Notice {
					recipient: Some(id),
					messages: vec![text.into()],
				})
				.collect()
		}
		"topology_request" => vec![Notice {
			recipient: None,
			messages: vec![format!("Topology Request from {who}: {text}")],
		}],
		_ => return Err(Error::Forbidden),
	};
	if let Some(link) = link {
		let recipients = if op == "ask" {
			vec![content(&input, "to")?.into()]
		} else {
			notices.iter().filter_map(|n| n.recipient.clone()).collect()
		};
		posts.insert(link, recipients);
	}
	for (thread, members) in posts {
		let (message, _) = Message::append_keyed(
			&mut **access.tx,
			thread,
			&run.metadata()
				.executor_subject(f.config.deployment.as_str()),
			text,
			&format!("team-post:{key}:{thread}"),
			Some(run.id),
		)
		.await?;
		crate::store::Store::insert_output_in(
			&mut access.tx,
			run.id,
			thread,
			"message",
			message.id,
		)
		.await?;
		for member in members {
			let Some(receiver) = state.runtime.members.get(&member).and_then(|m| m.run) else {
				continue;
			};
			crate::apps::identity::models::AuthorizationRunRead::record_sources(
				&mut **access.tx,
				receiver,
				thread,
				&[("message".into(), message.id)],
			)
			.await?;
		}
	}
	if op == "write_note" {
		notices.retain(|n| {
			n.recipient
				.as_ref()
				.is_none_or(|id| state.runtime.members.contains_key(id))
		});
	}
	let task = crate::apps::workspaces::repositories::conducted::latest_root(access, root)
		.await?
		.ok_or(Error::Forbidden)?;
	let dispatch = deliver(access, f, &mut state, run, &task, &key, notices).await?;
	let result = if matches!(op, "ask" | "pass" | "work_return") {
		json!({"team_wait":true,"wait_seconds":3600,"dispatch":dispatch})
	} else {
		json!({"sent":true})
	};
	if op == "topology_request" {
		f.store
			.event(
				&mut access.tx,
				Some(root),
				"topology.requested",
				json!({"summary":format!("Request from {who}"),"reason":text,"run_id":run.id}),
			)
			.await?;
	}
	state.runtime.receipts.insert(key, result.clone());
	persist(access, root, &state).await?;
	Ok(result)
}

async fn admit_notice(
	access: &mut Access,
	f: &Federation,
	run: Uuid,
	message: &aidash_domain::Message,
	key: &str,
) -> Result<()> {
	let receiver = RunInput::locked_run(&mut **access.tx, run).await?;
	let limit = f.run_message_limit(&receiver).await?;
	RunInput::team_message(
		&mut **access.tx,
		f.config.deployment.as_str(),
		run,
		message,
		key,
		limit,
	)
	.await?;
	crate::apps::identity::models::AuthorizationRunRead::record_sources(
		&mut **access.tx,
		run,
		message.thread_id,
		&[("message".into(), message.id)],
	)
	.await?;
	Ok(())
}

/// Generation owns approval and quota. Bind the resulting Run and admit queued
/// team messages in the very transaction that delegates the approved Agent.
pub(crate) async fn generated(
	access: &mut Access,
	f: &Federation,
	task: Uuid,
	agent: &EntityRef,
) -> Result<()> {
	let child = goals::task(&mut **access.tx, task, false).await?;
	let root: Option<Uuid> = native::query_scalar(
		&Query::select()
			.column(Alias::new("card_thread_id"))
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(child.thread_id)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(&mut **access.tx)
	.await?;
	let Some(root) = root else { return Ok(()) };
	lock_root(access, root).await?;
	let Some(mut state) = saved(access, root).await? else {
		return Ok(());
	};
	let Some((_, member)) = state
		.runtime
		.members
		.iter_mut()
		.find(|(_, m)| m.task == task)
	else {
		return Ok(());
	};
	if &member.agent != agent {
		return Err(Error::Forbidden);
	}
	let id: Uuid = native::query_scalar(
		&Query::select()
			.column(Alias::new("id"))
			.from(Alias::new("task_executions"))
			.and_where(Expr::col("task_id").eq(Expr::value(task)))
			.and_where(Expr::col("agent_id").eq(agent.id.as_str()))
			.and_where(Expr::col("agent_version").eq(agent.version.as_str()))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(&mut **access.tx)
	.await?;
	if let Some(previous) = member.run {
		return if previous == id {
			Ok(())
		} else {
			Err(Error::Forbidden)
		};
	}
	park(access, id).await?;
	member.run = Some(id);
	for (message, key) in std::mem::take(&mut member.pending) {
		let message: aidash_domain::Message = crate::database::query_as(
			&Query::select()
				.column(reinhardt::query::ColumnRef::Asterisk)
				.from(Alias::new("messages"))
				.and_where(Expr::col("id").eq(Expr::value(message)))
				.and_where(Expr::col("thread_id").eq(Expr::value(child.thread_id)))
				.to_string(PostgresQueryBuilder),
		)
		.fetch_one(&mut **access.tx)
		.await?;
		admit_notice(access, f, id, &message, &key).await?;
	}
	persist(access, root, &state).await
}

/// Only a completed source child recorded for this exact asking Run can advance work.
pub(super) async fn settle(
	access: &mut Access,
	f: &Federation,
	run: &Run,
	task: Uuid,
) -> Result<Value> {
	let empty = || json!({});
	let asker = crate::apps::identity::repositories::remote_commands::humans::asking_run(
		&mut **access.tx,
		task,
	)
	.await?;
	if asker != Some(run.id) {
		return Ok(empty());
	}
	let child = goals::task(&mut **access.tx, task, false).await?;
	if child.thread_id != run.thread_id
		|| child.parent_id != Some(run.task_id)
		|| !child.status.is_terminal()
	{
		return Ok(empty());
	}
	let parent: Option<Uuid> = native::query_scalar(
		&Query::select()
			.column(Alias::new("card_thread_id"))
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(run.thread_id)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(&mut **access.tx)
	.await?;
	let root = parent.unwrap_or(run.thread_id);
	lock_root(access, root).await?;
	let Some(mut state) = saved(access, root).await? else {
		return Ok(empty());
	};
	let key = format!("node-result:{task}");
	if let Some(receipt) = state.runtime.receipts.get(&key) {
		return Ok(receipt.clone());
	}
	let Some(seat) = state.runtime.node_tasks.get(&task).cloned() else {
		return Ok(empty());
	};
	let message: Option<String> = native::query_scalar(
		&Query::select()
			.column(Alias::new("content"))
			.from(Alias::new("messages"))
			.and_where(Expr::col("thread_id").eq(Expr::value(child.thread_id)))
			.and_where(Expr::cust("completion ->> 'task_id'").eq(Expr::value(task.to_string())))
			.order_by(Alias::new("created_at"), reinhardt::query::Order::Desc)
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **access.tx)
	.await?;
	let text =
		message.unwrap_or_else(|| format!("Node work ended with status {:?}.", child.status));
	let notices = state
		.runtime
		.work
		.answer(&state.document, &seat, &text)
		.or_else(|_| state.runtime.work.pass(&state.document, &seat, &text))
		.map_err(refusal)?;
	let root_task = crate::apps::workspaces::repositories::conducted::latest_root(access, root)
		.await?
		.ok_or(Error::Forbidden)?;
	let dispatch = deliver(access, f, &mut state, run, &root_task, &key, notices).await?;
	let receipt = json!({"dispatch":dispatch});
	state.runtime.receipts.insert(key, receipt.clone());
	persist(access, root, &state).await?;
	Ok(receipt)
}
