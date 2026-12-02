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

enum SavedChoice {
	Requester(Value),
	Conductor(Value),
}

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
		Self::open_with_topology(fixture, tenant_default, script, None).await
	}

	async fn open_with_topology(
		fixture: &common::ApplicationFixture,
		tenant_default: bool,
		script: Vec<Value>,
		topology: Option<SavedChoice>,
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
		let (policy, token, _) = common::bootstrap(&runtime, &app, &provider.url).await;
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
		if let Some(choice) = topology {
			let picked = matches!(choice, SavedChoice::Requester(_));
			let doc = match choice {
				SavedChoice::Requester(doc) | SavedChoice::Conductor(doc) => doc,
			};
			let reference = json!({"id":"report-team","version":"1.0.0"});
			let entry = json!({"id":"report-team","version":"1.0.0","kind":"topology","name":{"en":"Review"},
				"description":{"en":"Check a report"},"config":doc});
			let (status, registered) = common::post(&app, &token, "/api/registry", entry).await;
			assert_eq!(status, 200, "{registered}");
			start["saved_topology"] = reference.clone();
			let (status, denied) = common::post(&app, &token, "/api/threads", start.clone()).await;
			assert_eq!(status, 403, "{denied}");
			let (status, approved) = common::post(&app,&token,"/api/authorization/acme/catalog/approvals",
				json!({"node":node.node,"approvals":[{"entry":reference,"expected_revision":0,"enabled":true}]})).await;
			assert_eq!(status, 200, "{approved}");
			let (status, found) =
				common::get(&app, &token, "/api/registry?kind=topology&query=standard").await;
			assert_eq!(status, 200, "{found}");
			assert_eq!(found[0]["id"], "report-team");
			if !picked {
				start.as_object_mut().unwrap().remove("saved_topology");
			}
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
async fn saved_team_is_approved_then_handed_the_goal_without_a_design_turn(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let doc = document(&[]);
	let scenario = Scenario::open_with_topology(
		&fixture,
		false,
		vec![call(
			"goal_propose",
			json!({"goal":"Identify every inconsistency."}),
		)],
		Some(SavedChoice::Requester(doc.clone())),
	)
	.await;
	assert!(scenario.card().await["topology"].is_null());
	let run = scenario
		.advance_until(|r| r.recovery.handoff_task.is_some())
		.await;
	let card = scenario.card().await;
	assert_eq!(
		card["participants"][0]["current_work"]["id"],
		json!(run.recovery.handoff_task.unwrap())
	);
	assert_eq!(scenario.attempts().await, 1);
	assert!(
		scenario.requests.lock().unwrap()[0]["messages"]
			.to_string()
			.contains("report-team")
	);

	assert_eq!(card["topology"]["document"]["shape"], doc["shape"]);
	let (status, draft) = common::post(
		&scenario.app,
		&scenario.token,
		&format!("/api/threads/{}/topology/drafts", scenario.thread),
		json!({"revision":1,"name":"Review copy","description":"Inspect reports."}),
	)
	.await;
	assert_eq!(status, 200, "{draft}");
	assert_eq!(draft["kind"], "topology");
	assert_eq!(draft["config"], card["topology"]["document"]);
	let (status, hidden) = common::get(
		&scenario.app,
		&scenario.token,
		&format!("/api/registry/{}/1.0.0", draft["id"].as_str().unwrap()),
	)
	.await;
	assert_eq!(status, 403, "{hidden}");
}

#[rstest::rstest]
#[tokio::test]
async fn settings_open_the_configurators_fixed_team_only_for_a_mapped_administrator(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::open(&fixture, false, vec![]).await;
	let path = "/api/tenants/acme/configurator/threads";
	let input = json!({"request":"Help configure the Tenant.", "task_model":{"model":{"id":"model","version":"1.0.0"}}});
	let (status, denied) = common::post(&scenario.app, &scenario.token, path, input.clone()).await;
	assert_eq!(status, 403, "{denied}");
	let admin = common::BrowserMapping::new(&scenario.runtime, "acme", "alice").await;
	let (status, opened) = admin.send("POST", path, input).await;
	assert_eq!(status, 200, "{opened}");
	assert_eq!(
		opened["delegation"]["agent_id"],
		aidash_domain::tool::conductor::ID
	);
	let card = format!("/api/threads/{}/topology", opened["id"].as_str().unwrap());
	let (status, team) = admin.send("GET", &card, Value::Null).await;
	assert_eq!(status, 200, "{team}");
	let doc = &team["topology"]["document"];
	let configurator = format!(
		"{}@{}",
		aidash_application::registry::system::configurator::ID,
		aidash_application::registry::system::configurator::VERSION
	);
	assert_eq!(doc["participants"].as_array().unwrap().len(), 1);
	assert_eq!(doc["participants"][0]["agent"], configurator);
	assert_eq!(doc["entry_points"], doc["exit_points"]);
	assert_eq!(doc["shape"]["one"], doc["participants"][0]["id"]);
	assert!(team["participants"][0]["current_work"].is_null());
}

#[rstest::rstest]
#[tokio::test]
async fn conductor_can_choose_an_approved_search_result_when_it_writes_the_goal(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::open_with_topology(
		&fixture,
		false,
		vec![
			call("topology_search", json!({"query":"standard"})),
			call(
				"goal_propose",
				json!({"goal":"Explain the report.","saved_topology":{"id":"report-team","version":"1.0.0"}}),
			),
		],
		Some(SavedChoice::Conductor(document(&[]))),
	)
	.await;
	let run = scenario
		.advance_until(|r| r.recovery.handoff_task.is_some())
		.await;
	assert_eq!(scenario.attempts().await, 2);
	assert_eq!(
		scenario.card().await["participants"][0]["current_work"]["id"],
		json!(run.recovery.handoff_task.unwrap())
	);
	let requests = scenario.requests.lock().unwrap();
	assert!(requests[1]["messages"].to_string().contains("report-team"));
}
