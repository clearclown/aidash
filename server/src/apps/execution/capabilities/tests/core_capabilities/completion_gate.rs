//! Completion Gate evidence and reviews through the real Harness, scheduler
//! and PostgreSQL. The model supplies candidate text and the runner reports
//! Check results through their respective HTTP interfaces.
use super::deferred_exposure_tests::{CHAT, Reply, chat_response, msw_endpoint, settled};
use super::*;
use aidash_server::{
	domain::{Run, RunPhase},
	harness::Harness,
};
use reinhardt::query::{Alias, Expr, PostgresQueryBuilder, Query};
use reinhardt_test::msw::{MockResponse, MockServiceWorker, rest};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const VERSION: &str = "3.0.0";
const CLAIM: &str = "All tests pass ✅";

struct Gate {
	c: CoreFixture,
	provider: Arc<MockServiceWorker>,
}

#[rstest::fixture]
fn gate_provider() -> Shared<BoxFuture<'static, Arc<MockServiceWorker>>> {
	async move {
		let provider = MockServiceWorker::new();
		let turns = AtomicUsize::new(0);
		provider.handle(rest::post(CHAT).respond_with(move |_| {
			let turn = turns.fetch_add(1, Ordering::Relaxed);
			let answer = if turn == 0 {
				CLAIM
			} else {
				"Here is the corrected answer."
			};
			chat_response(turn + 1, Reply::Text(answer))
		}));
		provider.start().await;
		Arc::new(provider)
	}
	.boxed()
	.shared()
}

#[rstest::fixture]
async fn gate_fixture(
	#[from(gate_provider)] provider: Shared<BoxFuture<'static, Arc<MockServiceWorker>>>,
	#[from(capability_fixture)]
	#[with("aidash://completion",msw_endpoint(provider.clone()))]
	core: CoreFuture,
) -> Gate {
	configure(core.await, provider.await, "always").await
}

/// `when` is the Check's `when`: `always` or `content_changed`.
async fn configure(mut c: CoreFixture, provider: Arc<MockServiceWorker>, when: &str) -> Gate {
	// The fixture's research Agent plus a Completion Policy the model never sees.
	let mut agent =
		c.f.registry
			.get(
				&aidash_domain::tenancy::TenantName::new("acme").unwrap(),
				"research",
				"1.1.0",
			)
			.await
			.unwrap();
	agent.version = VERSION.into();
	agent.binding_normalization = None;
	agent.config["instructions"] = json!("Answer the task. Completion Checks verify it.");
	agent.config["completion"] = json!({"version":"checks/1","checks":[{"name":"tests",
		"capability":"shell","command":"printf 'completion check\\n'","when":when}],
		"repair_allowance":1});
	let (status, result) = request(&c.app, &c.token, "POST", "/api/registry", json!(agent)).await;
	assert_eq!(status, 200, "{result}");
	let (status, result) = request(
		&c.app,
		&c.token,
		"POST",
		"/api/authorization/acme/catalog",
		json!({"node":aidash_domain::nodes::NodeName::derived("acme"),"entry":{"id":"research","version":VERSION},"expected_revision":0,"enabled":true}),
	)
	.await;
	assert_eq!(status, 200, "{result}");
	c.policy["subjects"][aidash_server::domain::qualified_agent(
		&aidash_domain::nodes::NodeAddress::derived(c.f.config.deployment.as_str(), "acme"),
		"research",
		VERSION,
	)] = json!({"kind":"agent", "node": aidash_domain::nodes::NodeName::derived("acme")});
	crate::common::replace_policy(&c.f.store, "acme", c.policy.clone()).await;
	Gate { c, provider }
}

