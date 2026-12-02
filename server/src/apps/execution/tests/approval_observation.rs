//! Independent Shadow observation of human Tool call approvals (ADR 0085):
//! a Tenant Administrator selects an observer Decider, a Run's approval is
//! captured, the observer worker asks the Decider through the Tenant's
//! OpenRouter credential (an msw route), and the person's decision becomes the
//! label beside the verdict.
#![allow(clippy::disallowed_methods)] // Fixtures reach the database outside a tenancy scope.
#[path = "support/fixtures.rs"]
mod common;
#[path = "support/tenant_openrouter.rs"]
mod tenant_openrouter;

use aidash_application::tenancy::TEST_FIXTURE;
use aidash_server::{
	apps::execution::observe_once_for_test, domain::Run, federation::Federation, harness::Harness,
};
use common::{RuntimeFixture, TestApplication, awaited_tool_call, decide_tool_call};
use reinhardt_test::msw::{MockResponse, MockServiceWorker, rest};
use serde_json::{Value, json};
use std::sync::{
	Arc,
	atomic::{AtomicU16, Ordering},
};
use uuid::Uuid;

const OBSERVER: &str = "observer";

/// A Run that waits for a person's Tool call approval while the Tenant's
/// observer watches. msw serves the model, the Tool and the Decider.
struct Observed {
	_runtime: RuntimeFixture,
	f: Federation,
	app: TestApplication,
	token: String,
	task: Uuid,
	url: String,
	schema: String,
	upstream: MockServiceWorker,
	/// Status every Decider request is answered with; 0 answers normally.
	decider_status: Arc<AtomicU16>,
	admin: common::BrowserMapping,
}

impl Observed {
	async fn new(runtime: RuntimeFixture) -> Self {
		Self::with_fallback(runtime, false).await
	}

	async fn with_fallback(runtime: RuntimeFixture, fallback: bool) -> Self {
		let (mut f, url, schema) = runtime.parts();
		let openrouter = tenant_openrouter::install(&mut f);
		let upstream = MockServiceWorker::new();
		let decider_status = Arc::new(AtomicU16::new(0));
		upstream.handle(rest::post("/v1/chat/completions").respond_with(|request| {
			let body: Value = request.body_json().unwrap();
			let called = body["messages"]
				.as_array()
				.unwrap()
				.iter()
				.any(|message| message["role"] == "tool");
			let message = if called {
				json!({"role":"assistant","content":"Saved"})
			} else {
				json!({"role":"assistant","content":null,"tool_calls":[{"id":"call-save","type":"function",
					"function":{"name":"plugin_0","arguments":"{\"note\":\"save the report\"}"}}]})
			};
			let finish = if called { "stop" } else { "tool_calls" };
			MockResponse::json(
				json!({"choices":[{"index":0,"finish_reason":finish,"message":message}],
				"usage":{"prompt_tokens":1,"completion_tokens":1}}),
			)
		}));
		upstream.handle(rest::post("/effect").respond(MockResponse::json(json!({"saved":true}))));
		let status = decider_status.clone();
		upstream.handle(
			rest::post("/api/v1/systemone").respond_with(move |request| {
				let code = status.load(Ordering::SeqCst);
				if code != 0 {
					return MockResponse::text("private decider response").with_status(code);
				}
				let input: Value = request.body_json().unwrap();
				MockResponse::json(json!({
					"model": format!("{}-20260917", input["model"].as_str().unwrap()),
					"answers": answers(&input),
				}))
			}),
		);
		upstream.handle(rest::post("/api/alpha/decisions").respond_with(|request| {
			let input: Value = request.body_json().unwrap();
			MockResponse::json(json!({
				"model":"cloudflare/clef","provider":"Cloudflare","answers":answers(&input)
			}))
		}));
		upstream.start().await;
		let app = common::application(f.clone()).await;
		let (mut policy, token, task) =
			common::bootstrap_requiring_tool_call_approval(&f, &app, &upstream.url()).await;
		policy["subjects"]["observer-admin"] = json!({"kind":"user"});
		policy["policies"].as_array_mut().unwrap().push(json!({
			"id":"manage-observation",
			"effect":"allow",
			"subjects":{"ids":["observer-admin"]},
			"actions":["tenant.update","approval.read"],
			"resources":{"kinds":["tenant","subject"]}
		}));
		common::replace_policy(&f.store, "acme", policy).await;
		openrouter.connect("acme").await;
		*openrouter.endpoint.lock().unwrap() = format!("{}/api/v1", upstream.url());
		register_observer(&f, fallback).await;
		let admin = common::BrowserMapping::new(&f, "acme", "observer-admin").await;
		Self {
			_runtime: runtime,
			f,
			app,
			token,
			task,
			url,
			schema,
			upstream,
			decider_status,
			admin,
		}
	}

