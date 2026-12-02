//! Deliver durable Stint-end events, including pauses initiated outside the harness.
use super::*;
use crate::apps::execution::models::task_pods::LayerCheckpoint;
use aidash_application::tenancy::{DeploymentScopeReason, TenancyScope};
use aidash_domain::capabilities::Digest;
use reinhardt::query::{
	Expr, ExprTrait as _, LockBehavior, LockType, Order, PostgresQueryBuilder, Query,
	QueryStatementBuilder as _,
};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncSeekExt as _, AsyncWriteExt as _};

pub(crate) async fn deliver(store: &Store) -> Result<()> {
	let mut tx = store
		.control_pool
		.begin(&TenancyScope::Deployment(
			DeploymentScopeReason::CapabilityMaintenance,
		))
		.await?;
	let queued = crate::database::native::query_scalar::<Uuid>(
		&Query::select()
			.column("id")
			.from("execution_layer_checkpoints")
			.and_where(Expr::col("state").is_in(["pending", "uploaded"]))
			.order_by("ended_at", Order::Asc)
			.limit(1)
			.lock(LockType::Update)
			.lock_behavior(LockBehavior::SkipLocked)
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut *tx)
	.await?;
	let Some(id) = queued else { return Ok(()) };
	let mut event = LayerCheckpoint::objects()
		.filter(LayerCheckpoint::field_id().eq(id))
		.all_with_executor(&mut *tx)
		.await
		.map_err(DbError::from)?
		.pop()
		.ok_or(Error::Forbidden)?;
	let pod = TaskPod::objects()
		.filter(TaskPod::field_id().eq(event.pod_id))
		.all_with_executor(&mut *tx)
		.await
		.map_err(DbError::from)?
		.pop()
		.ok_or(Error::Forbidden)?;
	let mut layer = TaskLayer::objects()
		.filter(TaskLayer::field_id().eq(event.layer_id))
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
	let mut binding = to_binding(&pod, &layer, version)?;
	binding.fence.pod_generation = generation(event.pod_generation)?;
	binding.fence.task_generation = generation(event.task_generation)?;
	let runner = crate::bootstrap::operation_runner(store)?;
	let external =
		|e: aidash_application::ports::capabilities::execution_pod::ExecutionPodError| {
			Error::External(e.to_string())
		};
	let same_generation =
		layer.task_generation == event.task_generation && pod.generation == event.pod_generation;
	if event.state == "uploaded" {
		if same_generation {
			runner
				.release_checkpoint(&binding, id)
				.await
				.map_err(external)?;
		}
		event.state = "saved".into();
	} else if !same_generation {
		event.state = "lost".into();
	} else {
		let meta = runner.checkpoint(&binding, id).await.map_err(external)?;
		if meta["local"] == false {
			event.state = "network".into();
		} else {
			let bytes = meta["bytes"]
				.as_u64()
				.ok_or_else(|| Error::Invalid("missing archive size".into()))?;
			let digest: Digest = meta["digest"]
				.as_str()
				.and_then(|s| s.parse().ok())
				.ok_or_else(|| Error::Invalid("invalid archive digest".into()))?;
			let mut file = tokio::fs::File::from_std(tempfile::tempfile()?);
			let mut sha = Sha256::new();
			let mut offset = 0;
			while offset < bytes {
				let chunk = runner
					.checkpoint_chunk(&binding, id, offset)
					.await
					.map_err(external)?;
				if chunk.is_empty() || chunk.len() as u64 > bytes - offset {
					return Err(Error::Invalid("truncated Task Layer archive".into()));
				}
				offset += chunk.len() as u64;
				sha.update(&chunk);
				file.write_all(&chunk).await?;
			}
			if Digest::from_bytes(sha.finalize().into()) != digest {
				return Err(Error::Invalid("Task Layer checksum mismatch".into()));
			}
			file.rewind().await?;
			bases::store_content(store, &mut tx, &event.tenant, digest, bytes, Box::pin(file))
				.await?;
			// Reload under lock so a concurrent lease loss cannot restore an old generation.
			layer = TaskLayer::objects()
				.filter(TaskLayer::field_id().eq(event.layer_id))
				.select_for_update()
				.all_with_executor(&mut *tx)
				.await
				.map_err(DbError::from)?
				.pop()
				.ok_or(Error::Forbidden)?;
			layer.stint_delta = Some(digest.to_string());
			TaskLayer::objects()
				.save_with_executor(&mut *tx, &layer)
				.await
				.map_err(DbError::from)?;
			event.state = "uploaded".into();
			event.digest = Some(digest.to_string());
		}
	}
	LayerCheckpoint::objects()
		.save_with_executor(&mut *tx, &event)
		.await
		.map_err(DbError::from)?;
	tx.commit().await?;
	Ok(())
}
