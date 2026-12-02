use super::*;
use crate::apps::execution::test_database::{DatabaseFixture, database};
use aidash_application::scratch::space_base::SpaceBaseRepository;
use aidash_domain::{capabilities::Digest, nodes::DeploymentId};
use reinhardt::query::{
	Expr, ExprTrait as _, PostgresQueryBuilder, Query, QueryStatementBuilder as _,
};

#[rstest::rstest]
#[tokio::test]
async fn placement_serializes_capacity_and_fences_a_lost_writer(
	#[future] database: DatabaseFixture,
) {
	let db = database.await;
	let scope = db.tenant("acme").await;
	let mut store = Store::from_pool(
		db.connection.clone().into_postgres().unwrap(),
		DeploymentId::parse("aidash://pod-placement").unwrap(),
	)
	.await
	.unwrap();
	let root = tempfile::tempdir().unwrap();
	store.capabilities = store
		.capabilities
		.clone()
		.with_blob_store(std::sync::Arc::new(
			aidash_integrations::blob_store::LocalBlobStore::new(root.path()).unwrap(),
		));
	let mut tx = store.control_pool.begin(&scope).await.unwrap();
	let space = crate::database::native::query_scalar::<Uuid>(
		&Query::select()
			.column("id")
			.from("scratch_spaces")
			.and_where(Expr::col("is_default").eq(true))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(&mut *tx)
	.await
	.unwrap();
	tx.commit().await.unwrap();
	let settings = ExecutionPodSettings {
		command_slots: 8,
		scratch_space_id: space.to_string(),
		image: format!("host/image@sha256:{}", "a".repeat(64)),
		cpu: 1,
		memory_bytes: 2 << 30,
		capacity_bytes: 40 << 30,
		docker_enabled: false,
		tenant_id: Some("acme".into()),
	};
	let first_task = Uuid::new_v4();
	let allocate = async |task| {
		let mut tx = store.control_pool.begin(&scope).await.unwrap();
		let allocation = place(&store, &mut tx, "acme", space, task, &settings)
			.await
			.unwrap();
		tx.commit().await.unwrap();
		allocation
	};
	let (a, b) = tokio::join!(allocate(first_task), allocate(first_task));
	let a = a.unwrap();
	assert_eq!(Some(a.clone()), b);
	assert!(allocate(Uuid::new_v4()).await.is_none());
	let mut tx = store.control_pool.begin(&scope).await.unwrap();
	assert!(
		!renew(&mut *tx, a.fence.pod_id, 7, Utc::now(), true, false)
			.await
			.unwrap()
	);
	assert!(
		renew(&mut *tx, a.fence.pod_id, 1, Utc::now(), true, false)
			.await
			.unwrap()
	);
	assert!(
		!renew(&mut *tx, a.fence.pod_id, 1, Utc::now(), false, true)
			.await
			.unwrap()
	);
	tx.commit().await.unwrap();
	let resumed = allocate(first_task).await.unwrap();
	assert_eq!(resumed.layer_id, a.layer_id);
	assert_eq!(resumed.fence.task_generation.get(), 2);
	assert_eq!(resumed.fence.pod_generation.get(), 2);
	let expected: Digest = a.base_manifest.parse().unwrap();
	let other = Digest::from_bytes([1; 32]);
	assert!(
		store
			.publish("acme", space, Some(other), &SpaceBaseManifest::default())
			.await
			.is_err()
	);
	assert_eq!(
		store
			.publish("acme", space, Some(expected), &SpaceBaseManifest::default())
			.await
			.unwrap(),
		expected
	);
}
