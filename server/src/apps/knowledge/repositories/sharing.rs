//! Tenant-controlled reach of built-in cross-Run memory.
mod requester;
use crate::{Error, Result, database::native};
use aidash_domain::memory::{RecallAudience, SharingScope};
use reinhardt::db::backends::TransactionExecutor;
use reinhardt::query::{
	Alias, Expr, ExprTrait, LockType, OnConflict, PostgresQueryBuilder, Query,
	QueryStatementBuilder,
};
pub(crate) use requester::may_read;
use uuid::Uuid;

pub(crate) async fn get(
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
) -> Result<(SharingScope, i64)> {
	native::query(
		&Query::select()
			.column(Alias::new("name"))
			.from(Alias::new("tenants"))
			.and_where(Expr::col("name").eq(tenant))
			.lock(LockType::KeyShare)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_one(&mut *tx)
	.await?;
	let row = native::query(
		&Query::select()
			.columns(["scope", "revision"].map(Alias::new))
			.from(Alias::new("memory_tenant_scope"))
			.and_where(Expr::col("tenant").eq(tenant))
			.lock(LockType::Share)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_optional(tx)
	.await?;
	match row {
		Some(row) => Ok((
			from_stored(&row.try_get::<String>("scope")?)?,
			row.try_get("revision")?,
		)),
		None => Ok((SharingScope::default(), 0)),
	}
}

/// The stored name of a scope. `memory_scope_valid` keeps the Thread scope's
/// pre-#1008 name `workspace` (ADR 0140), so the row never changes meaning.
fn stored(scope: SharingScope) -> &'static str {
	match scope {
		SharingScope::Thread => "workspace",
		SharingScope::TenantAgent => "tenant_agent",
	}
}

fn from_stored(value: &str) -> Result<SharingScope> {
	match value {
		"workspace" => Ok(SharingScope::Thread),
		"tenant_agent" => Ok(SharingScope::TenantAgent),
		_ => Err(Error::Invalid("invalid memory scope".into())),
	}
}

pub(crate) async fn set(
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
	scope: SharingScope,
	expected: i64,
) -> Result<i64> {
	native::query(
		&Query::select()
			.column(Alias::new("name"))
			.from(Alias::new("tenants"))
			.and_where(Expr::col("name").eq(tenant))
			.lock(LockType::Update)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_one(&mut *tx)
	.await?;
	let (_, current) = get(tx, tenant).await?;
	if current != expected || current < 0 || current == i64::MAX {
		return Err(Error::Conflict("memory scope revision changed".into()));
	}
	let revision = current + 1;
	let value = stored(scope);
	native::query(
		&Query::insert()
			.into_table(Alias::new("memory_tenant_scope"))
			.columns(["tenant", "scope", "revision", "updated_at"].map(Alias::new))
			.from_subquery(
				Query::select()
					.expr(Expr::value(tenant))
					.expr(Expr::value(value))
					.expr(Expr::value(revision))
					.expr(Expr::value(chrono::Utc::now()))
					.to_owned(),
			)
			.on_conflict(
				OnConflict::column(Alias::new("tenant"))
					.update_columns(["scope", "revision", "updated_at"].map(Alias::new))
					.to_owned(),
			)
			.to_string(PostgresQueryBuilder),
	)
	.execute(tx)
	.await?;
	Ok(revision)
}

/// Ownership of a foreign bank is proven from all leaves; a derived Unit
/// inherits both its sources' audience and its own admission boundary.
pub(crate) struct Reader<'a> {
	agent: &'a str,
	audience: RecallAudience,
}

impl<'a> Reader<'a> {
	pub(crate) async fn for_bank(
		lease: &mut super::access::Lease<'_>,
		bank: &aidash_domain::memory::Bank,
		run: &'a aidash_domain::RunMetadata,
	) -> Result<Self> {
		if !may_read(lease, run.thread_id, bank).await? {
			return Err(Error::Forbidden);
		}
		let local = bank.thread == run.thread_id;
		// A local Unit needs neither the Tenant scope nor the requester's
		// Duty: `permits` admits it on the proven Thread read alone.
		let (scope, revision) = if local {
			(SharingScope::default(), 0)
		} else {
			get(&mut **lease.tx(), &bank.tenant).await?
		};
		let duty: Option<Uuid> = if local {
			None
		} else {
			native::query_scalar(
				&Query::select()
					.column(Alias::new("duty_id"))
					.from(Alias::new("tasks"))
					.and_where(Expr::col("id").eq(Expr::value(run.task_id)))
					.and_where(Expr::col("thread_id").eq(Expr::value(run.thread_id)))
					.and_where(Expr::col("tenant").eq(bank.tenant.as_str()))
					.to_string(PostgresQueryBuilder),
			)
			.scalar_optional(&mut **lease.tx())
			.await?
			.flatten()
		};
		Ok(Self {
			agent: &run.agent_id,
			audience: RecallAudience {
				scope,
				same_thread: local,
				duty,
				legacy_agent_sharing: revision > 0 && run.home_node == bank.home,
			},
		})
	}
	pub(crate) async fn permits(
		&self,
		lease: &mut super::access::Lease<'_>,
		unit: &aidash_domain::memory::Unit,
		bound: usize,
	) -> Result<bool> {
		// `for_bank` already proved the requester may read the source Thread.
		// A Unit in that same Thread then needs no provenance walk.
		if self.audience.same_thread {
			return Ok(true);
		}
		let scoped = request_scoped(lease, unit.id).await?;
		if !scoped && !self.audience.admits_legacy() {
			return Ok(false);
		}
		self.provenance(lease, unit, bound, scoped).await
	}
	async fn provenance(
		&self,
		lease: &mut super::access::Lease<'_>,
		unit: &aidash_domain::memory::Unit,
		bound: usize,
		scoped: bool,
	) -> Result<bool> {
		use aidash_domain::memory::Evidence;
		use std::collections::{BTreeSet, VecDeque};
		let mut pending: VecDeque<_> = unit
			.content
			.evidence
			.iter()
			.cloned()
			.map(|source| (source, scoped))
			.collect();
		let mut seen = BTreeSet::new();
		let mut visits = 0usize;
		let mut has_run = false;
		while let Some((source, scoped)) = pending.pop_front() {
			visits += 1;
			if visits > bound {
				return Err(Error::Invalid(
					"memory sharing provenance exceeds its bound".into(),
				));
			}
			match source {
				Evidence::JournalRange { run_id, .. } => {
					has_run = true;
					let owner = native::query(
						&Query::select()
							.column(("task_executions", "agent_id"))
							.column(("tasks", "duty_id"))
							.from(Alias::new("task_executions"))
							.inner_join(
								Alias::new("tasks"),
								Expr::col(("tasks", "id")).equals(("task_executions", "task_id")),
							)
							.and_where(Expr::col(("task_executions", "id")).eq(Expr::value(run_id)))
							.and_where(
								Expr::col(("task_executions", "thread_id"))
									.eq(Expr::value(unit.bank.thread)),
							)
							.and_where(
								Expr::col(("task_executions", "tenant"))
									.eq(unit.bank.tenant.as_str()),
							)
							.to_string(PostgresQueryBuilder),
					)
					.fetch_optional(&mut **lease.tx())
					.await?;
					let Some(owner) = owner else { return Ok(false) };
					let source_duty: Option<Uuid> = owner.try_get("duty_id")?;
					let allowed = self.audience.permits(
						scoped,
						owner.try_get::<String>("agent_id")? == self.agent,
						source_duty,
					);
					if !allowed {
						return Ok(false);
					}
				}
				Evidence::Unit { bank, id, revision } => {
					if bank != unit.bank {
						return Ok(false);
					}
					if !seen.insert((id, revision, scoped)) {
						continue;
					}
					let Some(source) = super::units::load(lease, id, false).await? else {
						return Ok(false);
					};
					if source.bank != bank || source.revision != revision || !source.visible() {
						return Ok(false);
					}
					let child_scoped = request_scoped(lease, id).await?;
					if !child_scoped && !self.audience.admits_legacy() {
						return Ok(false);
					}
					// A new observation of a legacy source must satisfy both audiences.
					for item in source.content.evidence {
						pending.push_back((item.clone(), child_scoped));
						if scoped != child_scoped {
							pending.push_back((item, scoped));
						}
					}
				}
				_ if self.audience.same_thread => {}
				_ => return Ok(false),
			}
		}
		Ok(has_run || self.audience.same_thread)
	}
}
pub(crate) async fn require_unit(
	lease: &mut super::access::Lease<'_>,
	unit: &aidash_domain::memory::Unit,
	run: &aidash_domain::RunMetadata,
	bound: usize,
) -> Result<()> {
	let reader = Reader::for_bank(lease, &unit.bank, run).await?;
	if !reader.permits(lease, unit, bound).await? {
		return Err(Error::Forbidden);
	}
	Ok(())
}

async fn request_scoped(lease: &mut super::access::Lease<'_>, id: Uuid) -> Result<bool> {
	native::query_scalar(
		&Query::select()
			.column(Alias::new("request_scoped"))
			.from(Alias::new("memory_units"))
			.and_where(Expr::col("id").eq(Expr::value(id)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(&mut **lease.tx())
	.await
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::apps::execution::test_database::{DatabaseFixture, database};
	use crate::apps::knowledge::repositories::fixture::{bounds, setup};
	use aidash_application::tenancy::TEST_FIXTURE;
	use aidash_domain::memory::*;
	use rstest::rstest;
	use uuid::Uuid;

	#[rstest]
	#[tokio::test]
	async fn tenant_scope_requires_the_same_agent_on_every_provenance_leaf(
		#[future] database: DatabaseFixture,
		bounds: Bounds,
	) {
		let database = database.await;
		let (store, _, thread) = setup(&database, bounds).await;
		let mut runs = Vec::new();
		for agent in ["a", "other-agent"] {
			let task = store
				.create_task(
					&TEST_FIXTURE,
					thread,
					&aidash_domain::NewTask {
						task_model: None,
						title: "source".into(),
						description: "source".into(),
						goal: None,
						requirements: serde_json::json!({}),
						dependencies: vec![],
						parent_id: None,
					},
					"deployment_administrator",
					None,
				)
				.await
				.unwrap();
			let run = Uuid::now_v7();
			let pending = aidash_domain::run_state::encode(
				&aidash_domain::run_state::RunState::Completed(
					aidash_domain::run_state::TerminalState {},
				),
				&aidash_domain::run_state::RecoveryState::default(),
			)
			.unwrap();
			let mut tx = store.pool.begin(&TEST_FIXTURE).await.unwrap();
			native::query(
				&Query::insert()
					.into_table(Alias::new("task_executions"))
					.columns(
						[
							"id",
							"task_id",
							"thread_id",
							"home_node",
							"node",
							"agent_id",
							"agent_version",
							"phase",
							"pending",
							"revision",
							"tenant",
						]
						.map(Alias::new),
					)
					.from_subquery(
						Query::select()
							.expr(Expr::value(run))
							.expr(Expr::value(task.id))
							.expr(Expr::value(thread))
							.expr(Expr::value(
								aidash_domain::nodes::NodeAddress::derived(
									store.deployment.as_str(),
									"acme",
								)
								.to_string(),
							))
							.expr(Expr::value(
								aidash_domain::nodes::NodeName::derived("acme").to_string(),
							))
							.expr(Expr::value(agent))
							.expr(Expr::value("1.0.0"))
							.expr(Expr::value("COMPLETED"))
							.expr(Expr::value(pending))
							.expr(Expr::value(1_i64))
							.expr(Expr::value("acme"))
							.to_owned(),
					)
					.to_string(PostgresQueryBuilder),
			)
			.execute(&mut *tx)
			.await
			.unwrap();
			tx.commit().await.unwrap();
			runs.push(run);
		}
		let bank = Bank {
			home: aidash_domain::nodes::NodeAddress::derived(store.deployment.as_str(), "acme")
				.to_string(),
			tenant: "acme".into(),
			thread,
			participant: None,
		};
		let mut unit = Unit {
			id: Uuid::now_v7(),
			bank,
			revision: 1,
			content: Content {
				mental_model: None,
				text: "fact".into(),
				kind: Kind::World,
				learning: Learning::Fact,
				verification: Verification::Recorded,
				occurred: None,
				entities: vec![],
				evidence: vec![Evidence::JournalRange {
					run_id: runs[0],
					from_seq: 1,
					through_seq: 1,
				}],
				links: vec![],
			},
			learned_at: chrono::Utc::now(),
			updated_at: chrono::Utc::now(),
			deleted: false,
			stale: false,
			deletion_marks: vec![],
		};
		let mut lease = super::super::access::Lease::within(&store, &TEST_FIXTURE)
			.await
			.unwrap();
		assert_eq!(
			get(&mut **lease.tx(), "acme").await.unwrap().0,
			SharingScope::TenantAgent
		);
		assert_eq!(
			set(&mut **lease.tx(), "acme", SharingScope::TenantAgent, 0)
				.await
				.unwrap(),
			1
		);
		let audience = RecallAudience {
			scope: SharingScope::TenantAgent,
			same_thread: false,
			legacy_agent_sharing: true,
			duty: None,
		};
		let reader = Reader {
			agent: "a",
			audience,
		};
		let other = Reader {
			agent: "other-agent",
			audience,
		};
		assert!(
			reader
				.provenance(&mut lease, &unit, 16, false)
				.await
				.unwrap()
		);
		assert!(
			!other
				.provenance(&mut lease, &unit, 16, false)
				.await
				.unwrap()
		);
		unit.content.evidence.push(Evidence::JournalRange {
			run_id: runs[1],
			from_seq: 1,
			through_seq: 1,
		});
		assert!(
			!reader
				.provenance(&mut lease, &unit, 16, false)
				.await
				.unwrap()
		);
		lease.finish(Ok(())).await.unwrap();
	}
}