	async fn close(self) {
		self.upstream.stop().await;
		common::cleanup(self.f, &self.url, &self.schema).await;
	}

	/// Select `decider` as the Tenant's observer as its Tenant Administrator.
	async fn select(&self, revision: i64, decider: Value) -> (u16, Value) {
		self.admin
			.send(
				"PUT",
				"/api/tenants/acme/approval-observer",
				json!({"expected_revision":revision,"decider":decider}),
			)
			.await
	}

	/// Claim the task and step the Run until it waits for a person.
	async fn waiting_run(&self) -> (Run, Uuid) {
		let (status, claimed) = common::post(
			&self.app,
			&self.token,
			&format!("/api/tasks/{}/claim", self.task),
			json!({"revision":0,"agent":{"id":"research","version":"1.0.0"}}),
		)
		.await;
		assert_eq!(status, 200, "{claimed}");
		let run = self
			.f
			.store
			.runs(&TEST_FIXTURE)
			.await
			.unwrap()
			.into_iter()
			.find(|run| run.task_id == self.task)
			.unwrap();
		let harness = Harness {
			federation: self.f.clone(),
		};
		for _ in 0..20 {
			let current = self.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
			if let Some((approval, _)) = awaited_tool_call(&current) {
				return (current, approval);
			}
			harness.worker_once().await.unwrap();
		}
		panic!("the Run never waited for a Tool call approval");
	}

	/// The stored observation of `approval`: settlement, evidence and whether it is leased.
	async fn observation(&self, approval: Uuid) -> Option<(String, Option<Value>)> {
		sqlx::query_as("SELECT settlement, evidence FROM approval_observations WHERE approval = $1")
			.bind(approval)
			.fetch_optional(self.f.store.pool.fixture_driver())
			.await
			.unwrap()
	}

	fn decider_calls(&self) -> usize {
		self.upstream.calls_to("/api/v1/systemone").count()
	}

	async fn view(&self, token: &str, approval: Uuid) -> (u16, Value) {
		common::get(
			&self.app,
			token,
			&format!("/api/tenants/acme/approval-observations/capability/{approval}"),
		)
		.await
	}
}

fn answers(input: &Value) -> serde_json::Map<String, Value> {
	input["questions"]
		.as_object()
		.unwrap()
		.keys()
		.map(|name| (name.clone(), json!({"noul":0.9})))
		.collect()
}

/// A Shadow copy of the approval Decider approved for this Tenant.
async fn register_observer(f: &Federation, fallback: bool) {
	use aidash_domain::decision::observation::{BUILDER, OPTION_SOURCE, RULE};
	let mut entry = aidash_application::registry::system::approval_decider().unwrap();
	entry.id = OBSERVER.into();
	entry.tags.clear();
	entry.config["hook"] = json!("approval_observation");
	entry.config["builder"] = json!(BUILDER);
	entry.config["option_source"] = json!(OPTION_SOURCE);
	entry.config["rule"] = json!(RULE);
	entry.config["mode"] = json!("shadow");
	entry.config["max_calls_per_run"] = json!(if fallback { 2 } else { 1 });
	if !fallback {
		entry.config["routes"].as_array_mut().unwrap().truncate(1);
	}
	f.registry
		.register(
			&aidash_domain::tenancy::TenantName::new("acme").unwrap(),
			entry,
		)
		.await
		.expect("the observer is registered");
	catalog(f, 0, true).await;
}

