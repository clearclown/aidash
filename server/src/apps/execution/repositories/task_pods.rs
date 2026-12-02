//! Server-owned placement and lease renewal.
use super::super::models::task_pods::{SpaceBaseVersion, TaskLayer, TaskPod};
use crate::{Error, Result, store::Store};
use aidash_application::{
	ports::capabilities::execution_pod::ExecutionPodSettings,
	scratch::space_base::{TaskPlacement, put_manifest},
};
use aidash_domain::scratch::{
	execution_pod::{ExecutionFence, LEASE_DURATION, PodCapacity},
	space_base::SpaceBaseManifest,
};
use chrono::{DateTime, Utc};
use reinhardt::{
	core::exception::Error as DbError,
	db::{backends::TransactionExecutor, orm::Model},
};
use std::num::NonZeroU64;
use uuid::Uuid;

fn generation(n: i64) -> Result<NonZeroU64> {
	u64::try_from(n)
		.ok()
		.and_then(NonZeroU64::new)
		.ok_or_else(|| Error::Invalid("invalid execution generation".into()))
}

async fn base(
	store: &Store,
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
	space: Uuid,
) -> Result<SpaceBaseVersion> {
	if let Some(version) = SpaceBaseVersion::objects()
		.filter(SpaceBaseVersion::field_scratch_space_id().eq(space))
		.filter(SpaceBaseVersion::field_is_current().eq(true))
		.all_with_executor(tx)
		.await
		.map_err(DbError::from)?
		.pop()
	{
		return Ok(version);
	}
	let blobs = store.capabilities.blob_store().await?;
	let (digest, bytes) =
		put_manifest(blobs.as_ref(), tenant, &SpaceBaseManifest::default()).await?;
	let version = SpaceBaseVersion::build()
		.id(Uuid::new_v4())
		.tenant(tenant.to_owned())
		.scratch_space_id(space)
		.digest(digest.to_string())
		.manifest_bytes(bytes as i64)
		.is_current(true)
		.created_at(Utc::now())
		.finish();
	SpaceBaseVersion::objects()
		.insert_with_executor(tx, &version)
		.await
		.map_err(DbError::from)?;
	Ok(version)
}

fn to_binding(
	pod: &TaskPod,
	layer: &TaskLayer,
	version: SpaceBaseVersion,
) -> Result<TaskPlacement> {
	Ok(TaskPlacement {
		fence: ExecutionFence {
			pod_id: pod.id,
			pod_generation: generation(pod.generation)?,
			task_id: layer.task_id,
			task_generation: generation(layer.task_generation)?,
		},
		scratch_space_id: pod.scratch_space_id,
		layer_id: layer.id,
		base_manifest: version.digest,
		manifest_bytes: version.manifest_bytes as u64,
	})
}

fn occupied(pods: &[TaskPod]) -> PodCapacity {
	let mut used = PodCapacity {
		cpu_millis: 0,
		memory_bytes: 0,
		storage_bytes: 0,
	};
	for p in pods {
		used.storage_bytes = used.storage_bytes.saturating_add(p.storage_bytes as u64);
		if !matches!(p.state.as_str(), "stopped" | "lost") {
			used.cpu_millis = used.cpu_millis.saturating_add(p.cpu_millis as u32);
			used.memory_bytes = used.memory_bytes.saturating_add(p.memory_bytes as u64);
		}
	}
	used
}

async fn lock_space(tx: &mut dyn TransactionExecutor, tenant: &str, space: Uuid) -> Result<()> {
	use reinhardt::query::{
		Expr, PostgresQueryBuilder, Query, QueryStatementBuilder as _, SimpleExpr,
	};
	crate::database::native::query(
		&Query::select()
			.expr(SimpleExpr::CustomWithExpr(
				"pg_advisory_xact_lock(hashtextextended(?, 0))".into(),
				vec![Expr::value(format!("task-pods:{tenant}:{space}")).into()],
			))
			.to_string(PostgresQueryBuilder),
	)
	.execute(&mut *tx)
	.await?;
	Ok(())
}

