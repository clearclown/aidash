//! Real worker, local scripted provider, and authenticated Card APIs.
use crate::common::{self, upstream_fixtures};
use aidash_application::tenancy::TEST_FIXTURE;
use aidash_domain::{Run, RunPhase, nodes::NodeAddress};
use aidash_server::{federation::Federation, harness::Harness};
use reinhardt::test::{fixtures::server::TestServerGuard, stub::StubRouter};
use serde_json::{Value, json};
use std::{
	collections::VecDeque,
	sync::{Arc, Mutex},
};
use uuid::Uuid;

struct Scenario {
	runtime: Federation,
	app: common::TestApplication,
	token: String,
	thread: Uuid,
	run: Uuid,
	responses: Arc<Mutex<VecDeque<Value>>>,
	requests: Arc<Mutex<Vec<Value>>>,
	_provider: TestServerGuard,
}

fn say(text: &str) -> Value {
	json!({"role":"assistant","content":text})
}

fn call(name: &str, args: Value) -> Value {
	json!({"role":"assistant","content":null,"tool_calls":[{
		"id":Uuid::new_v4().to_string(),"type":"function",
		"function":{"name":name,"arguments":args.to_string()}}]})
}

fn document(tools: &[&str]) -> Value {
	json!({"participants":[{"id":"worker","agent":"research@1.0.0","role":"Check the report","why":"standard","tools":tools}],
		"shape":{"one":"worker","why":"standard"},"threads":[],"entry_points":["worker"],"exit_points":["worker"],"why_entry_exit":"standard"})
}

impl Scenario {
	async fn open(
		fixture: &common::ApplicationFixture,
		tenant_default: bool,
		script: Vec<Value>,
	) -> Self {
		let (runtime, _, _) = fixture.runtime.parts();
		let responses = Arc::new(Mutex::new(VecDeque::from(script)));
		let requests = Arc::new(Mutex::new(Vec::<Value>::new()));
		let capture = requests.clone();
		let replies = responses.clone();
		let router = StubRouter::new().route("/v1/chat/completions", http::Method::POST,
			upstream_fixtures::reply(move |request: reinhardt::Request| {
				capture.lock().unwrap().push(request.json().unwrap());
				let response = replies.lock().unwrap().pop_front();
				async move {
					let Some(message) = response else { return reinhardt::Response::internal_server_error(); };
					let finish = if message["tool_calls"].is_array() {"tool_calls"} else {"stop"};
					reinhardt::Response::ok().with_json(&json!({"choices":[{"index":0,"finish_reason":finish,"message":message}],"usage":{"prompt_tokens":12,"completion_tokens":5}})).unwrap()
				}
			})).into_server_router();
		let provider = upstream_fixtures::upstream(Arc::new(router)).await;
		let app = fixture.application.clone();
		let (mut policy, token, _) = common::bootstrap(&runtime, &app, &provider.url).await;
		policy["subjects"]["bob"] = json!({"kind":"user"});
		let mut bundle = serde_json::from_value(policy).unwrap();
		let node = NodeAddress::derived(runtime.config.deployment.as_str(), "acme");
		aidash_application::registry::system::install_subjects(&mut bundle, &node);
		common::replace_policy(&runtime.store, "acme", json!(bundle)).await;
		let mut start = json!({"request":"Check the report.", "node":node.node});
		let model = json!({"model":{"id":"model","version":"1.0.0"}});
		if tenant_default {
			let admin = common::BrowserMapping::new(&runtime, "acme", "alice").await;
			let path = "/api/tenants/acme/conductor-model";
			let (status, initial) = admin.send("GET", path, Value::Null).await;
			assert_eq!(status, 200, "{initial}");
			assert!(initial["task_model"].is_null());
			let (status, saved) = admin.send("PUT", path, json!({"task_model":model})).await;
			assert_eq!(status, 200, "{saved}");
			assert_eq!(saved["task_model"]["model"], model["model"]);
		} else {
			start["task_model"] = model;
		}
		let (status, opened) = common::post(&app, &token, "/api/threads", start).await;
		assert_eq!(status, 200, "{opened}");
		assert_eq!(
			opened["delegation"]["agent_id"],
			aidash_domain::tool::conductor::ID
		);
		let thread = serde_json::from_value(opened["id"].clone()).unwrap();
		let run = runtime
			.store
			.runs(&TEST_FIXTURE)
			.await
			.unwrap()
			.into_iter()
			.find(|r| r.thread_id == thread)
			.unwrap()
			.id;
		Self {
			runtime,
			app,
			token,
			thread,
			run,
			responses,
			requests,
			_provider: provider,
		}
	}
	async fn card(&self) -> Value {
		let (status, card) = common::get(
			&self.app,
			&self.token,
			&format!("/api/threads/{}/topology", self.thread),
		)
		.await;
		assert_eq!(status, 200, "{card}");
		card
	}
	async fn until(&self, phase: RunPhase) -> Run {
		self.advance_until(|run| run.phase() == phase).await
	}
	async fn advance_until(&self, reached: impl Fn(&Run) -> bool) -> Run {
		let worker = Harness {
			federation: self.runtime.clone(),
		};
		for _ in 0..50 {
			let run = self
				.runtime
				.store
				.run(&TEST_FIXTURE, self.run)
				.await
				.unwrap();
			if reached(&run) {
				return run;
			}
			assert!(
				!run.phase().is_terminal(),
				"{:?}: {:?}",
				run.phase(),
				run.error
			);
			assert!(
				worker.worker_once().await.unwrap(),
				"Run stopped at {:?}",
				run.state
			);
		}
		panic!("Conductor did not reach the expected state");
	}
	async fn attempts(&self) -> i64 {
		let mut tx = self
			.runtime
			.store
			.pool
			.fixture_driver()
			.begin()
			.await
			.unwrap();
		sqlx::query("SET LOCAL aidash.scope = 'deployment'")
			.execute(&mut *tx)
			.await
			.unwrap();
		let count = sqlx::query_scalar("SELECT count(*) FROM inference_usage WHERE run_id = $1")
			.bind(self.run)
			.fetch_one(&mut *tx)
			.await
			.unwrap();
		tx.commit().await.unwrap();
		count
	}
	async fn followup(&self, text: &str) {
		let (status, msg) = common::post(
			&self.app,
			&self.token,
			&format!("/api/threads/{}/channel-messages", self.thread),
			json!({"content":text,"idempotency_key":Uuid::new_v4()}),
		)
		.await;
		assert_eq!(status, 200, "{msg}");
		aidash_server::apps::workspaces::services::reopening::sweep(&self.runtime)
			.await
			.unwrap();
	}
}