impl Gate {
	async fn delegate(&self) -> Run {
		let (status, result) = request(
			&self.c.app,
			&self.c.token,
			"POST",
			&format!("/api/tasks/{}/delegate", self.c.task),
			json!({"node_id":self.c.f.config.deployment,"agent":{"id":"research","version":VERSION}}),
		)
		.await;
		assert_eq!(status, 200, "{result}");
		self.c
			.f
			.store
			.runs(&TEST_FIXTURE)
			.await
			.unwrap()
			.into_iter()
			.find(|run| run.task_id == self.c.task)
			.unwrap()
	}
	/// Step on a fresh Harness, through the scheduler's own lease, until `done`
	/// holds for the stored Run.
	async fn drive(&self, id: Uuid, done: impl Fn(&Run) -> bool) -> Run {
		let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
		loop {
			Harness {
				federation: self.c.f.clone(),
			}
			.worker_once()
			.await
			.unwrap();
			let run = self.c.f.store.run(&TEST_FIXTURE, id).await.unwrap();
			if done(&run) {
				return run;
			}
			assert!(
				!matches!(
					run.phase(),
					RunPhase::Completed | RunPhase::Failed | RunPhase::Cancelled
				),
				"error={:?} state={:?}",
				run.error,
				run.state
			);
			assert!(
				tokio::time::Instant::now() < deadline,
				"run stalled: phase={} state={:?} completion={:?}",
				run.phase(),
				run.state,
				run.context.completion
			);
			tokio::time::sleep(std::time::Duration::from_millis(100)).await;
		}
	}
	/// `(prompt, response, answered_by)` of a human request.
	async fn human_request(&self, id: Uuid) -> (String, Option<Value>, Option<String>) {
		sqlx::query_as(
			&Query::select()
				.columns(["prompt", "response", "answered_by"].map(Alias::new))
				.from(Alias::new("human_requests"))
				.and_where(Expr::col(Alias::new("id")).eq(Expr::value(id)))
				.to_string(PostgresQueryBuilder),
		)
		.fetch_one(self.c.f.store.pool.fixture_driver())
		.await
		.unwrap()
	}
	async fn close(self) {
		self.provider.verify();
		self.c.close().await;
	}
}

/// AC 4 of #112 on a node whose Checks cannot run: the model's claim pauses
/// for a Completion Review instead of completing the Task. A new message
/// wakes the waiting Run, which answers the stale review itself, and the
/// model's next answer is reviewed again.
#[rstest::rstest]
#[tokio::test]
async fn new_input_supersedes_a_review_of_a_check_this_node_cannot_run(
	#[future] gate_fixture: Gate,
) {
	// Arrange
	let g = gate_fixture.await;
	let run = g.delegate().await;
	let run = g
		.drive(run.id, |run| run.context.completion.review.is_some())
		.await;
	let first = run.context.completion.review.unwrap();
	let (prompt, response, _) = g.human_request(first).await;
	assert!(
		prompt.starts_with("Completion Review: Check tests could not run"),
		"{prompt}"
	);
	assert_eq!(response, None);
	assert_eq!(run.context.completion.attempts, 0, "no Check started");
	assert_eq!(run.context.completion.reviews, 1);
	// Act
	let (status, body) = request(
		&g.c.app,
		&g.c.token,
		"POST",
		&format!("/api/executions/{}/message", run.id),
		json!({"content":"Use the fixture data instead","idempotency_key":Uuid::new_v4()}),
	)
	.await;
	assert_eq!(status, 200, "{body}");
	let run = g
		.drive(run.id, |run| {
			run.context
				.completion
				.review
				.is_some_and(|review| review != first)
		})
		.await;
	// Assert: the stale review was answered on the Run's behalf, and the new
	// candidate went to a person again rather than completing the Task.
	let (_, response, answered_by) = g.human_request(first).await;
	assert_eq!(response, Some(json!({"superseded":true})));
	assert_eq!(answered_by.as_deref(), Some("system"));
	assert_eq!(run.context.completion.reviews, 2);
	assert_ne!(run.phase(), RunPhase::Completed);
	let requests = g.provider.calls_to(CHAT).all();
	assert_eq!(requests.len(), 2, "the new input formed a new candidate");
	assert!(
		requests[1]
			.body_json::<Value>()
			.unwrap()
			.to_string()
			.contains("Use the fixture data instead"),
		"{:?}",
		requests[1]
	);
	g.close().await;
}

#[derive(Clone, Copy)]
enum VerificationCase {
	Reworded,
	RepairExhausted,
}

pub(super) const RUNNER_INSTANCE: &str = "76e6941d-07c1-4d01-a3bc-c9a831e13ba6";

/// Expose the real Runner protocol to the operation worker. Only the
/// sandbox's health and command result are supplied by the test.
#[rstest::fixture]
pub(super) fn check_runner() -> Shared<BoxFuture<'static, Arc<MockServiceWorker>>> {
	async move {
		let runner = MockServiceWorker::new();
		runner.handle(
			rest::get("/v1/allocations/receipts").respond(MockResponse::json(json!({
				"instance":RUNNER_INSTANCE,"receipts":[],"next_after":"","pending_evidence":0
			}))),
		);
		runner.start().await;
		Arc::new(runner)
	}
	.boxed()
	.shared()
}

pub(super) const SHELL_PROFILE_CHILD: &str = "AIDASH_SHELL_PROFILE_TEST_CHILD";