/// Set the Tenant's Catalog Approval of the observer.
async fn catalog(f: &Federation, revision: i64, enabled: bool) {
	aidash_server::authorization::Authorization {
		pool: f.store.pool.clone(),
	}
	.set_catalog(
		"acme",
		&common::default_node(&f.store, "acme").await.node,
		&aidash_domain::registry::EntityRef {
			id: OBSERVER.into(),
			version: "1.0.0".into(),
		},
		revision,
		enabled,
		"deployment_administrator",
	)
	.await
	.expect("the observer's Catalog Approval changes");
}

fn observer() -> Value {
	json!({"id":OBSERVER,"version":"1.0.0"})
}

fn report_range() -> String {
	let start = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
	let end = (chrono::Utc::now() + chrono::Duration::hours(1)).to_rfc3339();
	format!(
		"/api/tenants/acme/approval-observations/report?start={}&end={}",
		urlencoding(&start),
		urlencoding(&end)
	)
}

fn urlencoding(text: &str) -> String {
	text.replace('+', "%2B").replace(':', "%3A")
}

#[rstest::rstest]
#[tokio::test]
async fn the_observer_records_a_verdict_beside_the_persons_label_without_settling_the_call(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: only a Tenant Administrator may select the observer.
	let o = Observed::new(runtime).await;
	let (status, body) = common::request(
		&o.app,
		&o.token,
		"PUT",
		"/api/tenants/acme/approval-observer",
		json!({"expected_revision":0,"decider":observer()}),
	)
	.await;
	assert_eq!(status, 403, "a member selected the observer: {body}");
	let (status, selected) = o.select(0, observer()).await;
	assert_eq!(status, 200, "{selected}");
	assert_eq!(selected["revision"], 1);
	assert_eq!(selected["decider"]["id"], OBSERVER);
	let (status, read) = o
		.admin
		.send("GET", "/api/tenants/acme/approval-observer", Value::Null)
		.await;
	assert_eq!(
		(status, read["revision"].clone()),
		(200, json!(1)),
		"{read}"
	);
	let (run, approval) = o.waiting_run().await;
	let (settlement, evidence) = o.observation(approval).await.expect("captured");
	assert_eq!(settlement, "pending");
	assert!(evidence.is_none());
	assert_eq!(
		o.decider_calls(),
		0,
		"capture alone never calls the Decider"
	);

	// Act: one observer pass.
	assert!(observe_once_for_test(&o.f).await.unwrap());

	// Assert: the Decider was asked once, and the call still waits for a person.
	assert_eq!(o.decider_calls(), 1);
	let (_, evidence) = o.observation(approval).await.unwrap();
	let evidence = evidence.expect("evidence recorded");
	assert_eq!(evidence["outcome"]["status"], "available", "{evidence}");
	let current = o.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	assert_eq!(
		awaited_tool_call(&current).map(|(id, _)| id),
		Some(approval)
	);
	assert_eq!(o.upstream.calls_to("/effect").count(), 0);
	// Nothing is left for a second pass, and no second provider call is made.
	assert!(!observe_once_for_test(&o.f).await.unwrap());
	assert_eq!(o.decider_calls(), 1);

	// Act: the person allows the call.
	let (status, decided) = decide_tool_call(&o.app, &o.token, approval, "allow_once").await;
	assert_eq!(status, 200, "{decided}");

	// Assert: the person's decision is the label; a viewer of the approval sees
	// the verdict and the label, but no raw arguments.
	let (settlement, _) = o.observation(approval).await.unwrap();
	assert_ne!(settlement, "pending");
	let (status, view) = o.view(&o.token, approval).await;
	assert_eq!(status, 200, "{view}");
	assert_eq!(view["human_label"], "allow", "{view}");
	assert_eq!(view["decider"]["id"], OBSERVER);
	assert_eq!(view["settings_revision"], 1);
	assert!(!view.to_string().contains("save the report"), "{view}");
	// The Tenant aggregate needs administrative permission.
	let (status, _) = common::get(&o.app, &o.token, &report_range()).await;
	assert!(
		matches!(status, 401 | 403),
		"a member read the report: {status}"
	);
	let (status, report) = o.admin.send("GET", &report_range(), Value::Null).await;
	assert_eq!(status, 200, "{report}");
	assert_eq!(report["metrics"]["total_approvals"], 1, "{report}");
	assert_eq!(report["metrics"]["comparable"], 1, "{report}");
	assert_eq!(
		report["metrics"]["confusion"]["shadow_block_human_allow"], 1,
		"{report}"
	);
	assert!(
		!report.to_string().contains(&approval.to_string()),
		"{report}"
	);
	o.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn an_observer_withdrawn_after_capture_is_an_explicit_unavailable_observation(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: the approval is captured, then the Tenant withdraws the observer.
	let o = Observed::new(runtime).await;
	let (status, body) = o.select(0, observer()).await;
	assert_eq!(status, 200, "{body}");
	let (_, approval) = o.waiting_run().await;
	catalog(&o.f, 1, false).await;

	// Act
	assert!(observe_once_for_test(&o.f).await.unwrap());

	// Assert: no provider call; the observation says why it has no verdict.
	assert_eq!(o.decider_calls(), 0);
	let (_, evidence) = o.observation(approval).await.unwrap();
	let evidence = evidence.expect("evidence recorded");
	assert_eq!(evidence["outcome"]["status"], "unavailable", "{evidence}");
	assert_eq!(
		evidence["outcome"]["reason"], "definition_unapproved",
		"{evidence}"
	);
	let (status, view) = o.view(&o.token, approval).await;
	assert_eq!(status, 200, "{view}");
	assert_eq!(view["outcome"]["status"], "unavailable", "{view}");
	assert!(view["human_label"].is_null(), "{view}");
	o.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_decider_outage_leaves_no_verdict_and_is_never_called_again(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: the Decider route answers 503.
	let o = Observed::new(runtime).await;
	let (status, body) = o.select(0, observer()).await;
	assert_eq!(status, 200, "{body}");
	let (_, approval) = o.waiting_run().await;
	o.decider_status.store(503, Ordering::SeqCst);

	// Act
	assert!(observe_once_for_test(&o.f).await.unwrap());
	let calls = o.decider_calls();
	assert!(!observe_once_for_test(&o.f).await.unwrap());

	// Assert: the attempt is accounted durably and never retried past its budget.
	assert_eq!(calls, 1);
	assert_eq!(
		o.decider_calls(),
		calls,
		"a settled observation was asked again"
	);
	let (_, evidence) = o.observation(approval).await.unwrap();
	let evidence = evidence.expect("evidence recorded");
	assert_eq!(
		evidence["outcome"],
		json!({"status":"unavailable","reason":"provider_failure"}),
		"{evidence}"
	);
	assert!(!evidence.to_string().contains("private decider response"));
	let (status, decided) = decide_tool_call(&o.app, &o.token, approval, "deny").await;
	assert_eq!(status, 200, "{decided}");
	let (status, report) = o.admin.send("GET", &report_range(), Value::Null).await;
	assert_eq!(status, 200, "{report}");
	let metrics = &report["metrics"];
	assert_eq!(metrics["total_approvals"], 1);
	assert_eq!(metrics["explicit_labels"], 1);
	assert_eq!(metrics["exclusions"]["unavailable_observations"], 1);
	assert_eq!(metrics["comparable"], 0);
	assert_eq!(metrics["agreement"]["value"], Value::Null);
	o.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn the_observer_setting_refuses_a_decider_of_another_hook_and_stale_revisions(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange
	let o = Observed::new(runtime).await;
	let built_in =
		json!({"id":aidash_application::registry::system::APPROVAL_DECIDER_ID,"version":"1.0.0"});

	// Act / Assert: an approval Decider is not an observer.
	let (status, body) = o.select(0, built_in).await;
	assert_eq!(status, 400, "{body}");
	let (status, body) = o.select(0, observer()).await;
	assert_eq!(status, 200, "{body}");
	// A stale revision conflicts; clearing the observer stops new captures.
	let (status, body) = o.select(0, Value::Null).await;
	assert_eq!(status, 409, "{body}");
	let (status, body) = o.select(1, Value::Null).await;
	assert_eq!(status, 200, "{body}");
	assert!(body["decider"].is_null());
	let (_, approval) = o.waiting_run().await;
	assert!(o.observation(approval).await.is_none());
	assert!(!observe_once_for_test(&o.f).await.unwrap());
	o.close().await;
}

#[rstest::rstest]
#[case::unavailable(503, true)]
#[case::account_refused(402, false)]
#[tokio::test]
async fn an_approval_observer_uses_its_next_route_only_on_unavailability(
	#[case] first_status: u16,
	#[case] uses_fallback: bool,
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	let o = Observed::with_fallback(runtime, true).await;
	let (status, body) = o.select(0, observer()).await;
	assert_eq!(status, 200, "{body}");
	let (run, approval) = o.waiting_run().await;
	o.decider_status.store(first_status, Ordering::SeqCst);

	assert!(observe_once_for_test(&o.f).await.unwrap());

	let (_, evidence) = o.observation(approval).await.unwrap();
	let evidence = evidence.expect("a route outcome is recorded");
	let routes = evidence["routes"].as_array().unwrap();
	assert_eq!(routes[0]["route"], 0);
	assert_eq!(o.decider_calls(), 1);
	let fallback = o.upstream.calls_to("/api/alpha/decisions").all();
	if uses_fallback {
		assert_eq!(routes.len(), 2, "{evidence}");
		assert_eq!(routes[1]["route"], 1);
		assert_eq!(routes[1]["model"], "cloudflare/clef");
		assert_eq!(evidence["outcome"]["status"], "available");
		assert_eq!(fallback.len(), 1);
		let body: Value = fallback[0].body_json().unwrap();
		assert_eq!(
			body["provider"]["only"],
			json!(["cloudflare", "deepinfra", "primeintellect"])
		);
	} else {
		assert_eq!(routes.len(), 1, "{evidence}");
		assert_eq!(evidence["outcome"]["status"], "unavailable");
		assert!(fallback.is_empty());
	}
	let current = o.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	assert_eq!(
		awaited_tool_call(&current).map(|(id, _)| id),
		Some(approval)
	);
	assert_eq!(o.upstream.calls_to("/effect").count(), 0);
	o.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_human_denial_before_observation_remains_the_label_after_the_worker_runs(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	let o = Observed::new(runtime).await;
	let (status, body) = o.select(0, observer()).await;
	assert_eq!(status, 200, "{body}");
	let (_, approval) = o.waiting_run().await;

	let (status, body) = decide_tool_call(&o.app, &o.token, approval, "deny").await;
	assert_eq!(status, 200, "{body}");
	let (settlement, evidence) = o.observation(approval).await.unwrap();
	assert_eq!(settlement, "human_deny");
	assert!(evidence.is_none());

	assert!(observe_once_for_test(&o.f).await.unwrap());
	let (status, view) = o.view(&o.token, approval).await;
	assert_eq!(status, 200, "{view}");
	assert_eq!(view["human_label"], "deny");
	assert_eq!(view["outcome"]["status"], "available");
	let (status, report) = o.admin.send("GET", &report_range(), Value::Null).await;
	assert_eq!(status, 200, "{report}");
	assert_eq!(report["metrics"]["comparable"], 1);
	assert_eq!(report["metrics"]["confusion"]["shadow_block_human_deny"], 1);
	assert_eq!(o.decider_calls(), 1);
	assert_eq!(o.upstream.calls_to("/effect").count(), 0);
	o.close().await;
}
