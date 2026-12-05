//! Bounded source discovery under a managed Duty's Requester authority.
use super::*;
use crate::authorization::{access::Access, identity::SubjectIdentity};
use aidash_application::ports::semantic::visibility::SemanticDisclosureScope;
use aidash_domain::{drive::FileEvidence, nodes::NodeName};

const PAGE: u64 = 8;

pub(super) async fn schedule(store: &Store) -> Result<()> {
	let mut tx = store.pool.begin(&MAINTENANCE).await?;
	let rows = native::query(
		&Query::select()
			.columns(
				[
					"id",
					"tenant",
					"node",
					"requester",
					"duty_id",
					"revision",
					"message_cursor",
					"drive_cursor",
					"run_cursor",
					"human_cursor",
				]
				.map(Alias::new),
			)
			.from(Alias::new("memory_learning_enrollments"))
			.and_where(Expr::col("selection").is_not_null())
			.and_where(Expr::col("duty_id").is_not_null())
			.and_where(Expr::col("payer").is_not_null())
			.and_where(Expr::col("next_scan").lte(Utc::now()))
			.order_by(Alias::new("next_scan"), Order::Asc)
			.order_by(Alias::new("id"), Order::Asc)
			.limit(4)
			.lock(LockType::Update)
			.lock_behavior(LockBehavior::SkipLocked)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_all(&mut *tx)
	.await?;
	let ids: Vec<Uuid> = rows
		.iter()
		.map(|row| row.try_get("id"))
		.collect::<Result<_>>()?;
	if !ids.is_empty() {
		native::query(
			&Query::update()
				.table(Alias::new("memory_learning_enrollments"))
				.value(Alias::new("next_scan"), Utc::now() + Duration::seconds(30))
				.and_where(Expr::col("id").is_in(ids))
				.to_string(PostgresQueryBuilder),
		)
		.execute(&mut *tx)
		.await?;
	}
	tx.commit().await?;
	for row in rows {
		let result = scan(store, &row).await;
		match result {
			Ok(())
			| Err(
				Error::Forbidden
				| Error::CredentialForbidden(_)
				| Error::Conflict(_)
				| Error::BudgetExhausted { .. },
			) => {}
			Err(error) => tracing::warn!(%error, "memory Duty discovery failed"),
		}
	}
	Ok(())
}

async fn scan(store: &Store, row: &native::Row) -> Result<()> {
	let tenant: String = row.try_get("tenant")?;
	let node = NodeName::parse(&row.try_get::<String>("node")?)?;
	let pin = DutyPin {
		duty: row.try_get("duty_id")?,
		revision: row.try_get("revision")?,
		stage: LearningStage::Extraction,
	};
	let scope = TenancyScope::tenant(&tenant)?;
	let mut tx = store.pool.begin(&scope).await?;
	let duty =
		crate::apps::workspaces::repositories::duties::load(&mut *tx, &tenant, pin.duty, false)
			.await?
			.ok_or(Error::Forbidden)?;
	tx.commit().await?;
	if duty.requester != row.try_get::<String>("requester")? || duty.halt.is_some() {
		return Err(Error::Forbidden);
	}
	let identity = SubjectIdentity {
		http_session: None,
		tenant: tenant.clone(),
		subject: duty.requester,
		credential_id: duty.credential_id,
	};
	let mut access = Access::begin(store, &identity).await?;
	access.worker();
	let result = async {
		memory_learning::authorize_duty(store, &mut access, &node, &pin).await?;
		let sources = candidates(&mut access, &node, duty.thread_id, row).await?;
		Ok::<_, Error>(sources)
	}
	.await;
	let discovered = access.finish(result).await?;
	for run in discovered.runs {
		match super::closing::schedule_run(store, run).await {
			Ok(()) | Err(Error::Forbidden | Error::CredentialForbidden(_) | Error::Conflict(_)) => {
			}
			Err(error) => {
				tracing::warn!(run_id = %run, %error, "closing extraction discovery failed")
			}
		}
	}
	for (thread, kind) in discovered.sources {
		match enqueue_source(store, &identity, &node, thread, &pin, kind).await {
			Ok(())
			| Err(
				Error::Forbidden
				| Error::CredentialForbidden(_)
				| Error::Conflict(_)
				| Error::BudgetExhausted { .. },
			) => {}
			Err(error) => tracing::warn!(%error, "memory Duty could not queue a source"),
		}
	}
	// Cursor updates from an obsolete enrollment cannot hide new work.
	let mut tx = store.pool.begin(&scope).await?;
	native::query(
		&Query::update()
			.table(Alias::new("memory_learning_enrollments"))
			.value(Alias::new("message_cursor"), discovered.message_cursor)
			.value(Alias::new("drive_cursor"), discovered.drive_cursor)
			.value(Alias::new("run_cursor"), discovered.run_cursor)
			.value(Alias::new("human_cursor"), discovered.human_cursor)
			.and_where(Expr::col("id").eq(row.try_get::<Uuid>("id")?))
			.and_where(Expr::col("revision").eq(pin.revision))
			.to_string(PostgresQueryBuilder),
	)
	.execute(&mut *tx)
	.await?;
	tx.commit().await
}

enum Candidate {
	HumanResponse(Uuid),
	Message(Uuid),
	File(FileEvidence),
}

struct Discovery {
	sources: Vec<(Uuid, Candidate)>,
	runs: Vec<Uuid>,
	message_cursor: Option<Uuid>,
	drive_cursor: Option<Uuid>,
	run_cursor: Option<Uuid>,
	human_cursor: Option<Uuid>,
}

async fn candidates(
	access: &mut Access,
	node: &NodeName,
	duty_thread: Uuid,
	row: &native::Row,
) -> Result<Discovery> {
	let mut sources = Vec::new();
	let mut human = Query::select();
	human
		.columns([("human_requests", "id"), ("human_requests", "thread_id")])
		.from(Alias::new("human_requests"))
		.inner_join(
			Alias::new("threads"),
			Expr::col(("threads", "id")).equals(("human_requests", "thread_id")),
		)
		.and_where(Expr::col(("threads", "node")).eq(node.as_str()))
		.and_where(Expr::col(("threads", "deleted_at")).is_null())
		.and_where(Expr::col(("human_requests", "answered_by")).is_not_null())
		.and_where(Expr::col(("human_requests", "response")).is_not_null())
		.and_where(Expr::col(("human_requests", "kind")).is_in([
			"APPROVAL_REQUIRED",
			"QUESTION",
			"CONFIRMATION",
			"INFORMATION_REQUEST",
		]))
		.order_by(("human_requests", "id"), Order::Asc)
		.limit(PAGE);
	if let Some(cursor) = row.try_get::<Option<Uuid>>("human_cursor")? {
		human.and_where(Expr::col(("human_requests", "id")).gt(cursor));
	}
	let mut human_cursor = None;
	for row in native::query(&human.to_string(PostgresQueryBuilder))
		.fetch_all(&mut *access.tx)
		.await?
	{
		let id = row.try_get("id")?;
		human_cursor = Some(id);
		sources.push((row.try_get("thread_id")?, Candidate::HumanResponse(id)));
	}
	let mut messages = Query::select();
	messages
		.columns([("messages", "id"), ("messages", "thread_id")])
		.from(Alias::new("messages"))
		.inner_join(
			Alias::new("threads"),
			Expr::col(("threads", "id")).equals(("messages", "thread_id")),
		)
		.and_where(Expr::col(("threads", "node")).eq(node.as_str()))
		.and_where(Expr::col(("threads", "deleted_at")).is_null())
		.cond_where(
			reinhardt::query::Condition::any()
				.add(Expr::col(("messages", "run_id")).is_null())
				.add(Expr::col(("messages", "completion")).is_not_null()),
		)
		.order_by(("messages", "id"), Order::Asc)
		.limit(PAGE);
	if let Some(cursor) = row.try_get::<Option<Uuid>>("message_cursor")? {
		messages.and_where(Expr::col(("messages", "id")).gt(cursor));
	}
	let mut message_cursor = None;
	for row in native::query(&messages.to_string(PostgresQueryBuilder))
		.fetch_all(&mut *access.tx)
		.await?
	{
		let id = row.try_get("id")?;
		message_cursor = Some(id);
		sources.push((row.try_get("thread_id")?, Candidate::Message(id)));
	}
	let mut files = Query::select();
	files
		.columns([
			("drive_entries", "id"),
			("drive_entries", "drive_id"),
			("drive_entries", "added_in_version"),
			("drive_entries", "digest"),
		])
		.from(Alias::new("drive_entries"))
		.inner_join(
			Alias::new("drives"),
			Expr::col(("drives", "id")).equals(("drive_entries", "drive_id")),
		)
		.and_where(Expr::col(("drives", "node")).eq(node.as_str()))
		.and_where(Expr::col(("drive_entries", "removed_in_version")).is_null())
		.order_by(("drive_entries", "id"), Order::Asc)
		.limit(PAGE);
	if let Some(cursor) = row.try_get::<Option<Uuid>>("drive_cursor")? {
		files.and_where(Expr::col(("drive_entries", "id")).gt(cursor));
	}
	let mut drive_cursor = None;
	for row in native::query(&files.to_string(PostgresQueryBuilder))
		.fetch_all(&mut *access.tx)
		.await?
	{
		let entry_id = row.try_get("id")?;
		drive_cursor = Some(entry_id);
		sources.push((
			duty_thread,
			Candidate::File(FileEvidence {
				drive_id: row.try_get("drive_id")?,
				version: row.try_get("added_in_version")?,
				entry_id,
				digest: row.try_get("digest")?,
			}),
		));
	}
	let mut runs = Query::select();
	runs.column(("task_executions", "id"))
		.from(Alias::new("task_executions"))
		.inner_join(
			Alias::new("authorization_execution"),
			Expr::col(("authorization_execution", "run_id")).equals(("task_executions", "id")),
		)
		.and_where(Expr::col(("task_executions", "node")).eq(node.as_str()))
		.and_where(
			Expr::col(("authorization_execution", "root_subject"))
				.eq(access.identity.subject.as_str()),
		)
		.and_where(Expr::col(("task_executions", "phase")).is_in(["COMPLETED", "FAILED"]))
		.order_by(("task_executions", "id"), Order::Asc)
		.limit(PAGE);
	if let Some(cursor) = row.try_get::<Option<Uuid>>("run_cursor")? {
		runs.and_where(Expr::col(("task_executions", "id")).gt(cursor));
	}
	let runs: Vec<Uuid> = native::query_scalar(&runs.to_string(PostgresQueryBuilder))
		.scalar_all(&mut *access.tx)
		.await?;
	Ok(Discovery {
		sources,
		message_cursor,
		drive_cursor,
		run_cursor: runs.last().copied(),
		human_cursor,
		runs,
	})
}

async fn enqueue_source(
	store: &Store,
	identity: &SubjectIdentity,
	node: &NodeName,
	thread: Uuid,
	duty: &DutyPin,
	candidate: Candidate,
) -> Result<()> {
	use aidash_domain::registry::bindings::memory_defaults;
	let mut access = Access::begin(store, identity).await?;
	access.use_node(node.clone()).await?;
	access.require_thread(thread, "thread.read").await?;
	access.worker();
	let enrollment = super::super::memory_enrollment::read_for_dispatch(&mut access, node).await?;
	if enrollment.revision != duty.revision
		|| enrollment.duty != Some(duty.duty)
		|| enrollment.payer.is_none()
	{
		return Err(Error::Forbidden);
	}
	let mut lease = Lease::Scoped(Box::new(access));
	let result = async {
		let bank = Bank {
			home: store.deployment.node(node.clone()).to_string(),
			tenant: identity.tenant.clone(),
			thread,
			participant: None,
		};
		let provider = EntityRef {
			id: memory_defaults::MEMORY_ID.into(),
			version: memory_defaults::VERSION.into(),
		};
		let source = match candidate {
			Candidate::HumanResponse(id) => {
				let (record, text) =
					super::super::learning::human_response(&mut lease, thread, id).await?;
				Evidence::HumanResponse {
					id,
					run_id: record.run_id,
					revision: 1,
					digest: aidash_domain::semantic::indexing::content_digest(&text),
				}
			}
			Candidate::Message(id) => {
				let mut disclosure = super::super::disclosure::Disclosure { lease: &mut lease };
				let message = disclosure
					.message(id, thread)
					.await?
					.ok_or(Error::Forbidden)?;
				if !disclosure.message_visible(&message).await? {
					return Err(Error::Forbidden);
				}
				if message.completion.is_some() {
					let text = super::super::learning::deliverable_text(&message)?;
					Evidence::Deliverable {
						id,
						revision: 1,
						digest: aidash_domain::semantic::indexing::content_digest(&text),
					}
				} else {
					Evidence::Message {
						id,
						revision: 1,
						digest: aidash_domain::semantic::indexing::content_digest(&message.content),
					}
				}
			}
			Candidate::File(file) => Evidence::DriveFile { file },
		};
		repository::lock_thread(&mut lease, thread, true).await?;
		super::super::bank_settings::ensure(&mut lease, &bank, &provider).await?;
		let policy =
			crate::semantic::native_memory::policy(&mut lease, &bank.tenant, &provider).await?;
		let source_key =
			aidash_domain::semantic::indexing::content_digest(&serde_json::to_string(&source)?);
		let job_seed = crate::semantic::native_memory::request_id(
			thread,
			&format!("source:{source_key}:{}:{}", duty.duty, duty.revision),
		)?;
		if already_queued(&mut lease, &bank, &source_key).await? {
			return Ok(());
		}
		let text = super::super::learning::versioned_text(
			store,
			&mut lease,
			&bank,
			&source,
			MAX_VERSIONED_SOURCE_BYTES,
		)
		.await?;
		let partition = text
			.as_deref()
			.and_then(|text| OffloadVersion::from_text(text, policy.bounds.max_input_bytes));
		for part in 0..partition.as_ref().map_or(1, OffloadVersion::part_count) {
			let id = crate::semantic::native_memory::request_id(job_seed, &format!("part:{part}"))?;
			enqueue(
				&mut lease,
				&bank,
				&provider,
				&policy,
				id,
				Input::VersionedSource {
					duty: duty.clone(),
					source: source.clone(),
					source_key: source_key.clone(),
					part,
					partition: partition.clone(),
				},
				"pending",
				None,
			)
			.await?;
		}
		Ok(())
	}
	.await;
	lease.finish(result).await
}

/// A second Requester may take over after a blocked attempt. Prior work covers
/// a source only when every immutable part completed without dropped facts.
async fn already_queued(lease: &mut Lease<'_>, bank: &Bank, key: &str) -> Result<bool> {
	use reinhardt::query::{BinOper, types::PgBinOper};
	use std::collections::{BTreeMap, BTreeSet};
	let bank_id = repository::bank_id(lease, bank, false)
		.await?
		.ok_or(Error::Forbidden)?;
	let rows = native::query(
		&Query::select()
			.columns(["input", "state", "dropped_facts"].map(Alias::new))
			.from(Alias::new("memory_engine_jobs"))
			.and_where(Expr::col("bank_id").eq(bank_id))
			.and_where(Expr::col("kind").eq("learn"))
			.and_where(
				Expr::col("input")
					.binary(
						BinOper::PgOperator(PgBinOper::JsonGetAsText),
						Expr::value("source_key"),
					)
					.eq(key),
			)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_all(&mut **lease.tx())
	.await?;
	let mut batches = BTreeMap::<(Uuid, i64), (Option<OffloadVersion>, BTreeSet<usize>)>::new();
	for row in rows {
		let state: String = row.try_get("state")?;
		if matches!(state.as_str(), "pending" | "running") {
			return Ok(true);
		}
		if state != "complete" || row.try_get::<i32>("dropped_facts")? != 0 {
			continue;
		}
		if let Input::VersionedSource {
			duty,
			part,
			partition,
			..
		} = row.try_get("input")?
		{
			let (version, parts) = batches
				.entry((duty.duty, duty.revision))
				.or_insert_with(|| (partition.clone(), BTreeSet::new()));
			if *version != partition
				|| part >= partition.as_ref().map_or(1, OffloadVersion::part_count)
			{
				return Err(Error::Conflict("versioned source coverage changed".into()));
			}
			parts.insert(part);
		}
	}
	Ok(batches.values().any(|(partition, parts)| {
		parts.len() == partition.as_ref().map_or(1, OffloadVersion::part_count)
	}))
}