#[rstest::rstest]
#[tokio::test]
async fn words_only_closes_without_team_and_reopening_uses_the_same_run(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::open(
		&fixture,
		true,
		vec![
			call("goal_propose", json!({"goal":"Explain the report."})),
			say("The report is ready."),
			say(r#"{"verdict":"met","reason":"The explanation was delivered."}"#),
		],
	)
	.await;
	let card = scenario.card().await;
	assert!(card["topology"].is_null());
	assert!(card["participants"].as_array().unwrap().is_empty());
	scenario.until(RunPhase::Completed).await;
	let card = scenario.card().await;
	assert!(card["topology"].is_null());
	assert_eq!(
		card["conductor"]["goal"]["verdicts"][0]["judgment"]["verdict"],
		"met"
	);
	let store = &scenario.runtime.store;
	aidash_server::semantic::worker::sweep(store).await.unwrap();
	let mut tx = store.pool.fixture_driver().begin().await.unwrap();
	sqlx::query("SET LOCAL aidash.scope = 'deployment'")
		.execute(&mut *tx)
		.await
		.unwrap();
	let learned: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM memory_engine_jobs WHERE input->>'run' = $1 OR input->>'origin_run' = $1)")
		.bind(scenario.run.to_string()).fetch_one(&mut *tx).await.unwrap();
	let bound: bool =
		sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM memory_run_bindings WHERE run_id = $1)")
			.bind(scenario.run)
			.fetch_one(&mut *tx)
			.await
			.unwrap();
	tx.commit().await.unwrap();
	assert!(!learned && !bound);
	for (text, answers, decline) in [
		(
			"An unrelated project",
			vec![say(r#"{"continues":false,"reason":"Different report."}"#)],
			Some("Different report."),
		),
		(
			"Another unrelated project",
			vec![say("bad"), say("unreadable")],
			Some("could not read"),
		),
		(
			"Correct that report",
			vec![say(r#"{"continues":true,"reason":"A correction."}"#)],
			None,
		),
	] {
		let expected = answers.len();
		scenario.responses.lock().unwrap().extend(answers);
		let before = scenario.requests.lock().unwrap().len();
		scenario.followup(text).await;
		{
			let captured = scenario.requests.lock().unwrap();
			assert_eq!(captured.len() - before, expected, "{text}");
			for request in &captured[before..] {
				assert!(request["tools"].as_array().is_none_or(Vec::is_empty));
				assert!(request["messages"].to_string().contains(text));
			}
		}
		if let Some(reason) = decline {
			let (status, page) = common::get(
				&scenario.app,
				&scenario.token,
				&format!("/api/threads/{}/message-history", scenario.thread),
			)
			.await;
			assert_eq!(status, 200, "{page}");
			assert!(
				page["messages"].as_array().unwrap().iter().any(|message| {
					let text = message["message"]["content"].as_str().unwrap();
					text.contains(reason) && text.contains("@T-")
				}),
				"{page}"
			);
		}
	}
	let resumed = scenario
		.runtime
		.store
		.run(&TEST_FIXTURE, scenario.run)
		.await
		.unwrap();
	assert_eq!(resumed.phase(), RunPhase::Thinking);
	assert!(scenario.card().await["conductor"]["goal"]["goal"].is_null());
}

#[rstest::rstest]
#[tokio::test]
async fn no_handoff_before_goal_and_question_goes_to_the_requester(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::open(
		&fixture,
		false,
		vec![
			call("work_handoff", json!({"instruction":"Start now"})),
			call(
				"human_request",
				json!({"kind":"QUESTION","prompt":"Which report?"}),
			),
		],
	)
	.await;
	scenario.until(RunPhase::Waiting).await;
	let card = scenario.card().await;
	assert!(card["topology"].is_null());
	assert_eq!(card["conductor"]["state"], "waiting_on_person");
	let node = aidash_domain::nodes::NodeName::derived("acme");
	let (status, board) = common::get(
		&scenario.app,
		&scenario.token,
		&format!("/api/nodes/{node}/kanban"),
	)
	.await;
	assert_eq!(status, 200, "{board}");
	assert!(
		board["your_turn"]["cards"]
			.as_array()
			.unwrap()
			.iter()
			.any(|c| c["thread_id"] == json!(scenario.thread))
	);
	assert!(
		scenario.requests.lock().unwrap()[1]["messages"]
			.to_string()
			.contains("Goal")
	);
}

#[rstest::rstest]
#[tokio::test]
async fn applied_team_waits_for_the_person_before_granting_a_tool(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let team = document(&["thread_read"]);
	let mut bad = document(&["not_bound"]);
	bad["participants"][0]["secrets"] = json!(["not_available"]);
	bad["shape"]["why"] = json!("");
	let scenario = Scenario::open(
		&fixture,
		false,
		vec![
			call("goal_propose", json!({"goal":"Check the report."})),
			call("topology_check", json!({"document":bad.to_string()})),
			call("topology_apply", json!({"document":team.to_string()})),
			call(
				"work_handoff",
				json!({"instruction":"Check the report for errors."}),
			),
			say("No errors found."),
			say("The report is correct."),
			say(r#"{"verdict":"not_yet","reason":"Include the result."}"#),
			say("The participant checked the report and found no errors."),
			say(r#"{"verdict":"met","reason":"The final answer includes the result."}"#),
		],
	)
	.await;
	let waiting = scenario.until(RunPhase::Waiting).await;
	let (id, _) = common::awaited_tool_call(&waiting).expect("Tool grant needs the requester");
	assert!(scenario.card().await["topology"].is_null());
	assert_eq!(
		scenario.card().await["conductor"]["state"],
		"waiting_on_person"
	);
	let node = aidash_domain::nodes::NodeName::derived("acme");
	let (status, board) = common::get(
		&scenario.app,
		&scenario.token,
		&format!("/api/nodes/{node}/kanban"),
	)
	.await;
	assert_eq!(status, 200, "{board}");
	assert!(
		board["your_turn"]["cards"]
			.as_array()
			.unwrap()
			.iter()
			.any(|c| c["thread_id"] == json!(scenario.thread) && c["open_approvals"] == 1)
	);
	let checked = scenario.requests.lock().unwrap()[2]["messages"].to_string();
	assert!(
		checked.contains("tool_unavailable") && checked.contains("secret_unavailable"),
		"{checked}"
	);
	let (status, approved) =
		common::decide_tool_call(&scenario.app, &scenario.token, id, "allow_once").await;
	assert_eq!(status, 200, "{approved}");
	let waiting = scenario
		.advance_until(|r| r.recovery.handoff_task.is_some())
		.await;
	let attempts = scenario.attempts().await;
	let child = waiting.recovery.handoff_task.unwrap();
	let active = scenario.card().await;
	assert_eq!(
		active["participants"][0]["current_work"]["id"],
		json!(child)
	);
	let (status, board) = common::get(
		&scenario.app,
		&scenario.token,
		&format!("/api/nodes/{node}/kanban"),
	)
	.await;
	assert_eq!(status, 200, "{board}");
	assert!(
		board["doing"]["cards"]
			.as_array()
			.unwrap()
			.iter()
			.any(|c| c["thread_id"] == json!(scenario.thread)
				&& c["shape"] == "one"
				&& c["participant_count"] == 1),
		"{board}"
	);
	let worker = Harness {
		federation: scenario.runtime.clone(),
	};
	for _ in 0..50 {
		let active = scenario.card().await;
		if active["participants"][0]["current_work"].is_null() {
			break;
		}
		assert!(worker.worker_once().await.unwrap());
	}
	assert!(scenario.card().await["participants"][0]["current_work"].is_null());
	assert_eq!(
		scenario.attempts().await,
		attempts,
		"The Conductor inferred before its participant returned"
	);
	scenario.until(RunPhase::Completed).await;
	let card = scenario.card().await;
	assert_eq!(card["topology"]["revision"], 1);
	assert_eq!(card["participants"][0]["id"], "worker");
	assert_eq!(
		card["conductor"]["goal"]["verdicts"]
			.as_array()
			.unwrap()
			.len(),
		2
	);
}

#[rstest::rstest]
#[tokio::test]
async fn an_archived_card_refuses_a_message_before_the_judge(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::open(
		&fixture,
		false,
		vec![
			call("goal_propose", json!({"goal":"Explain the report."})),
			say("The report is ready."),
			say(r#"{"verdict":"met","reason":"Answered."}"#),
		],
	)
	.await;
	scenario.until(RunPhase::Completed).await;
	let store = &scenario.runtime.store;
	let mut tx = store.pool.fixture_driver().begin().await.unwrap();
	sqlx::query("SET LOCAL aidash.scope = 'deployment'")
		.execute(&mut *tx)
		.await
		.unwrap();
	sqlx::query("UPDATE threads SET closed_at = now() - interval '32 days' WHERE id = $1")
		.bind(scenario.thread)
		.execute(&mut *tx)
		.await
		.unwrap();
	tx.commit().await.unwrap();
	aidash_server::apps::workspaces::services::thread_retention::sweep(store)
		.await
		.unwrap();
	let before = scenario.requests.lock().unwrap().len();
	let (status, msg) = common::post(
		&scenario.app,
		&scenario.token,
		&format!("/api/threads/{}/channel-messages", scenario.thread),
		json!({"content":"Please correct the report.","idempotency_key":Uuid::new_v4()}),
	)
	.await;
	assert_eq!(status, 409, "{msg}");
	aidash_server::apps::workspaces::services::reopening::sweep(&scenario.runtime)
		.await
		.unwrap();
	assert_eq!(scenario.requests.lock().unwrap().len(), before);
}

#[rstest::rstest]
#[tokio::test]
async fn only_a_reader_can_take_the_person_seat_and_receive_a_question(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let mut team = document(&[]);
	team["participants"].as_array_mut().unwrap().push(json!({"id":"reviewer","person":"requester","role":"Approve the report.","why":"The requester must review it."}));
	team["shape"] = json!({"star":{"hub":"worker","spokes":["reviewer"]},"why":"The worker asks the reviewer."});
	team["threads"] = json!([{"id":"review","participants":["worker","reviewer"],"writers":["worker","reviewer"],"ask":[],"pass":[],"why":"Review the report."}]);
	let mut private = team.clone();
	private["participants"][1]["person"] = json!("bob");
	let mut draft = document(&[]);
	draft["participants"][0]
		.as_object_mut()
		.unwrap()
		.remove("agent");
	draft["participants"][0]["draft"] =
		json!({"policy":"missing","instructions":"Check the report."});
	let scenario = Scenario::open(
		&fixture,
		false,
		vec![
			call("goal_propose", json!({"goal":"Review the report."})),
			call("topology_check", json!({"document":private.to_string()})),
			call("topology_check", json!({"document":draft.to_string()})),
			call("topology_apply", json!({"document":team.to_string()})),
			call(
				"human_request",
				json!({"participant":"reviewer","kind":"QUESTION","prompt":"Is the report complete?"}),
			),
			say("The reviewer confirmed the report."),
			say(r#"{"verdict":"met","reason":"The requester reviewed it."}"#),
		],
	)
	.await;
	let waiting = scenario.until(RunPhase::Waiting).await;
	let requests = scenario.requests.lock().unwrap().clone();
	assert!(
		requests[2]["messages"]
			.to_string()
			.contains("person_unavailable")
	);
	assert!(
		requests[3]["messages"]
			.to_string()
			.contains("generation_policy_unavailable")
	);
	let aidash_domain::RunState::Waiting(wait) = waiting.state else {
		panic!("expected the reviewer question")
	};
	let request = wait.request_id().unwrap();
	let card = scenario.card().await;
	assert!(
		card["participants"]
			.as_array()
			.unwrap()
			.iter()
			.any(|p| p["id"] == "reviewer"
				&& p["state"] == "waiting_on_person"
				&& p["current_work"].is_null())
	);
	let node = aidash_domain::nodes::NodeName::derived("acme");
	let (status, board) = common::get(
		&scenario.app,
		&scenario.token,
		&format!("/api/nodes/{node}/kanban"),
	)
	.await;
	assert_eq!(status, 200, "{board}");
	assert!(
		board["your_turn"]["cards"]
			.as_array()
			.unwrap()
			.iter()
			.any(|c| c["thread_id"] == json!(scenario.thread)
				&& c["open_questions"] == 1
				&& c["participant_count"] == 2
				&& c["shape"] == "star")
	);
	let (status, answer) = common::post(
		&scenario.app,
		&scenario.token,
		&format!("/api/human-requests/{request}/answer"),
		json!({"approved":true}),
	)
	.await;
	assert_eq!(status, 200, "{answer}");
	assert_eq!(answer["answered_by"], "alice");
	scenario.until(RunPhase::Completed).await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_draft_handoff_reserves_the_policy_and_waits_for_its_approval(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let mut team = document(&[]);
	team["participants"][0]
		.as_object_mut()
		.unwrap()
		.remove("agent");
	team["participants"][0]["draft"] =
		json!({"policy":"review","instructions":"Review totals against the receipts."});
	let scenario = Scenario::open(
		&fixture,
		false,
		vec![
			call("goal_propose", json!({"goal":"Verify the report."})),
			call("topology_apply", json!({"document":team.to_string()})),
			call("work_handoff", json!({"instruction":"Check the totals."})),
		],
	)
	.await;
	let (status, mut template) = common::get(
		&scenario.app,
		&scenario.token,
		"/api/registry/research/1.0.0",
	)
	.await;
	assert_eq!(status, 200, "{template}");
	template["id"] = json!("review-template");
	let (status, policy) = common::post(&scenario.app,&scenario.token,"/api/generation/acme/policies/review",json!({"expected_revision":0,"spec":{
		"enabled":true,"template":template,"permissions":{"roles":[],"groups":[],"attributes":{}},"free_form":{},"approval_required":true,
		"limits":{"max_agents":1,"max_concurrent":1,"max_depth":1,"token_budget":200000,"tokens_per_agent":200000,"lifetime_seconds":3600}
	}})).await;
	assert_eq!(status, 200, "{policy}");
	let waiting = scenario
		.advance_until(|r| r.recovery.handoff_task.is_some())
		.await;
	let (status, jobs) = common::get(
		&scenario.app,
		&scenario.token,
		"/api/generation/acme/requests",
	)
	.await;
	assert_eq!(status, 200, "{jobs}");
	let jobs = jobs.as_array().unwrap();
	assert_eq!(jobs.len(), 1);
	let job = &jobs[0];
	assert_eq!(
		job["task_id"],
		json!(waiting.recovery.handoff_task.unwrap())
	);
	assert_eq!(job["status"], "PENDING_APPROVAL");
	assert_eq!(job["policy_id"], "review");
	assert_eq!(
		job["definition"]["config"]["instructions"],
		"Review totals against the receipts."
	);
	assert_eq!(
		scenario
			.runtime
			.store
			.runs(&TEST_FIXTURE)
			.await
			.unwrap()
			.len(),
		1
	);
}
