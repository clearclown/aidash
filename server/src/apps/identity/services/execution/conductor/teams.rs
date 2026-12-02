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
	pub links: BTreeMap<String, Uuid>,
	work: Work,
	conductor: Option<Uuid>,
	receipts: BTreeMap<String, Value>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Member {
	pub task: Uuid,
	pub run: Uuid,
	pub allowance: Allowance,
	agent: EntityRef,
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
		deliver(access, f, &state, run, key, notices).await?;
		let result = json!({"team_wait":true,"wait_seconds":3600});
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
		let old = management
			.lock(state.subnode)
			.await?
			.ok_or(Error::Forbidden)?;
		runtime = state.runtime;
		for (id, member) in &runtime.members {
			if team.get(id).is_none_or(|new| new.agent != member.agent)
				&& runtime.work.unfinished(id)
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
		if old.state == aidash_domain::subnodes::State::Active && !runtime.members.is_empty() {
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
	let node_address = format!("{}/{}", management.access.node_id, run.node);
	let subnode = if let Some(old) = existing {
		old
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
		aidash_application::subnodes::create(&mut creation, &run.metadata(), key, &create).await?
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
		let child = management
			.task_for(
				&subnode,
				&t.agent,
				&run.metadata(),
				&format!("{key}:{id}"),
				&id,
				&instruction,
				None,
				t.model,
			)
			.await?;
		let receiver: Uuid = native::query_scalar(
			&Query::select()
				.column(Alias::new("id"))
				.from(Alias::new("task_executions"))
				.and_where(Expr::col("task_id").eq(Expr::value(child)))
				.to_string(PostgresQueryBuilder),
		)
		.scalar_one(&mut **management.access.tx)
		.await?;
		park(management.access, receiver).await?;
		members.insert(
			id,
			Member {
				task: child,
				run: receiver,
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
		subnode: subnode.id,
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

async fn deliver(
	access: &mut Access,
	f: &Federation,
	state: &Saved,
	sender: &Run,
	key: &str,
	notices: Vec<Notice>,
) -> Result<()> {
	for (i, notice) in notices.into_iter().enumerate() {
		let id = match &notice.recipient {
			Some(who) => state.runtime.members.get(who).ok_or(Error::Forbidden)?.run,
			None => state.runtime.conductor.ok_or(Error::Forbidden)?,
		};
		let receiver = RunInput::locked_run(&mut **access.tx, id).await?;
		let limit = f.run_message_limit(&receiver).await?;
		let content = notice.messages.join("\n\n");
		let key = format!("team-notice:{}:{key}:{i}", sender.id);
		let source = receiver.thread_id;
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
		RunInput::team_message(
			&mut **access.tx,
			f.config.deployment.as_str(),
			id,
			&message,
			&key,
			limit,
		)
		.await?;
		crate::store::Store::insert_output_in(
			&mut access.tx,
			sender.id,
			source,
			"message",
			message.id,
		)
		.await?;
		crate::apps::identity::models::AuthorizationRunRead::record_sources(
			&mut **access.tx,
			id,
			source,
			&[("message".into(), message.id)],
		)
		.await?;
	}
	Ok(())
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
			m.run == run.id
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
	let notices = match op {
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
			let receiver = state
				.runtime
				.members
				.get(&member)
				.ok_or(Error::Forbidden)?
				.run;
			crate::apps::identity::models::AuthorizationRunRead::record_sources(
				&mut **access.tx,
				receiver,
				thread,
				&[("message".into(), message.id)],
			)
			.await?;
		}
	}
	deliver(access, f, &state, run, &key, notices).await?;
	let result = if matches!(op, "ask" | "pass" | "work_return") {
		json!({"team_wait":true,"wait_seconds":3600})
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