/// Returns None when capacity is occupied. A later worker turn can try again.
pub(crate) async fn place(
	store: &Store,
	tx: &mut dyn TransactionExecutor,
	tenant: &str,
	space: Uuid,
	task: Uuid,
	settings: &ExecutionPodSettings,
) -> Result<Option<TaskPlacement>> {
	lock_space(tx, tenant, space).await?;
	let now = Utc::now();
	let mut pods = TaskPod::objects()
		.filter(TaskPod::field_scratch_space_id().eq(space))
		.select_for_update()
		.all_with_executor(tx)
		.await
		.map_err(DbError::from)?;
	for pod in &mut pods {
		if pod.lease_expires_at.is_some_and(|deadline| deadline <= now) {
			end_incarnation(tx, pod, "lost").await?;
		}
	}
	let existing = pods.iter().find(|p| p.task_id == Some(task));
	let pooled = pods.iter().find(|p| {
		p.state == "pooled"
			&& p.task_id.is_none()
			&& p.image == settings.image
			&& p.lease_expires_at.is_some_and(|d| d > now)
	});
	let size = PodCapacity::default();
	let budget = PodCapacity {
		cpu_millis: settings.cpu.saturating_mul(1000),
		memory_bytes: settings.memory_bytes,
		storage_bytes: settings.capacity_bytes,
	};
	if let Some(p) = existing {
		if matches!(p.state.as_str(), "lost" | "stopped") {
			let mut required = size;
			required.storage_bytes = 0;
			if !budget.can_place(occupied(&pods), required) {
				if let Some(mut spare) = pooled.cloned() {
					spare.state = "draining".into();
					spare.lease_expires_at = None;
					TaskPod::objects()
						.save_with_executor(tx, &spare)
						.await
						.map_err(DbError::from)?;
				}
				return Ok(None);
			}
		}
	} else if pooled.is_none() && !budget.can_place(occupied(&pods), size) {
		return Ok(None);
	}
	let prior = existing.or(pooled);
	let layer = if let Some(id) = prior.and_then(|p| p.layer_id) {
		TaskLayer::objects()
			.filter(TaskLayer::field_id().eq(id))
			.select_for_update()
			.all_with_executor(tx)
			.await
			.map_err(DbError::from)?
			.pop()
			.ok_or_else(|| Error::Conflict("Task Layer missing".into()))?
	} else {
		let version = base(store, tx, tenant, space).await?;
		let l = TaskLayer::build()
			.id(pooled.map_or_else(Uuid::new_v4, |p| p.id))
			.tenant(tenant.to_owned())
			.scratch_space_id(space)
			.task_id(task)
			.task_generation(1)
			.base_version_id(version.id)
			.storage_bytes(size.storage_bytes as i64)
			.last_active_at(now)
			.stint_delta(None)
			.finish();
		TaskLayer::objects()
			.insert_with_executor(tx, &l)
			.await
			.map_err(DbError::from)?;
		l
	};
	let mut p = prior.cloned().unwrap_or_else(|| {
		TaskPod::build()
			.id(layer.id)
			.tenant(tenant.to_owned())
			.scratch_space_id(space)
			.task_id(Some(task))
			.layer_id(Some(layer.id))
			.generation(1)
			.state("provisioning".to_string())
			.image(settings.image.clone())
			.cpu_millis(size.cpu_millis as i32)
			.memory_bytes(size.memory_bytes as i64)
			.storage_bytes(size.storage_bytes as i64)
			.lease_expires_at(Some(now + LEASE_DURATION))
			.last_active_at(now)
			.finish()
	});
	if prior.is_none() {
		TaskPod::objects()
			.insert_with_executor(tx, &p)
			.await
			.map_err(DbError::from)?;
	} else {
		if matches!(p.state.as_str(), "pooled" | "stopped" | "lost") {
			p.task_id = Some(task);
			p.layer_id = Some(layer.id);
			p.state = "provisioning".to_string();
			p.lease_expires_at = Some(now + LEASE_DURATION);
		}
		p.last_active_at = now;
		TaskPod::objects()
			.save_with_executor(tx, &p)
			.await
			.map_err(DbError::from)?;
	}
	let version = SpaceBaseVersion::objects()
		.filter(SpaceBaseVersion::field_id().eq(layer.base_version_id))
		.all_with_executor(tx)
		.await
		.map_err(DbError::from)?
		.pop()
		.ok_or_else(|| Error::Conflict("pinned Space Base missing".into()))?;
	Ok(Some(to_binding(&p, &layer, version)?))
}

