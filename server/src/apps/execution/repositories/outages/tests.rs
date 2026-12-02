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
	let stale = others[0].admit(timeout).await.unwrap();
	let concurrent = others[1].admit(timeout).await.unwrap();
	let initial = first.admit(timeout).await.unwrap();
	let wait = first
		.failed(initial, "rate_limit", Duration::seconds(60))
		.await
		.unwrap()
		.unwrap();
	assert!(wait.next_try >= wait.started_at + Duration::seconds(60));
	let member_wait = others[1]
		.failed(concurrent, "rate_limit", Duration::seconds(60))
		.await
		.unwrap()
		.unwrap();
	assert!(member_wait.next_try <= Utc::now() + Duration::seconds(30));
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
	// A cancelled representative releases its lease immediately, even if the
	// outstanding caller is still finishing network I/O.
	let cancelled = first.admit(timeout).await.unwrap();
	let mut tx = pool
		.begin(&TenancyScope::tenant("acme").unwrap())
		.await
		.unwrap();
	detach(&mut *tx, first.run).await.unwrap();
	tx.commit().await.unwrap();
	let rows = list(&pool, DeploymentScopeReason::DeploymentAdministratorList)
		.await
		.unwrap();
	assert_eq!(rows[0].waiting, 27);
	let next = others
		.iter()
		.find(|gate| gate.run == rows[0].representative)
		.unwrap();
	let elected = next.admit(timeout).await.unwrap();
	assert!(
		first
			.failed(cancelled, "unavailable", Duration::hours(8))
			.await
			.unwrap()
			.is_none()
	);
	assert!(next.admit(timeout).await.is_err());
	next.answered(elected).await;
	assert!(
		others[0]
			.failed(stale, "unavailable", Duration::hours(1))
			.await
			.unwrap()
			.is_none()
	);
	assert!(
		list(&pool, DeploymentScopeReason::DeploymentAdministratorList)
			.await
			.unwrap()
			.is_empty()
	);
	let mut parked: Vec<_> = others.iter().filter(|gate| gate.run != next.run).collect();
	parked.sort_by_key(|gate| gate.run);
	let tickets =
		futures_util::future::join_all(parked[..5].iter().map(|g| g.admit(timeout))).await;
	let tickets: Vec<_> = tickets
		.into_iter()
		.collect::<aidash_application::Result<_>>()
		.unwrap();
	// Even after the old time window elapses, four successes cannot release the next five.
	for (gate, ticket) in parked[..4].iter().zip(tickets.iter()) {
		gate.answered(*ticket).await;
	}
	tokio::time::sleep(std::time::Duration::from_secs(1)).await;
	assert!(parked[5].admit(timeout).await.is_err());
	parked[4].yield_retry(tickets[4]).await;
	let retry = parked[4].admit(timeout).await.unwrap();
	parked[4].answered(tickets[4]).await;
	assert!(parked[5].admit(timeout).await.is_err());
	parked[4].answered(retry).await;
	let tickets =
		futures_util::future::join_all(parked[5..10].iter().map(|g| g.admit(timeout))).await;
	let tickets: Vec<_> = tickets
		.into_iter()
		.collect::<aidash_application::Result<_>>()
		.unwrap();
	assert!(parked[10].admit(timeout).await.is_err());
	assert!(
		parked[5]
			.failed(tickets[0], "rate_limit", Duration::seconds(60))
			.await
			.unwrap()
			.is_some()
	);
	parked[6].answered(tickets[1]).await;
	assert!(parked[10].admit(timeout).await.is_err());
	let rows = list(&pool, DeploymentScopeReason::DeploymentAdministratorList)
		.await
		.unwrap();
	assert_eq!(rows[0].waiting, parked.len() - 5);
}

#[test]
fn old_release_rows_resume_in_confirmation_gated_groups() {
	let members: BTreeSet<_> = (0..7).map(|_| Uuid::new_v4()).collect();
	let state: State = serde_json::from_value(serde_json::json!({
		"generation": 2, "open": null, "release": [Utc::now(), 3, members]
	}))
	.unwrap();
	let release = state.release.unwrap();
	assert_eq!(release.members, members);
	assert_eq!(release.cohort.len(), 5);
}
