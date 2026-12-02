//! Completion Checks (#112) are the one command left on the Runner's
//! per-command `/v1` path. The capability worker journals the dispatch before
//! sending, follows the Runner's report, and treats a changed Runner journal
//! identity or a lost operation as an unknown outcome that is never resent.
use super::*;
use aidash_server::domain::{Run, RunPhase};

const VERSION: &str = "3.0.0";

/// Make the research Agent's next version end its work with one Check.
async fn checked_agent(p: &mut Pod) {
	let tenant = aidash_domain::tenancy::TenantName::new("acme").unwrap();
	let mut agent =
		p.f.registry
			.get(&tenant, "research", "1.1.0")
			.await
			.unwrap();
	agent.version = VERSION.into();
	agent.binding_normalization = None;
	agent.config["completion"] = json!({"version":"checks/1","checks":[{"name":"tests",
		"capability":"shell","command":"cargo test --offline","when":"always"}]});
	let (status, result) = p.post("/api/registry", json!(agent)).await;
	assert_eq!(status, 200, "{result}");
	let (status, result) = p
		.post(
			"/api/authorization/acme/catalog",
			json!({"node":aidash_domain::nodes::NodeName::derived("acme"),
				"entry":{"id":"research","version":VERSION},"expected_revision":0,"enabled":true}),
		)
		.await;
	assert_eq!(status, 200, "{result}");
	p.policy["subjects"][aidash_server::domain::qualified_agent(
		&aidash_domain::nodes::NodeAddress::derived(p.f.config.deployment.as_str(), "acme"),
		"research",
		VERSION,
	)] = json!({"kind":"agent", "node": aidash_domain::nodes::NodeName::derived("acme")});
	common::replace_policy(&p.f.store, "acme", p.policy.clone()).await;
}

/// A healthy `/v1` Runner whose probes match this Deployment's profile.
fn healthy(p: &Pod, instance: Uuid) {
	let profile = &p.f.store.capabilities.0;
	let mut runner = p.runner.lock();
	runner.instance = Some(instance);
	runner.probe = json!({
		"protocol":"aidash-runner/1","verified":true,"image":"stub","runtime_class":"stub",
		"probe":{"resources":{"cpu":profile.cpu,"memory_bytes":profile.memory_bytes,"swap_bytes":0,
			"processes":profile.processes,"working_bytes":profile.working_bytes,
			"temporary_bytes":profile.temporary_bytes}},
	});
}

async fn delegate(p: &Pod) -> Run {
	let (status, result) = p
		.post(
			&format!("/api/tasks/{}/delegate", p.task),
			json!({"node_id":p.f.config.deployment,"agent":{"id":"research","version":VERSION}}),
		)
		.await;
	assert_eq!(status, 200, "{result}");
	p.f.store.runs(&TEST_FIXTURE).await.unwrap().remove(0)
}

/// The Check operation the Completion Gate started for a Run.
async fn check(p: &Pod, run: Uuid) -> Option<(Uuid, String, Value, Option<String>)> {
	sqlx::query_as(
		"SELECT id, state, result, runner_instance FROM core_operations WHERE run_id = $1 AND kind = 'verification'",
	)
	.bind(run)
	.fetch_optional(p.f.store.pool.fixture_driver())
	.await
	.unwrap()
}