async fn end_incarnation(
	tx: &mut dyn TransactionExecutor,
	pod: &mut TaskPod,
	state: &str,
) -> Result<()> {
	pod.state = state.to_owned();
	pod.generation = pod
		.generation
		.checked_add(1)
		.ok_or_else(|| Error::Conflict("Pod generation exhausted".into()))?;
	pod.lease_expires_at = None;
	TaskPod::objects()
		.save_with_executor(tx, pod)
		.await
		.map_err(DbError::from)?;
	if let Some(id) = pod.layer_id {
		let mut layer = TaskLayer::objects()
			.filter(TaskLayer::field_id().eq(id))
			.select_for_update()
			.all_with_executor(tx)
			.await
			.map_err(DbError::from)?
			.pop()
			.ok_or_else(|| Error::Conflict("Task Layer missing".into()))?;
		layer.task_generation = layer
			.task_generation
			.checked_add(1)
			.ok_or_else(|| Error::Conflict("Task generation exhausted".into()))?;
		TaskLayer::objects()
			.save_with_executor(tx, &layer)
			.await
			.map_err(DbError::from)?;
	}
	Ok(())
}

pub(crate) async fn renew(
	tx: &mut dyn TransactionExecutor,
	pod: Uuid,
	generation: i64,
	now: DateTime<Utc>,
	ready: bool,
	stopped: bool,
) -> Result<bool> {
	let Some(mut p) = TaskPod::objects()
		.filter(TaskPod::field_id().eq(pod))
		.select_for_update()
		.all_with_executor(tx)
		.await
		.map_err(DbError::from)?
		.pop()
	else {
		return Ok(false);
	};
	if p.generation != generation || p.lease_expires_at.is_none() {
		return Ok(false);
	}
	let live = p.lease_expires_at.is_some_and(|d| d > Utc::now());
	if !live || stopped {
		end_incarnation(tx, &mut p, if stopped { "stopped" } else { "lost" }).await?;
		return Ok(false);
	}
	p.lease_expires_at = p.lease_expires_at.max(Some(now + LEASE_DURATION));
	p.state = if !ready {
		"provisioning"
	} else if p.task_id.is_some() {
		"running"
	} else {
		"pooled"
	}
	.into();
	TaskPod::objects()
		.save_with_executor(tx, &p)
		.await
		.map_err(DbError::from)?;
	Ok(live)
}

#[derive(serde::Deserialize)]
struct RenewalBatch {
	#[serde(default)]
	warm_pool_size: u8,
	observed_at: i64,
	pods: Vec<Renewal>,
}
#[derive(serde::Deserialize)]
struct Renewal {
	pod_id: Uuid,
	generation: i64,
	ready: bool,
	#[serde(default)]
	stopped: bool,
}