pub(super) async fn run_with_shell_profile() {
	// Registry seeding reads the process environment. Use a child process
	// instead of changing it while other integration tests are running.
	let directory = tempfile::tempdir().unwrap();
	let profile = directory.path().join("profile.json");
	std::fs::write(
		&profile,
		json!({
			"admission":true,"storage":directory.path().join("storage"),
			"runner":{"endpoint":"http://127.0.0.1:19999","token_env":"AIDASH_COMMAND_CLEANUP_TEST_TOKEN",
				"image":"stub","runtime_class":"stub","namespace":"stub"}
		})
		.to_string(),
	)
	.unwrap();
	let thread = std::thread::current();
	let test = thread.name().expect("libtest names its test thread");
	let output = tokio::process::Command::new(std::env::current_exe().unwrap())
		.args(["--exact", test, "--nocapture"])
		.env("AIDASH_CAPABILITY_PROFILE", profile)
		.env(SHELL_PROFILE_CHILD, "1")
		.output()
		.await
		.unwrap();
	assert!(
		output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
		"{}{}",
		String::from_utf8_lossy(&output.stdout),
		String::from_utf8_lossy(&output.stderr)
	);
}

#[rstest::rstest]
#[case::reworded(VerificationCase::Reworded)]
#[case::repair_exhausted(VerificationCase::RepairExhausted)]
#[tokio::test]
async fn completion_evidence_follows_mounted_files_and_the_repair_allowance(
	#[case] case: VerificationCase,
	gate_provider: Shared<BoxFuture<'static, Arc<MockServiceWorker>>>,
	check_runner: Shared<BoxFuture<'static, Arc<MockServiceWorker>>>,
	#[from(capability_fixture)]
	#[with("aidash://completion",msw_endpoint(gate_provider.clone()),FixtureRunner::Stub(msw_endpoint(check_runner.clone())))]
	core: CoreFuture,
	worker_control: WorkerControl,
) {
	use aidash_domain::completion::{CheckOutcome, CompletionBasis};
	use base64::{Engine, engine::general_purpose::STANDARD};
	use reinhardt_test::msw::UrlMatcher;

	if std::env::var_os(SHELL_PROFILE_CHILD).is_none() {
		run_with_shell_profile().await;
		return;
	}
	let gate = Box::pin(configure(core.await, gate_provider.await, "always")).await;
	let runner = check_runner.await;
	let profile = &gate.c.f.store.capabilities.0;
	runner.handle(rest::get("/v1/health").respond(MockResponse::json(json!({
		"protocol":"aidash-runner/1","verified":true,"python_verified":true,
		"image":"stub","runtime_class":"stub","instance":RUNNER_INSTANCE,
		"probe":{"resources":{"cpu":profile.cpu,"memory_bytes":profile.memory_bytes,
			"swap_bytes":0,"processes":profile.processes,"working_bytes":profile.working_bytes,
			"temporary_bytes":profile.temporary_bytes}}
	}))));
	let failing = matches!(case, VerificationCase::RepairExhausted);
	runner.handle(
		rest::post("/v1/operations")
			.expect(match case {
				VerificationCase::Reworded => 1,
				VerificationCase::RepairExhausted => 2,
			})
			.respond(MockResponse::json(json!({
				"status":"completed","termination_confirmed":true,"exit_code":i32::from(failing),
				"stdout":STANDARD.encode(if failing {"fixture assertion failed"} else {"check passed"}),
				"started_at":1.0,"terminated_at":1.25
			}))),
	);
	runner.handle(
		rest::post(UrlMatcher::regex(r"^/v1/operations/[^/]+/ack$"))
			.respond(MockResponse::json(json!({"acknowledged":true}))),
	);
	let worker = CapabilityWorker {
		stop: worker_control.stop,
		handle: tokio::spawn(aidash_server::capabilities::operations::run(
			gate.c.f.store.clone(),
			worker_control.receiver,
		)),
	};

	let run = gate.delegate().await;
	let started = gate
		.drive(run.id, |run| {
			run.context.completion.pending.is_some() || run.context.completion.review.is_some()
		})
		.await;
	let pending = started
		.context
		.completion
		.pending
		.as_ref()
		.unwrap_or_else(|| panic!("Check did not start: {started:?}"));
	let first_digest = pending.subject.content_digest.clone();
	let ack = format!("/v1/operations/{}/ack", pending.operation_id);
	let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
	while runner.calls_to(ack.as_str()).count() == 0 {
		assert!(
			tokio::time::Instant::now() < deadline,
			"Check did not settle"
		);
		tokio::time::sleep(Duration::from_millis(50)).await;
	}

	match case {
		VerificationCase::Reworded => {
			let (status, response) = request(
				&gate.c.app,
				&gate.c.token,
				"POST",
				&format!("/api/executions/{}/message", run.id),
				json!({"content":"Reword the answer without changing files.","idempotency_key":Uuid::new_v4()}),
			)
			.await;
			assert_eq!(status, 200, "{response}");
		}
		VerificationCase::RepairExhausted => {}
	}

	let final_run = gate
		.drive(run.id, |run| {
			settled(run) || run.context.completion.review.is_some()
		})
		.await;
	let progress = &final_run.context.completion;
	let requests = gate.provider.calls_to(CHAT).all();
	let checks = runner.calls_to("/v1/operations").all();
	for check in &checks {
		let request: Value = check.body_json().unwrap();
		assert_eq!(request["kind"], "verify");
		assert_eq!(request["code"], "printf 'completion check\\n'");
	}
	match case {
		VerificationCase::Reworded => {
			assert_eq!(requests.len(), 2);
			assert!(
				requests[1]
					.body_json::<Value>()
					.unwrap()
					.to_string()
					.contains("Reword the answer without changing files.")
			);
			assert_eq!(progress.attempts, 1);
			assert_eq!(progress.evidence.len(), 1);
			assert_eq!(progress.evidence[0].subject.content_digest, first_digest);
		}
		VerificationCase::RepairExhausted => {
			assert_eq!(progress.attempts, 2);
			assert_eq!(progress.repairs, 1);
			assert_eq!(progress.evidence[0].outcome, CheckOutcome::Failed);
			assert_eq!(requests.len(), 2);
			assert!(
				requests[1]
					.body_json::<Value>()
					.unwrap()
					.to_string()
					.contains("fixture assertion failed")
			);
			let (prompt, answer, _) = gate.human_request(progress.review.unwrap()).await;
			assert!(prompt.contains("the Repair Allowance is spent"), "{prompt}");
			assert_eq!(answer, None);
			assert_eq!(final_run.phase(), RunPhase::Waiting);
			assert_eq!(progress.basis, None);
		}
	}
	if !failing {
		assert_eq!(progress.repairs, 0);
		assert!(
			progress
				.evidence
				.iter()
				.all(|evidence| evidence.outcome == CheckOutcome::Passed)
		);
		assert_eq!(progress.basis, Some(CompletionBasis::Verified));
		assert_eq!(final_run.phase(), RunPhase::Completed);
	}
	worker.stop.send(true).unwrap();
	worker.await.unwrap().unwrap();
	runner.verify();
	gate.close().await;
}