/// Step the Run until `done` holds for its Check.
async fn until_check(
	p: &Pod,
	run: Uuid,
	done: impl Fn(&str, &Value) -> bool,
) -> (Uuid, String, Value, Option<String>) {
	let harness = aidash_server::harness::Harness {
		federation: p.f.clone(),
	};
	let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
	loop {
		harness.worker_once().await.unwrap();
		if let Some(found) = check(p, run).await
			&& done(&found.1, &found.2)
		{
			return found;
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"Check did not settle: {:?} {:?}",
			check(p, run).await,
			p.f.store.run(&TEST_FIXTURE, run).await.unwrap().state
		);
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
}

#[rstest::rstest]
#[tokio::test]
async fn a_passing_check_is_journaled_dispatched_once_and_completes_the_run(#[future] pod: Pod) {
	let mut p = pod.await;
	checked_agent(&mut p).await;
	let instance = Uuid::new_v4();
	healthy(&p, instance);
	let run = delegate(&p).await;
	let _worker = CapabilityWorker::start(&p);

	// The Runner holds the Check and reports it running, then passed.
	let (id, _, _, recorded) = until_check(&p, run.id, |state, _| {
		state == "running" || state == "submitted" && p.runner.calls("/v1/operations") > 0
	})
	.await;
	assert_eq!(
		recorded,
		Some(instance.to_string()),
		"the dispatch names the journal"
	);
	p.runner.lock().check = Some(json!({
		"status":"completed","termination_confirmed":true,"executed":true,
		"stdout":base64::Engine::encode(&base64::engine::general_purpose::STANDARD, "test result: ok\n"),
		"exit_code":0,"truncated":false,"started_at":100.0,"finished_at":101.5,
	}));
	let (_, state, result, _) = until_check(&p, run.id, |state, _| state == "completed").await;

	assert_eq!(state, "completed");
	assert!(
		result["preview"]
			.as_str()
			.unwrap()
			.contains("test result: ok"),
		"{result}"
	);
	assert_eq!(result["exit_code"], 0);
	assert_eq!(result["runtime_millis"], 1500);
	let dispatched = p.runner.bodies("/v1/operations");
	assert_eq!(dispatched.len(), 1, "{dispatched:?}");
	assert_eq!(dispatched[0]["operation_id"], id.to_string());
	assert_eq!(dispatched[0]["kind"], "verify");
	assert_eq!(dispatched[0]["code"], "cargo test --offline");
	assert_eq!(dispatched[0]["usage_tenant"], "acme");
	// The gate accepts the candidate once the Check passed.
	let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
	let harness = aidash_server::harness::Harness {
		federation: p.f.clone(),
	};
	loop {
		harness.worker_once().await.unwrap();
		let current = p.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
		if current.phase() == RunPhase::Completed {
			break;
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"Run did not complete: {:?} {:?}",
			current.error,
			current.context.final_completion
		);
		tokio::time::sleep(Duration::from_millis(100)).await;
	}
	p.close().await;
}

#[derive(Debug, Clone, Copy)]
enum Loss {
	JournalReplaced,
	OperationForgotten,
}

/// A Runner restart that replaced its journal, or a Runner that no longer
/// knows an accepted Check, leaves the outcome unknown: the Check ends
/// uncertain, is never resent, and the Run does not complete on it.
#[rstest::rstest]
#[case::the_journal_identity_changed(Loss::JournalReplaced, "runner journal identity changed")]
#[case::the_runner_forgot_the_check(
	Loss::OperationForgotten,
	"runner lost a previously accepted operation"
)]
#[tokio::test]
async fn a_check_the_runner_lost_ends_uncertain_and_is_not_resent(
	#[case] loss: Loss,
	#[case] reason: &str,
	#[future] pod: Pod,
) {
	let mut p = pod.await;
	checked_agent(&mut p).await;
	let instance = Uuid::new_v4();
	healthy(&p, instance);
	let run = delegate(&p).await;
	let _worker = CapabilityWorker::start(&p);
	until_check(&p, run.id, |_, _| p.runner.calls("/v1/operations") > 0).await;

	match loss {
		Loss::JournalReplaced => healthy(&p, Uuid::new_v4()),
		Loss::OperationForgotten => p.runner.lock().check = None,
	}
	let (_, state, result, _) = until_check(&p, run.id, |state, _| state == "uncertain").await;

	assert_eq!(result["error"], reason, "{loss:?}: {result}");
	assert_eq!(state, "uncertain");
	tokio::time::sleep(Duration::from_millis(900)).await;
	assert_eq!(
		p.runner.calls("/v1/operations"),
		1,
		"an unknown outcome is not resent"
	);
	let current = p.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	assert_ne!(current.phase(), RunPhase::Completed);
	p.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_refused_check_records_the_reason_without_accepting_completion(#[future] pod: Pod) {
	let mut p = pod.await;
	checked_agent(&mut p).await;
	healthy(&p, Uuid::new_v4());
	let run = delegate(&p).await;
	let _worker = CapabilityWorker::start(&p);
	until_check(&p, run.id, |_, _| p.runner.calls("/v1/operations") > 0).await;
	p.runner.lock().check = Some(json!({
		"status":"failed","termination_confirmed":true,"executed":false,
		"error":{"code":"CHECK_NOT_STARTED","message":"the Runner could not start the Check"},
	}));

	let (_, _, result, _) = until_check(&p, run.id, |state, _| state == "failed").await;

	assert_eq!(result["error"]["code"], "CHECK_NOT_STARTED");
	assert_eq!(result["termination_confirmed"], true);
	assert_eq!(result["effects_may_have_occurred"], false);
	assert_eq!(p.runner.calls("/v1/operations"), 1);
	let current = p.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	assert_ne!(current.phase(), RunPhase::Completed);
	p.close().await;
}
