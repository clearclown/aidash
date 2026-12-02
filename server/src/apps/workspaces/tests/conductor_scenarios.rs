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

enum Start {
	Design,
	Configurator,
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

async fn tick(worker: &Harness) {
	// A child activation may still be inside the scheduler's coalescing window.
	if !worker.worker_once().await.unwrap() {
		tokio::time::sleep(std::time::Duration::from_millis(200)).await;
	}
}

impl Scenario {
	async fn open(
		fixture: &common::ApplicationFixture,
		tenant_default: bool,
		script: Vec<Value>,
	) -> Self {
		Self::start(fixture, tenant_default, script, Start::Design).await
	}

	async fn start(
		fixture: &common::ApplicationFixture,
		tenant_default: bool,
		script: Vec<Value>,
		topology: Start,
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
		if let Start::Requester(doc) | Start::Conductor(doc) = &topology {
			let picked = matches!(topology, Start::Requester(_));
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
		let (status, opened) = if matches!(topology, Start::Configurator) {
			let admin = common::BrowserMapping::new(&runtime, "acme", "alice").await;
			let reference = json!({"id":"settings-model","version":"1.0.0"});
			let entry = json!({"id":reference["id"],"version":reference["version"],"kind":"model",
				"name":{"en":"Settings model"},"description":{"en":"Model for the Configurator"},
				"config":{"provider":"openai_compatible","model_id":"fixture","endpoint":format!("{}/v1",provider.url),
					"context_window":262144,"max_output_tokens":4096,"modalities":["text"],"cost":{}}});
			let tenant = aidash_domain::tenancy::TenantName::new("acme").unwrap();
			runtime
				.registry
				.register(&tenant, serde_json::from_value(entry).unwrap())
				.await
				.unwrap();
			let (status, result) = admin.send("POST","/api/authorization/acme/catalog/approvals",
				json!({"node":node.node,"approvals":[{"entry":reference,"expected_revision":0,"enabled":true}]})).await;
			assert_eq!(status, 200, "{result}");
			start["task_model"] = json!({"model":reference});
			start["request"] = json!("Show the settings for this Tenant.");
			let path = "/api/tenants/acme/configurator/threads";
			let (status, denied) = common::post(&app, &token, path, start.clone()).await;
			assert_eq!(status, 403, "{denied}");
			admin.send("POST", path, start).await
		} else {
			common::post(&app, &token, "/api/threads", start).await
		};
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
			tick(&worker).await;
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
	let team = document(&["thread_read", "human_request"]);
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
			call(
				"human_request",
				json!({"kind":"QUESTION","prompt":"Which edition?"}),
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
	let nested = scenario
		.runtime
		.store
		.task(&TEST_FIXTURE, child)
		.await
		.unwrap()
		.thread_id;
	let (status, detail) = common::get(
		&scenario.app,
		&scenario.token,
		&format!("/api/threads/{nested}"),
	)
	.await;
	assert_eq!(status, 200, "{detail}");
	assert_eq!(detail.get("card_number"), Some(&Value::Null));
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
				&& c["why"] == "standard"
				&& c["participant_count"] == 1),
		"{board}"
	);
	let worker = Harness {
		federation: scenario.runtime.clone(),
	};
	let mut answered = false;
	for _ in 0..50 {
		let active = scenario.card().await;
		if !answered && active["participants"][0]["open_questions"] == 1 {
			assert_eq!(active["participants"][0]["state"], "waiting_on_person");
			let mut tx = scenario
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
			let q:Uuid=sqlx::query_scalar("SELECT pending_human_request_id FROM task_executions WHERE task_id = $1 AND pending_human_request_id IS NOT NULL")
                .bind(child).fetch_one(&mut *tx).await.unwrap();
			tx.commit().await.unwrap();
			let (status, body) = common::post(
				&scenario.app,
				&scenario.token,
				&format!("/api/human-requests/{q}/answer"),
				json!({"edition":"current"}),
			)
			.await;
			assert_eq!(status, 200, "{body}");
			answered = true;
		}
		if active["participants"][0]["current_work"].is_null() {
			break;
		}
		tick(&worker).await;
	}
	assert!(
		answered,
		"The participant question was not visible on the Card"
	);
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
	assert_eq!(card["participants"][0]["open_questions"], 0);
	assert_eq!(card["thread_ids"], json!({}));
	// Later team runtimes publish the readable nested links and remote returns on the
	// revision. Exercise the read contract independently of a cross-Node execution.
	let mut tx = scenario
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
	let (mut stored, nested): (Value, Uuid) = sqlx::query_as(
        "SELECT t.topology, s.thread_id FROM threads t JOIN subnodes s ON s.id = (t.topology->>'subnode')::uuid WHERE t.id = $1")
        .bind(scenario.thread).fetch_one(&mut *tx).await.unwrap();
	stored["document"]["participants"]
		.as_array_mut()
		.unwrap()
		.push(json!({"id":"peer","node":"remote","role":"Check","why":"External service"}));
	let thread = |name: &str| json!({"id":name,"participants":["worker","peer"],"writers":["worker"],"ask":[],"pass":[],"why":"Updates"});
	stored["document"]["threads"] = json!([thread("exchange"), thread("missing")]);
	stored["runtime"] = json!({});
	stored["runtime"]["links"] =
		json!({"exchange":nested,"missing":Uuid::new_v4(),"removed":Uuid::new_v4()});

	sqlx::query("UPDATE threads SET topology = $1 WHERE id = $2")
		.bind(stored)
		.bind(scenario.thread)
		.execute(&mut *tx)
		.await
		.unwrap();
	tx.commit().await.unwrap();
	let projection = scenario.card().await;
	assert_eq!(projection["thread_ids"], json!({"exchange":nested}));
	assert_eq!(
		projection["participants"][1],
		json!({"id":"peer","state":"asleep","result":null})
	);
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
	assert_eq!(scenario.card().await["can_write"], false);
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
async fn a_saved_parallel_team_receives_the_same_request_and_goal_at_both_entry_points(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let mut doc = document(&[]);
	let mut second = doc["participants"][0].clone();
	second["id"] = json!("reviewer");
	doc["participants"].as_array_mut().unwrap().push(second);
	doc["shape"] = json!({"parallel":[{"one":"worker","why":"independent review"},{"one":"reviewer","why":"independent review"}],"why":"Check in parallel"});
	doc["entry_points"] = json!(["worker", "reviewer"]);
	doc["exit_points"] = doc["entry_points"].clone();
	let scenario = Scenario::start(
		&fixture,
		false,
		vec![call(
			"goal_propose",
			json!({"goal":"Identify every inconsistency."}),
		)],
		Start::Requester(doc),
	)
	.await;
	let waiting = scenario.advance_until(|run| run.recovery.team_wait).await;
	assert_eq!(scenario.attempts().await, 1);
	assert_eq!(waiting.recovery.team_tasks.len(), 2);
	let members = scenario.runtime.store.runs(&TEST_FIXTURE).await.unwrap();
	let mut copies = Vec::new();
	for id in &waiting.recovery.team_tasks {
		let member = members.iter().find(|run| run.task_id == *id).unwrap();
		let inputs = scenario
			.runtime
			.store
			.run_inputs(&TEST_FIXTURE, member.id)
			.await
			.unwrap();
		let handoffs: Vec<_> = inputs
			.iter()
			.filter(|input| input.idempotency_key.starts_with("team-notice:"))
			.collect();
		assert_eq!(handoffs.len(), 1);
		copies.push(handoffs[0].content.clone());
	}
	assert_eq!(copies[0], copies[1]);
	assert!(copies[0].contains("Check the report."));
	assert!(copies[0].contains("Identify every inconsistency."));
}

#[rstest::rstest]
#[tokio::test]
async fn saved_team_is_approved_then_handed_the_goal_without_a_design_turn(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let doc = document(&[]);
	let scenario = Scenario::start(
		&fixture,
		false,
		vec![call(
			"goal_propose",
			json!({"goal":"Identify every inconsistency."}),
		)],
		Start::Requester(doc.clone()),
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
	let mut scenario = Scenario::start(
		&fixture,
		false,
		vec![
			call(
				"goal_propose",
				json!({"goal":"List the settings for this Tenant."}),
			),
			call("tenant_overview", json!({})),
		],
		Start::Configurator,
	)
	.await;
	let team = scenario.card().await;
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
	let root = scenario
		.advance_until(|run| run.recovery.handoff_task.is_some())
		.await;
	let task = root.recovery.handoff_task.unwrap();
	let member = scenario
		.runtime
		.store
		.runs(&TEST_FIXTURE)
		.await
		.unwrap()
		.into_iter()
		.find(|run| run.task_id == task)
		.unwrap();
	assert_eq!(
		member.agent_id,
		aidash_application::registry::system::configurator::ID
	);
	scenario.run = member.id;
	use aidash_domain::context::ContextEvent;
	let checked = scenario
		.advance_until(|run| {
			run.context.events().any(
				|event| matches!(event, ContextEvent::Tool { call, .. } if call.name=="tenant_overview"),
			)
		})
		.await;
	let overview = checked
		.context
		.events()
		.find_map(|event| match event {
			ContextEvent::Tool { call, result } if call.name == "tenant_overview" => Some(result),
			_ => None,
		})
		.unwrap();
	let node = NodeAddress::derived(scenario.runtime.config.deployment.as_str(), "acme");
	assert!(
		overview["nodes"]
			.as_array()
			.unwrap()
			.iter()
			.any(|entry| entry["name"] == json!(node.node)),
		"{overview}"
	);
}

#[rstest::rstest]
#[tokio::test]
async fn conductor_can_choose_an_approved_search_result_when_it_writes_the_goal(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::start(
		&fixture,
		false,
		vec![
			call("topology_search", json!({"query":"standard"})),
			call(
				"goal_propose",
				json!({"goal":"Explain the report.","saved_topology":{"id":"report-team","version":"1.0.0"}}),
			),
		],
		Start::Conductor(document(&[])),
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

#[rstest::rstest]
#[case::star(true)]
#[case::chain(false)]
#[tokio::test]
async fn three_participants_return_a_single_handoff(
	#[case] star: bool,
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let ids = ["lead", "writer", "reviewer"];
	let mut doc = document(&[]);
	let member = doc["participants"][0].clone();
	doc["participants"] = json!(ids.map(|id| {
		let mut p = member.clone();
		p["id"] = json!(id);
		p
	}));
	doc["shape"] = if star {
		json!({"star":{"hub":"lead","spokes":["writer","reviewer"]},"why":"independent checks"})
	} else {
		json!({"chain":ids,"why":"ordered checks"})
	};
	doc["entry_points"] = json!(["lead"]);
	doc["exit_points"] = json!([if star { "lead" } else { "reviewer" }]);
	doc["threads"]=json!((1..3).map(|i|{
        let a=if star {"lead"}else{ids[i-1]};let b=ids[i];
        let mut link=json!({"id":format!("to-{b}"),"participants":[a,b],"writers":[a,b],"ask":[],"pass":[],"why":"standard"});
        link[if star {"ask"}else{"pass"}]=json!([[a,b]]);
        link
    }).collect::<Vec<_>>());
	let mut script = vec![
		call("goal_propose", json!({"goal":"Check the report."})),
		call("topology_apply", json!({"document":doc.to_string()})),
		call("work_handoff", json!({"instruction":"Check the report."})),
	];
	if star {
		for to in &ids[1..] {
			script.push(call(
				"ask",
				json!({"thread":format!("to-{to}"),"to":to,"content":"Review your section."}),
			));
			script.push(call(
				"work_return",
				json!({"content":format!("Checked by {to}.")}),
			));
		}
	} else {
		script.push(call("pass", json!({"content":"The draft is ready."})));
		script.push(call("pass", json!({"content":"The edit is ready."})));
	}
	script.extend([
		call("work_return", json!({"content":"Both sections checked."})),
		say("Both sections checked."),
		say(r#"{"verdict":"met","reason":"Both checks completed."}"#),
	]);
	let scenario = Scenario::open(&fixture, false, script).await;
	scenario.advance_until(|r| r.recovery.team_wait).await;
	let count = scenario.attempts().await;
	assert_eq!(
		scenario.card().await["participants"]
			.as_array()
			.unwrap()
			.len(),
		3
	);
	assert_eq!(
		scenario.card().await["thread_ids"]
			.as_object()
			.unwrap()
			.len(),
		2
	);
	let worker = Harness {
		federation: scenario.runtime.clone(),
	};
	for _ in 0..120 {
		let run = scenario
			.runtime
			.store
			.run(&TEST_FIXTURE, scenario.run)
			.await
			.unwrap();
		if !run.recovery.team_wait {
			break;
		}
		assert_eq!(
			count,
			scenario.attempts().await,
			"Early Conductor inference"
		);
		tick(&worker).await;
	}
	scenario.until(RunPhase::Completed).await;
	assert!(scenario.responses.lock().unwrap().is_empty());
}

#[rstest::rstest]
#[tokio::test]
async fn graph_edit_is_a_request_and_history_starts_before_the_team(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::open(&fixture, false, vec![]).await;
	let base = format!("/api/threads/{}/topology", scenario.thread);
	let mut edit = json!({"expected_revision":1,"document":document(&[]),"changes":[],"reason":"Use the reviewer.","summary":"Add review."});
	let path = format!("{base}/requests");
	assert_eq!(
		common::post(&scenario.app, &scenario.token, &path, edit.clone())
			.await
			.0,
		409
	);
	edit["expected_revision"] = json!(0);
	edit["reason"] = json!(" ");
	assert!(
		(400..500).contains(
			&common::post(&scenario.app, &scenario.token, &path, edit.clone())
				.await
				.0
		)
	);
	edit["reason"] = json!("Use the reviewer.");
	let (status, posted) = common::post(&scenario.app, &scenario.token, &path, edit).await;
	assert_eq!(status, 200, "{posted}");
	let mut tx = scenario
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
	let rows:Vec<(Uuid,String,Option<Uuid>)>=sqlx::query_as("SELECT id, content, run_id FROM messages WHERE thread_id=$1 AND content LIKE 'The person edited the team%'")
        .bind(scenario.thread).fetch_all(&mut *tx).await.unwrap();
	assert_eq!(rows.len(), 1);
	assert_eq!(json!(rows[0].0), posted["message_id"]);
	assert!(rows[0].2.is_none());
	for expected in [
		"Revision they started from: 0",
		"What they changed:",
		"Add review.",
		"The structure they want:",
		"Their reason: Use the reviewer.",
		"What the editor's check found:",
	] {
		assert!(rows[0].1.contains(expected), "{expected}");
	}
	let inputs: i64 =
		sqlx::query_scalar("SELECT count(*) FROM run_inputs WHERE run_id=$1 AND message_id=$2")
			.bind(scenario.run)
			.bind(rows[0].0)
			.fetch_one(&mut *tx)
			.await
			.unwrap();
	assert_eq!(inputs, 1);
	tx.commit().await.unwrap();
	assert!(scenario.card().await["topology"].is_null());
	let (status, page) =
		common::get(&scenario.app, &scenario.token, &format!("{base}/history")).await;
	assert_eq!(status, 200, "{page}");
	assert!(page["initial"]["topology"].is_null());
	assert_eq!(
		page["events"]
			.as_array()
			.unwrap()
			.iter()
			.filter(|m| m["kind"] == "topology_request")
			.count(),
		1
	);
	let (status, _)=common::post(&scenario.app,&scenario.token,&path,json!({
        "expected_revision":0,"document":document(&[]),"changes":[{"path":"/shape","before":null,"after":{"one":"worker"}}],
        "reason":"One reviewer is enough.","summary":"Try one reviewer."
    })).await;
	assert_eq!(status, 200);
	let mut ids = std::collections::BTreeSet::new();
	let mut cursor = None;
	let mut requests = 0;
	loop {
		let suffix = cursor.map_or(String::new(), |v| format!("&cursor={v}"));
		let (status, page) = common::get(
			&scenario.app,
			&scenario.token,
			&format!("{base}/history?limit=1{suffix}"),
		)
		.await;
		assert_eq!(status, 200);
		let marks = page["events"].as_array().unwrap();
		assert!(marks.len() <= 1);
		for mark in marks {
			assert!(ids.insert(mark["id"].as_str().unwrap().to_owned()));
			requests += usize::from(mark["kind"] == "topology_request");
		}
		let Some(next) = page["next_cursor"].as_str() else {
			break;
		};
		let next: i64 = next.parse().unwrap();
		assert!(next > cursor.unwrap_or(0));
		cursor = Some(next);
	}
	assert_eq!(requests, 2);
}

#[rstest::rstest]
#[case::exact_document(false)]
#[case::different_grants(true)]
#[tokio::test]
async fn requester_confirms_only_the_exact_graph_edit(
	#[case] alter: bool,
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let scenario = Scenario::open(&fixture, false, vec![]).await;
	let mut doc = document(&["thread_read"]);
	let (status, posted) = common::post(&scenario.app, &scenario.token,
        &format!("/api/threads/{}/topology/requests", scenario.thread),
        json!({"expected_revision":0, "document":doc, "changes":[], "reason":"Read the report.", "summary":"Give the reviewer Thread read access."})).await;
	assert_eq!(status, 200, "{posted}");
	if alter {
		doc["participants"][0]["tools"] = json!(["thread_read", "human_request"]);
	}
	scenario.responses.lock().unwrap().extend([
		call("goal_propose", json!({"goal":"Check the report."})),
		call(
			"topology_apply",
			json!({"document":doc.to_string(),"revision":0,"request":posted["message_id"]}),
		),
		call("work_handoff", json!({"instruction":"Check the report."})),
	]);
	let waiting = scenario
		.advance_until(|r| {
			common::awaited_tool_call(r).is_some() || r.recovery.handoff_task.is_some()
		})
		.await;
	assert_eq!(common::awaited_tool_call(&waiting).is_some(), alter);
	assert_eq!(scenario.card().await["topology"].is_null(), alter);
}

#[rstest::rstest]
#[case::tree("tree")]
#[case::ring("ring")]
#[case::mesh("mesh")]
#[case::board("board")]
#[case::parallel("parallel")]
#[case::parallel_into_one_critic("series")]
#[case::substituted_spoke("substitute")]
#[case::loop_body("loop")]
#[case::overlay("overlay")]
#[tokio::test]
async fn composed_team_returns_to_the_conductor(
	#[case] name: &str,
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let cases: Vec<Value> = serde_json::from_str(include_str!(concat!(
		env!("CARGO_MANIFEST_DIR"),
		"/../crates/aidash-domain/src/topology/tests/runtime_cases.json"
	)))
	.unwrap();
	let case = cases.iter().find(|c| c["name"] == name).unwrap();
	let mut script = vec![
		call("goal_propose", json!({"goal":"Check the report."})),
		call(
			"topology_apply",
			json!({"document":case["document"].to_string()}),
		),
		call("work_handoff", json!({"instruction":"Check the report."})),
	];
	for step in case["steps"].as_array().unwrap() {
		let fields: Vec<_> = step.as_str().unwrap().split(':').collect();
		script.push(match fields.as_slice() {
			["ask", link, to] => call(
				"ask",
				json!({"thread":format!("link-{link}"),"to":to,"content":"Check this section."}),
			),
			["pass"] => call("pass", json!({"content":"Section checked."})),
			["return"] => call("work_return", json!({"content":"Results checked."})),
			_ => panic!("Unknown fixture step {step}"),
		});
	}
	script.extend([
		say("Results checked."),
		say(r#"{"verdict":"met","reason":"Results checked."}"#),
	]);
	let scenario = Scenario::open(&fixture, false, script).await;
	scenario.advance_until(|r| r.recovery.team_wait).await;
	let count = scenario.attempts().await;
	let worker = Harness {
		federation: scenario.runtime.clone(),
	};
	for _ in 0..200 {
		let run = scenario
			.runtime
			.store
			.run(&TEST_FIXTURE, scenario.run)
			.await
			.unwrap();
		if !run.recovery.team_wait {
			break;
		}
		assert_eq!(scenario.attempts().await, count);
		tick(&worker).await;
	}
	scenario.until(RunPhase::Completed).await;
	assert!(scenario.responses.lock().unwrap().is_empty());
}

#[rstest::rstest]
#[tokio::test]
async fn participant_request_wakes_conductor_but_busy_member_and_undeclared_pair_are_refused(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let cases: Vec<Value> = serde_json::from_str(include_str!(concat!(
		env!("CARGO_MANIFEST_DIR"),
		"/../crates/aidash-domain/src/topology/tests/runtime_cases.json"
	)))
	.unwrap();
	let doc = &cases.iter().find(|c| c["name"] == "tree").unwrap()["document"];
	let scenario = Scenario::open(
		&fixture,
		false,
		vec![
			call("goal_propose", json!({"goal":"Check the report."})),
			call("topology_apply", json!({"document":doc.to_string()})),
			call("work_handoff", json!({"instruction":"Check the report."})),
			call(
				"ask",
				json!({"thread":"link-ab","to":"c","content":"This pair is undeclared."}),
			),
			call(
				"topology_request",
				json!({"reason":"A single reviewer would suffice."}),
			),
		],
	)
	.await;
	scenario.advance_until(|r| r.recovery.team_wait).await;
	let before = scenario.attempts().await;
	let worker = Harness {
		federation: scenario.runtime.clone(),
	};
	let mut request = None;
	for _ in 0..60 {
		let mut tx = scenario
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
		request=sqlx::query_scalar::<_,Uuid>("SELECT (data->>'message_id')::uuid FROM events WHERE kind='topology.requested' AND thread_id IN (SELECT id FROM threads WHERE card_thread_id=$1)").bind(scenario.thread).fetch_optional(&mut *tx).await.unwrap();
		tx.commit().await.unwrap();
		if request.is_some() {
			break;
		}
		assert_eq!(scenario.attempts().await, before);
		tick(&worker).await;
	}
	let request = request.expect("Participant sent the Conductor its reason");
	let mut tx = scenario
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
	let lead: Uuid = sqlx::query_scalar(
		"SELECT (topology->'runtime'->'members'->'a'->>'run')::uuid FROM threads WHERE id=$1",
	)
	.bind(scenario.thread)
	.fetch_one(&mut *tx)
	.await
	.unwrap();
	let invalid_posts:i64=sqlx::query_scalar("SELECT count(*) FROM messages WHERE content=$1 AND thread_id IN (SELECT id FROM threads WHERE card_thread_id=$2)")
        .bind("This pair is undeclared.").bind(scenario.thread).fetch_one(&mut *tx).await.unwrap();
	tx.commit().await.unwrap();
	assert_eq!(invalid_posts, 0);
	// Keep the caller's work outstanding while the Conductor handles the request.
	scenario
		.runtime
		.store
		.control(&TEST_FIXTURE, lead, aidash_domain::RunControlAction::Pause)
		.await
		.unwrap();
	let mut replacement = document(&[]);
	replacement["shape"]["why"] = json!("The requester asked for one reviewer.");
	replacement["why_entry_exit"] = json!("All checks would go to the new reviewer.");
	scenario.responses.lock().unwrap().extend([
		call(
			"topology_apply",
			json!({"document":replacement.to_string(),"revision":1,"request":request}),
		),
		call(
			"human_request",
			json!({"kind":"question","prompt":"The original Participant still holds work."}),
		),
	]);
	for _ in 0..60 {
		if scenario.requests.lock().unwrap().iter().any(|q| {
			q["messages"]
				.to_string()
				.contains("unfinished work cannot be removed")
		}) {
			break;
		}
		tick(&worker).await;
	}
	assert!(scenario.attempts().await > before);
	assert_eq!(scenario.card().await["topology"]["revision"], 1);
	assert!(scenario.requests.lock().unwrap().iter().any(|q| {
		q["messages"]
			.to_string()
			.contains("unfinished work cannot be removed")
	}));
}