pub(crate) async fn maintain(store: &Store) -> Result<()> {
	use aidash_application::{
		ports::capabilities::runner::RunnerTransport,
		tenancy::{DeploymentScopeReason, TenancyScope},
	};
	let scope = TenancyScope::Deployment(DeploymentScopeReason::CapabilityMaintenance);
	let now = Utc::now();
	let mut tx = store.pool.begin(&scope).await?;
	let expired = TaskPod::objects()
		.filter(TaskPod::field_lease_expires_at().lte(now))
		.select_for_update()
		.all_with_executor(&mut *tx)
		.await
		.map_err(DbError::from)?;
	for mut pod in expired {
		end_incarnation(&mut *tx, &mut pod, "lost").await?;
	}
	tx.commit().await?;
	let reply = crate::bootstrap::operation_runner(store)?
		.request("GET", "/v3/task-pods/leases", None)
		.await?;
	let batch: RenewalBatch = serde_json::from_value(reply)?;
	let Some(at) = DateTime::<Utc>::from_timestamp(batch.observed_at, 0) else {
		return Ok(());
	};
	if at > Utc::now() + chrono::Duration::seconds(1) || at + LEASE_DURATION <= Utc::now() {
		return Ok(());
	}
	let mut tx = store.pool.begin(&scope).await?;
	for row in batch.pods {
		renew(
			&mut *tx,
			row.pod_id,
			row.generation,
			at,
			row.ready,
			row.stopped,
		)
		.await?;
	}
	tx.commit().await?;
	Ok(())
}

pub(crate) mod pool;

#[async_trait::async_trait]
impl aidash_application::scratch::space_base::TaskPodDirectory for Store {
	async fn placements(
		&self,
		space: Option<Uuid>,
		run: Option<Uuid>,
		operation: Option<Uuid>,
	) -> aidash_application::Result<Vec<TaskPlacement>> {
		lookup(self, space, run, operation)
			.await
			.map_err(Into::into)
	}
}

async fn lookup(
	store: &Store,
	space: Option<Uuid>,
	run: Option<Uuid>,
	operation: Option<Uuid>,
) -> Result<Vec<TaskPlacement>> {
	use aidash_application::tenancy::{DeploymentScopeReason, TenancyScope};
	use reinhardt::query::{
		Expr, ExprTrait as _, PostgresQueryBuilder, Query, QueryStatementBuilder as _,
	};
	let mut tx = store
		.control_pool
		.begin(&TenancyScope::Deployment(
			DeploymentScopeReason::CapabilityMaintenance,
		))
		.await?;
	let run = if let Some(id) = run {
		Some(id)
	} else if let Some(id) = operation {
		Some(
			crate::database::native::query_scalar::<Uuid>(
				&Query::select()
					.column("run_id")
					.from("core_operations")
					.and_where(Expr::col("id").eq(id))
					.to_string(PostgresQueryBuilder),
			)
			.scalar_optional(&mut *tx)
			.await?
			.ok_or_else(|| Error::NotFound("Pod Operation".into()))?,
		)
	} else {
		None
	};
	let mut query = TaskPod::objects().filter(TaskPod::field_task_id().is_not_null());
	if let Some(space) = space {
		query = query.filter(TaskPod::field_scratch_space_id().eq(space));
	}
	if let Some(run) = run {
		let task = crate::database::native::query_scalar::<Uuid>(
			&Query::select()
				.column("task_id")
				.from("task_executions")
				.and_where(Expr::col("id").eq(run))
				.to_string(PostgresQueryBuilder),
		)
		.scalar_optional(&mut *tx)
		.await?
		.ok_or_else(|| Error::NotFound("Task execution".into()))?;
		query = query.filter(TaskPod::field_task_id().eq(Some(task)));
	} else if space.is_none() {
		return Err(Error::Forbidden);
	}
	let mut placements = Vec::new();
	for pod in query
		.all_with_executor(&mut *tx)
		.await
		.map_err(DbError::from)?
	{
		let layer = TaskLayer::objects()
			.filter(TaskLayer::field_id().eq(pod.layer_id.ok_or(Error::Forbidden)?))
			.all_with_executor(&mut *tx)
			.await
			.map_err(DbError::from)?
			.pop()
			.ok_or(Error::Forbidden)?;
		let version = SpaceBaseVersion::objects()
			.filter(SpaceBaseVersion::field_id().eq(layer.base_version_id))
			.all_with_executor(&mut *tx)
			.await
			.map_err(DbError::from)?
			.pop()
			.ok_or(Error::Forbidden)?;
		placements.push(to_binding(&pod, &layer, version)?);
	}
	tx.commit().await?;
	Ok(placements)
}