/// A `content_changed` Check applies only when the Run changed its mounted
/// files (ADR 0030): an answer that changed nothing completes without running
/// it, and the Run records that no verification was required.
#[rstest::rstest]
#[tokio::test]
async fn a_content_changed_check_is_skipped_when_the_run_changed_nothing(
	gate_provider: Shared<BoxFuture<'static, Arc<MockServiceWorker>>>,
	check_runner: Shared<BoxFuture<'static, Arc<MockServiceWorker>>>,
	#[from(capability_fixture)]
	#[with("aidash://completion-unchanged",msw_endpoint(gate_provider.clone()),FixtureRunner::Stub(msw_endpoint(check_runner.clone())))]
	core: CoreFuture,
) {
	use aidash_domain::completion::CompletionBasis;

	if std::env::var_os(SHELL_PROFILE_CHILD).is_none() {
		run_with_shell_profile().await;
		return;
	}
	let gate = Box::pin(configure(
		core.await,
		gate_provider.await,
		"content_changed",
	))
	.await;
	let runner = check_runner.await;
	runner.handle(
		rest::post("/v1/operations")
			.expect(0)
			.respond(MockResponse::json(json!({}))),
	);

	let run = gate.delegate().await;
	let finished = gate.drive(run.id, settled).await;

	assert_eq!(finished.phase(), RunPhase::Completed, "{finished:?}");
	let progress = &finished.context.completion;
	assert!(
		progress.start_content.is_some(),
		"the start content was recorded"
	);
	assert_eq!(progress.attempts, 0);
	assert!(progress.evidence.is_empty());
	assert_eq!(progress.review, None);
	assert_eq!(progress.basis, Some(CompletionBasis::NotRequired));
	assert_eq!(gate.provider.calls_to(CHAT).count(), 1);
	runner.verify();
	gate.close().await;
}
