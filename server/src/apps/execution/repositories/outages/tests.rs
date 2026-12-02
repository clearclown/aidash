use super::*;
use crate::apps::execution::test_database::{DatabaseFixture, database};

#[rstest::rstest]
#[tokio::test]
async fn shared_retry_survives_restart_and_releases_provider_runs_in_waves(
	#[future] database: DatabaseFixture,
) {
	let database = database.await;
	let pool = database.pool().await;
	let restarted = database.pool().await;
	let first = Gate::new(
		&pool,
		"acme",
		"Provider",
		&["connection-one"],
		Uuid::new_v4(),
	);
	let others: Vec<_> = (0..27)
		.map(|_| {
			Gate::new(
				&restarted,
				"acme",
				"Provider",
				&["connection-one"],
				Uuid::new_v4(),
			)
		})
		.collect();
	let timeout = Duration::seconds(10);
	let initial = first.admit(timeout).await.unwrap();
	let wait = first
		.failed(initial, "rate_limit", Duration::seconds(60))
		.await
		.unwrap()
		.unwrap();
	assert!(wait.next_try >= wait.started_at + Duration::seconds(60));
	let joined =
		futures_util::future::join_all(others.iter().map(|gate| gate.admit(timeout))).await;
	assert!(joined.into_iter().all(|result| matches!(result, Err(aidash_application::Error::Port(source)) if source.is::<DependencyWait>())));
	let rows = list(&pool, DeploymentScopeReason::DeploymentAdministratorList)
		.await
		.unwrap();
	assert_eq!(rows.len(), 1);
	assert_eq!(rows[0].waiting, 28);
	assert_eq!(rows[0].representative, first.run);
	assert!(
		Gate::new(&pool, "another", "Provider", &["connection-one"], first.run)
			.admit(timeout)
			.await
			.is_ok()
	);
	assert!(
		Gate::new(&pool, "acme", "Provider", &["connection-two"], first.run)
			.admit(timeout)
			.await
			.is_ok()
	);
	// Advance the saved retry deadline without sleeping for the provider's minute.
	first
		.change(|state| state.open.as_mut().unwrap().due = Utc::now())
		.await
		.unwrap();
	let elected = first.admit(timeout).await.unwrap();
	assert!(first.admit(timeout).await.is_err());
	first.answered(elected).await;
	assert!(
		list(&pool, DeploymentScopeReason::DeploymentAdministratorList)
			.await
			.unwrap()
			.is_empty()
	);
	for gate in &others[..4] {
		assert!(gate.admit(timeout).await.is_ok());
	}
	assert!(others[4].admit(timeout).await.is_err());
	tokio::time::sleep(std::time::Duration::from_secs(1)).await;
	assert!(others[4].admit(timeout).await.is_ok());
}
