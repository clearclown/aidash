//! Visibility Epochs and Step Admission (ADR 0153).
use crate::endpoint::{EndpointFixture, endpoint};
use aidash_application::tenancy::TenancyScope;
use aidash_server::{Error, database::visibility::VisibilityEpoch};
use rstest::rstest;

const GATE_KEY: i64 = 71_153_001;

/// Units are found through their Tokio task, and a test's own future has none
/// (`tokio::task::try_id` is `None` under `block_on`), so each test runs in one.
async fn in_task(work: impl Future<Output = ()> + Send + 'static) {
	tokio::spawn(work).await.unwrap();
}

async fn commit_atomic_transaction(app: &EndpointFixture) {
	app.database
		.connection
		.execute(
			"UPDATE atomic_gate SET commit_epoch = commit_epoch + 1 WHERE singleton",
			vec![],
		)
		.await
		.unwrap();
}

#[rstest]
#[tokio::test]
async fn a_commit_refuses_the_unit_until_its_holder_resumes(#[future] endpoint: EndpointFixture) {
	// Arrange
	let app = endpoint.await;
	in_task(async move {
		let store = &app.runtime.store;
		let mut unit = VisibilityEpoch::begin_for(store, "test").await.unwrap();
		store
			.pool
			.begin(&TenancyScope::NoTenant)
			.await
			.unwrap()
			.commit()
			.await
			.unwrap();
		// Act
		commit_atomic_transaction(&app).await;
		let refused = store.pool.begin(&TenancyScope::NoTenant).await.err();
		// A caller that swallowed the first refusal is refused again.
		let still = store.pool.begin(&TenancyScope::NoTenant).await.err();
		let resumed = unit.resume(store).await;
		let next = store.pool.begin(&TenancyScope::NoTenant).await;
		// Assert
		assert!(
			matches!(refused, Some(Error::StaleInference)),
			"{refused:?}"
		);
		assert!(matches!(still, Some(Error::StaleInference)), "{still:?}");
		assert!(matches!(resumed, Err(Error::StaleInference)), "{resumed:?}");
		next.expect("the unit goes on from the fresh epoch once acknowledged")
			.commit()
			.await
			.unwrap();
	})
	.await;
}

#[rstest]
#[tokio::test]
async fn a_suspended_unit_is_not_checked_and_resume_reports_the_commit(
	#[future] endpoint: EndpointFixture,
) {
	// Arrange: a step during a model call records progress while suspended.
	let app = endpoint.await;
	in_task(async move {
		let store = &app.runtime.store;
		let mut unit = VisibilityEpoch::begin_for(store, "test").await.unwrap();
		unit.suspend().await.unwrap();
		commit_atomic_transaction(&app).await;
		// Act
		let progress = store.pool.begin(&TenancyScope::NoTenant).await;
		let resumed = unit.resume(store).await;
		// Assert
		progress
			.expect("a suspended unit does not check")
			.commit()
			.await
			.unwrap();
		assert!(matches!(resumed, Err(Error::StaleInference)), "{resumed:?}");
	})
	.await;
}

#[rstest]
#[tokio::test]
#[allow(clippy::disallowed_methods)] // An autocommit statement on purpose.
async fn an_autocommit_statement_under_a_unit_is_checked(#[future] endpoint: EndpointFixture) {
	// Arrange
	let app = endpoint.await;
	in_task(async move {
		let store = &app.runtime.store;
		let _unit = VisibilityEpoch::begin_for(store, "test").await.unwrap();
		commit_atomic_transaction(&app).await;
		// Act
		let refused = store
			.pool
			.connection()
			.fetch_one("SELECT 1 AS one", vec![])
			.await;
		// Assert
		let error = Error::from(refused.expect_err("the statement ran unchecked"));
		assert!(matches!(error, Error::StaleInference), "{error:?}");
	})
	.await;
}

#[rstest]
#[tokio::test]
async fn an_idle_unit_holds_nothing_a_commit_waits_for(#[future] endpoint: EndpointFixture) {
	// Arrange: a unit between transactions, as a step is during a model call.
	let app = endpoint.await;
	in_task(async move {
		let store = &app.runtime.store;
		let _unit = VisibilityEpoch::begin_for(store, "test").await.unwrap();
		let mut writer = app.database.connection.begin().await.unwrap();
		// Act
		let taken = writer
			.fetch_one(
				&format!("SELECT pg_try_advisory_xact_lock({GATE_KEY}) AS locked"),
				vec![],
			)
			.await
			.unwrap()
			.get::<bool>("locked")
			.unwrap();
		let refused = store.pool.begin(&TenancyScope::NoTenant).await;
		writer.rollback().await.unwrap();
		let admitted = store.pool.begin(&TenancyScope::NoTenant).await;
		// Assert
		assert!(taken, "an idle unit kept the commit out");
		let refused = refused.err();
		assert!(
			refused
				.as_ref()
				.is_some_and(|error| error.has_database_code("55P03")),
			"{refused:?}"
		);
		admitted.unwrap().commit().await.unwrap();
	})
	.await;
}

#[rstest]
#[tokio::test]
async fn a_transaction_in_flight_keeps_the_commit_out_until_it_ends(
	#[future] endpoint: EndpointFixture,
) {
	// Arrange
	let app = endpoint.await;
	in_task(async move {
		let store = &app.runtime.store;
		let _unit = VisibilityEpoch::begin_for(store, "test").await.unwrap();
		let in_flight = store.pool.begin(&TenancyScope::NoTenant).await.unwrap();
		let try_lock = format!("SELECT pg_try_advisory_xact_lock({GATE_KEY}) AS locked");
		let mut writer = app.database.connection.begin().await.unwrap();
		// Act
		let while_open = writer
			.fetch_one(&try_lock, vec![])
			.await
			.unwrap()
			.get::<bool>("locked")
			.unwrap();
		in_flight.commit().await.unwrap();
		let after = writer
			.fetch_one(&try_lock, vec![])
			.await
			.unwrap()
			.get::<bool>("locked")
			.unwrap();
		writer.rollback().await.unwrap();
		// Assert
		assert!(!while_open);
		assert!(after);
	})
	.await;
}

#[rstest]
#[tokio::test]
async fn steps_admitted_against_the_work_pool_never_time_out(#[future] endpoint: EndpointFixture) {
	// Arrange: many more slots than the pool can serve, each step holding an
	// outer and an inner transaction at once, as the authority lease and a
	// tool call do.
	let app = endpoint.await;
	in_task(async move {
		let store = app.runtime.store.clone();
		let admission =
			std::sync::Arc::new(aidash_server::database::admission::StepAdmission::new(
				store.pool.usage().max as usize,
				1,
			));
		// Act
		let steps = (0..64).map(|_| {
			let store = store.clone();
			let admission = admission.clone();
			tokio::spawn(async move {
				let _admitted = admission.admit().await;
				let outer = store.pool.begin(&TenancyScope::NoTenant).await?;
				let inner = store.pool.begin(&TenancyScope::NoTenant).await?;
				tokio::time::sleep(std::time::Duration::from_millis(20)).await;
				inner.commit().await?;
				outer.commit().await?;
				Ok::<_, Error>(())
			})
		});
		let results = tokio::time::timeout(
			std::time::Duration::from_secs(60),
			futures_util::future::join_all(steps),
		)
		.await
		.expect("admitted steps finished");
		// Assert: no acquire timed out, under any name.
		for result in results {
			result.unwrap().unwrap();
		}
	})
	.await;
}
