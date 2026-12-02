//! Conductor-owned team state. A root lock covers document replacement,
//! routing, publication and admission to the receivers' input ledgers.
use super::*;
use crate::apps::execution::models::RunInput;
use crate::apps::execution::models::subnodes::SubnodeOperationReceipt;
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
	pub(crate) work: Work,
	conductor: Option<Uuid>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Member {
	pub task: Uuid,
	pub run: Uuid,
	pub allowance: Allowance,
	agent: EntityRef,
	#[serde(default)]
	model: Option<TaskModel>,
}

async fn record_work(
	access: &mut Access,
	f: &Federation,
	state: &Saved,
	run: &Run,
	operation: &str,
) -> Result<()> {
	let held: Vec<_> = state
		.runtime
		.members
		.keys()
		.filter(|id| state.runtime.work.unfinished(id))
		.collect();
	f.store
		.event(
			&mut access.tx,
			Some(run.thread_id),
			"topology.work",
			json!({"revision":state.revision,"run_id":run.id,"held":held,"summary":operation}),
		)
		.await?;
	Ok(())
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

pub(super) async fn lock_root(access: &mut Access, root: Uuid) -> Result<()> {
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
	.fetch_optional(&mut **access.tx)
	.await?
	.ok_or_else(|| Error::Conflict("The Card is closed or unavailable.".into()))?;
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

async fn needs_restart(access: &mut Access, runtime: &Runtime) -> Result<bool> {
	if runtime.members.is_empty() {
		return Ok(false);
	}
	let terminal: Option<Uuid> = native::query_scalar(
		&Query::select()
			.column(Alias::new("id"))
			.from(Alias::new("task_executions"))
			.and_where(Expr::col("id").is_in(runtime.members.values().map(|m| Expr::value(m.run))))
			.and_where(
				Expr::col("phase")
					.is_in(["COMPLETED", "FAILED", "CANCELLED"])
					.or(Expr::col("control").eq("CANCELLED")),
			)
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **access.tx)
	.await?;
	Ok(terminal.is_some())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn conduct(
	access: &mut Access,
	f: &Federation,
	run: &Run,
	task: &Task,
	doc: Topology,
	team: BTreeMap<String, Team>,
	op: &str,
	input: &Value,
	key: &str,
) -> Result<Value> {
	let previous = saved(access, run.thread_id).await?;

	if op == "work_handoff" {
		let mut state = previous.ok_or(Error::Forbidden)?;
		if state.runtime.conductor != Some(run.id) || needs_restart(access, &state.runtime).await? {
			return Err(Error::Refused("A team execution ended. Reapply the current document and revision before handing work over again.".into()));
		}
		let text = content(input, "instruction")?;
		let notices = state
			.runtime
			.work
			.handoff(&state.document, text)
			.map_err(refusal)?;
		deliver(access, f, &state, run, key, notices, true).await?;
		let result = json!({"team_wait":true,"team_tasks":state.runtime.members.values().map(|m|m.task).collect::<Vec<_>>(),"wait_seconds":3600});
		persist(access, run.thread_id, &state).await?;
		record_work(access, f, &state, run, "Work handed to the Entry Points").await?;
		return super::record_receipt(access, run, op, input, key, result).await;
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
	let reasons = topology::team::change_reasons(previous.as_ref().map(|s| &s.document), &doc);
	let mut existing = None;
	if let Some(state) = previous {
		let mut old = management
			.lock(state.subnode)
			.await?
			.ok_or(Error::Forbidden)?;
		runtime = state.runtime;
		if old.state == aidash_domain::subnodes::State::Active
			&& old.leader.is_none()
			&& ((serde_json::to_value(&state.document)? == serde_json::to_value(&doc)?
				&& needs_restart(management.access, &runtime).await?)
				|| old.creator_run_id != run.id)
		{
			management
				.dissolve(&old, aidash_domain::subnodes::EndReason::Dissolved)
				.await?;
			old.state = aidash_domain::subnodes::State::Dissolved;
		}
		if old.state == aidash_domain::subnodes::State::Active {
			let mut removed = Vec::new();
			for (id, member) in &runtime.members {
				if team
					.get(id)
					.is_some_and(|new| new.agent == member.agent && new.model == member.model)
				{
					continue;
				}
				if runtime.work.unfinished(id) {
					return Err(Error::Conflict(
						"A Participant with unfinished work cannot be removed.".into(),
					));
				}
				removed.push(id.clone());
			}
			for id in removed {
				if let Some(member) = runtime.members.remove(&id) {
					f.store
						.control_in(
							&mut management.access.tx,
							member.run,
							aidash_domain::RunControlAction::Cancel,
						)
						.await?;
				}
			}
			if old.leader.is_none() {
				for member in &old.members {
					if !participants
						.values()
						.any(|a| a.id == member.agent_id && a.version == member.agent_version)
					{
						management
							.remove_member(
								&old,
								&EntityRef {
									id: member.agent_id.clone(),
									version: member.agent_version.clone(),
								},
							)
							.await?;
					}
				}
			}
		} else {
			let links = std::mem::take(&mut runtime.links);
			runtime = Runtime {
				links,
				..Runtime::default()
			};
		}
		if runtime.members.is_empty()
			&& let Some(leader) = old.leader.as_ref()
			&& management.member_has_active_work(&old, leader).await?
		{
			return Err(Error::Conflict(
				"Finish the current one-Agent hand-over before replacing its team.".into(),
			));
		}
		if old.state == aidash_domain::subnodes::State::Active && old.leader.is_none() {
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
	let mut updates = Vec::new();
	let document = serde_json::to_string(&doc)?;
	for (id, t) in team {
		if let Some(mut m) = runtime.members.remove(&id).filter(|m| m.agent == t.agent) {
			m.allowance = t.allowance;
			updates.push(Notice {
				recipient: Some(id.clone()),
				messages: vec![format!(
					"The team changed to revision {}. Your role is {}. The current Topology is {document}.",
					revision + 1,
					t.role
				)],
			});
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
				t.model.clone(),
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
		park(management.access, f, receiver).await?;
		members.insert(
			id,
			Member {
				task: child,
				run: receiver,
				agent: t.agent,
				model: t.model,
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
	let state = Saved {
		document: doc,
		revision: revision + 1,
		subnode: subnode.id,
		key: key.into(),
		runtime,
	};
	persist(management.access, run.thread_id, &state).await?;
	deliver(management.access, f, &state, run, key, updates, false).await?;
	f.store
		.event(
			&mut management.access.tx,
			Some(run.thread_id),
			"topology.updated",
			json!({"run_id":run.id, "links":state.runtime.links, "revision":state.revision,"reasons":reasons,"document":state.document,"runs":state.runtime.members.iter().map(|(id,m)|(id,m.run)).collect::<BTreeMap<_,_>>(),"request":input.get("request")}),
		)
		.await?;
	super::record_receipt(management.access, run, op, input, key, result).await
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

async fn park(access: &mut Access, f: &Federation, id: Uuid) -> Result<()> {
	use aidash_domain::run_state::{ReadyState, ResumeState, RunState, WaitingState};
	let waiting = RunState::Waiting(Box::new(WaitingState::TaskWait {
		wake_at: chrono::Utc::now() + chrono::Duration::hours(1),
		cursor: 0,
		resume: ResumeState::Ready(ReadyState {}),
	}));
	let mut run = RunInput::locked_run(&mut **access.tx, id).await?;
	run.state = waiting;
	run.recovery.team_wait = true;
	let observed = RunInput::for_run(&mut **access.tx, id)
		.await?
		.last()
		.map_or(run.observed_input_seq, |i| i.seq);
	native::query(
		&Query::update()
			.table(Alias::new("task_executions"))
			.value(Alias::new("phase"), "WAITING")
			.value(Alias::new("observed_input_seq"), observed)
			.value(Alias::new("pending"), run.stored_pending()?)
			.and_where(Expr::col("id").eq(Expr::value(id)))
			.to_string(PostgresQueryBuilder),
	)
	.execute(&mut **access.tx)
	.await?;
	f.store
		.run_event(
			&mut access.tx,
			id,
			Some(run.thread_id),
			"execution.waiting_for_team",
			json!({"run_id":id, "task_id":run.task_id,"phase":"WAITING"}),
		)
		.await?;
	Ok(())
}

/// A Router or Watcher has exactly one script invocation. The Duty's business
/// event reaches all Entry Points after the Router decides to start work.
pub(super) async fn start_script(
	access: &mut Access,
	f: &Federation,
	state: &Saved,
	run: &Run,
	description: &str,
	key: &str,
) -> Result<Value> {
	let entry = state
		.document
		.entry_points
		.first()
		.ok_or(Error::Forbidden)?;
	let task = state
		.runtime
		.members
		.get(entry)
		.ok_or(Error::Forbidden)?
		.task;
	let notice = Notice {
		recipient: Some(entry.clone()),
		messages: vec![description.to_owned()],
	};
	deliver(access, f, state, run, key, vec![notice], true).await?;
	Ok(json!({"task_id":task,"wait_seconds":3600}))
}

async fn deliver(
	access: &mut Access,
	f: &Federation,
	state: &Saved,
	sender: &Run,
	key: &str,
	notices: Vec<Notice>,
	wake: bool,
) -> Result<()> {
	for (i, notice) in notices.into_iter().enumerate() {
		let id = match &notice.recipient {
			Some(who) => state.runtime.members.get(who).ok_or(Error::Forbidden)?.run,
			None => state.runtime.conductor.ok_or(Error::Forbidden)?,
		};
		let receiver = RunInput::locked_run(&mut **access.tx, id).await?;
		let limit = f.run_message_limit(&receiver).await?;
		let content = notice.messages.join("\n\n");
		let prefix = if wake {
			aidash_domain::run_input::TEAM_NOTICE_PREFIX
		} else {
			aidash_domain::run_input::TEAM_CONTEXT_PREFIX
		};
		let key = format!("{prefix}{}:{key}:{i}", sender.id);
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
	let sub = native::query(
		&Query::select()
			.columns(["creator_run_id", "leader_agent_id", "leader_agent_version"].map(Alias::new))
			.from(Alias::new("subnodes"))
			.and_where(Expr::col("id").eq(Expr::value(state.subnode.0)))
			.and_where(Expr::col("thread_id").eq(Expr::value(run.thread_id)))
			.and_where(Expr::col("state").eq("active"))
			.to_string(PostgresQueryBuilder),
	)
	.fetch_optional(&mut **access.tx)
	.await?
	.ok_or(Error::Forbidden)?;
	let who = if state.runtime.members.is_empty() {
		if op != "topology_request"
			|| sub.try_get::<Option<String>>("leader_agent_id")?.as_deref()
				!= Some(run.agent_id.as_str())
			|| sub
				.try_get::<Option<String>>("leader_agent_version")?
				.as_deref() != Some(run.agent_version.as_str())
		{
			return Err(Error::Forbidden);
		}
		state.runtime.conductor = Some(sub.try_get("creator_run_id")?);
		state
			.document
			.participants
			.first()
			.ok_or(Error::Forbidden)?
			.id()
			.to_owned()
	} else {
		state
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
			.ok_or(Error::Forbidden)?
	};
	let key = format!("{}:{key}", run.id);
	let signature = crate::registry::digest(&json!([op, input]));
	if let Some(result) = SubnodeOperationReceipt::replay(
		&mut **access.tx,
		&access.identity.tenant,
		run.id,
		&key,
		&signature,
	)
	.await?
	{
		return Ok(result);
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
	let link = match op {
		"ask" | "write_note" => Some(*state.runtime.links.get(written).ok_or(Error::Forbidden)?),
		_ if input.get("thread").is_some() => return Err(Error::Forbidden),
		_ => None,
	};
	let mut posts = BTreeMap::<Uuid, Vec<String>>::new();
	if op == "work_return" {
		for (written, askers) in state.runtime.work.return_links(&who) {
			let id = *state.runtime.links.get(&written).ok_or(Error::Forbidden)?;
			posts.insert(id, askers.into_iter().collect());
		}
	}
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
	let request = if op == "topology_request" {
		let (message, _) = Message::append_keyed(
			&mut **access.tx,
			run.thread_id,
			&run.metadata()
				.executor_subject(f.config.deployment.as_str()),
			text,
			&format!("team-request:{key}"),
			Some(run.id),
		)
		.await?;
		f.store
			.record_output_in(
				&mut access.tx,
				Some(run.id),
				run.thread_id,
				"message",
				message.id,
			)
			.await?;
		Some(message.id)
	} else {
		None
	};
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
			messages: vec![format!(
				"Topology Request {} from {who}: {text}",
				request.ok_or(Error::Forbidden)?
			)],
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
	// Work has its own destination. Other board readers receive the post as
	// a note, without acquiring another copy or changing the return address.
	if matches!(op, "ask" | "work_return") {
		for (id, members) in &mut posts {
			let Some(board) = state
				.document
				.threads
				.iter()
				.find(|t| t.wake.is_some() && state.runtime.links.get(&t.id) == Some(id))
			else {
				continue;
			};
			let readers: Vec<_> = match &board.wake {
				Some(topology::Wake::All) => board.participants.clone(),
				Some(topology::Wake::Moderator(m)) if m != &who => vec![m.clone()],
				_ => Vec::new(),
			};
			for reader in readers {
				if reader != who && !members.contains(&reader) {
					members.push(reader.clone());
					if !notices
						.iter()
						.any(|n| n.recipient.as_ref() == Some(&reader))
					{
						notices.push(Notice {
							recipient: Some(reader),
							messages: vec![format!("Board note from {who}: {text}")],
						});
					}
				}
			}
		}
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
	deliver(access, f, &state, run, &key, notices, true).await?;
	let result = if matches!(op, "ask" | "pass" | "work_return") {
		json!({"team_wait":true,"wait_seconds":3600})
	} else {
		json!({"sent":true})
	};
	if op == "topology_request" {
		f.store
			.event(
				&mut access.tx,
				Some(run.thread_id),
				"topology.requested",
				json!({"message_id":request,"summary":format!("Request from {who}"),"reason":text,"run_id":run.id}),
			)
			.await?;
	}
	SubnodeOperationReceipt::save(
		&mut **access.tx,
		&access.identity.tenant,
		run.id,
		&key,
		&signature,
		result.clone(),
	)
	.await?;
	persist(access, root, &state).await?;
	if matches!(op, "ask" | "pass" | "work_return") {
		record_work(access, f, &state, run, &format!("{who}: {op}")).await?;
	}
	Ok(result)
}

/// Lock a nested Thread's Card before its link, in the same order as replacement.
pub(crate) async fn link_root(access: &mut Access, thread: Uuid) -> Result<Option<Uuid>> {
	let root: Option<Uuid> = native::query_scalar(
		&Query::select()
			.column(Alias::new("card_thread_id"))
			.from(Alias::new("threads"))
			.and_where(Expr::col("id").eq(Expr::value(thread)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **access.tx)
	.await?
	.flatten();
	if let Some(root) = root {
		lock_root(access, root).await?;
	}
	Ok(root)
}

pub(crate) async fn requester_note(
	access: &mut Access,
	f: &Federation,
	root: Uuid,
	message: &aidash_domain::Message,
) -> Result<bool> {
	let Some(state) = saved(access, root).await? else {
		return Ok(false);
	};
	let Some((name, _)) = state
		.runtime
		.links
		.iter()
		.find(|(_, id)| **id == message.thread_id)
	else {
		return Ok(false);
	};
	let resource = access.thread(root).await?;
	if resource.attributes["owner"] != access.identity.subject {
		return Err(Error::Forbidden);
	}
	let link = state
		.document
		.threads
		.iter()
		.find(|l| &l.id == name)
		.ok_or(Error::Forbidden)?;
	let mentions: std::collections::BTreeSet<_> = message
		.content
		.split(|c: char| !c.is_alphanumeric() && !matches!(c, '@' | '-' | '_'))
		.filter_map(|word| word.strip_prefix('@'))
		.collect();
	let recipients = match &link.wake {
		None | Some(topology::Wake::All) => link.participants.clone(),
		Some(topology::Wake::Moderator(id)) => vec![id.clone()],
		Some(topology::Wake::Named) => link
			.participants
			.iter()
			.filter(|id| mentions.contains(id.as_str()))
			.cloned()
			.collect(),
	};
	for id in &recipients {
		let member = state.runtime.members.get(id).ok_or(Error::Forbidden)?;
		let receiver = RunInput::locked_run(&mut **access.tx, member.run).await?;
		let limit = f.run_message_limit(&receiver).await?;
		let key = format!("team-person:{}:{}", message.id, receiver.id);
		let (copy, _) = Message::append_keyed(
			&mut **access.tx,
			receiver.thread_id,
			&message.sender,
			&message.content,
			&key,
			None,
		)
		.await?;
		RunInput::team_message(
			&mut **access.tx,
			f.config.deployment.as_str(),
			receiver.id,
			&copy,
			&key,
			limit,
		)
		.await?;
		crate::apps::identity::models::AuthorizationRunRead::record_sources(
			&mut **access.tx,
			receiver.id,
			message.thread_id,
			&[("message".into(), message.id)],
		)
		.await?;
	}
	Ok(!recipients.is_empty())
}

pub(crate) async fn request_message(
	access: &mut Access,
	card: Uuid,
	message_id: Uuid,
) -> Result<Option<aidash_domain::Message>> {
	let message: Option<aidash_domain::Message> = crate::database::query_as(
		&Query::select()
			.column(reinhardt::query::ColumnRef::Asterisk)
			.from(Alias::new("messages"))
			.and_where(Expr::col("id").eq(Expr::value(message_id)))
			.to_string(PostgresQueryBuilder),
	)
	.fetch_optional(&mut **access.tx)
	.await?;
	let Some(message) = message else {
		return Ok(None);
	};
	if !access.allowed(message.thread_id, "thread.read").await?
		|| !access.message_visible(&message).await?
	{
		return Ok(None);
	}
	if message.thread_id != card {
		let parent: Option<Uuid> = native::query_scalar(
			&Query::select()
				.column(Alias::new("card_thread_id"))
				.from(Alias::new("threads"))
				.and_where(Expr::col("id").eq(Expr::value(message.thread_id)))
				.to_string(PostgresQueryBuilder),
		)
		.scalar_one(&mut **access.tx)
		.await?;
		if parent != Some(card) {
			return Ok(None);
		}
	}
	let exists: Option<Uuid> = native::query_scalar(
		&Query::select()
			.column(Alias::new("id"))
			.from(Alias::new("events"))
			.and_where(Expr::col("thread_id").eq(Expr::value(message.thread_id)))
			.and_where(Expr::col("kind").eq("topology.requested"))
			.and_where(Expr::cust("data ->> 'message_id'").eq(message_id.to_string()))
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **access.tx)
	.await?;
	Ok(exists.map(|_| message))
}
