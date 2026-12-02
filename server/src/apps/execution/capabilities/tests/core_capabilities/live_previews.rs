//! Live previews: status, tickets, limits and the lifecycle stops that need no Pod.
use super::*;
use chrono::{Duration, Utc};

async fn working_area(c: &CoreFixture, run: Uuid) -> (Uuid, String) {
	let (status, created) = request(
		&c.app,
		&c.token,
		"POST",
		&path_for_patch(run),
		json!({"idempotency_key":Uuid::new_v4(),"expected_revision":1,"preconditions":{"index.html":null},"patch":"*** Begin Patch\n*** Add File: index.html\n+<html>live</html>\n*** End Patch"}),
	)
	.await;
	assert_eq!(status, 200, "{created}");
	let (status, area) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("/api/executions/{run}/working-area"),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{area}");
	let id = serde_json::from_value(area["id"].clone()).unwrap();
	let digest: String = serde_json::from_value(
		area["manifest"]
			.as_array()
			.unwrap()
			.iter()
			.find(|file| file["path"] == "index.html")
			.unwrap()["digest"]
			.clone(),
	)
	.unwrap();
	(id, digest)
}

#[allow(clippy::too_many_arguments)]
async fn insert_running(
	c: &CoreFixture,
	id: Uuid,
	run: Uuid,
	area: Uuid,
	revision: i64,
	state: &str,
) {
	let now = Utc::now();
	sqlx::query(
		"INSERT INTO core_live_previews
		 (id, tenant, run_id, area_id, revision, port, state, idle_seconds,
		  absolute_seconds, started_at, last_request_at, expires_at, pod_host,
		  termination_confirmed)
		 VALUES ($1, 'acme', $2, $3, $4, 3000, $5, 900, 7200, $6, $6, $7, '10.0.0.7', false)",
	)
	.bind(id)
	.bind(run)
	.bind(area)
	.bind(revision)
	.bind(state)
	.bind(now)
	.bind(now + Duration::seconds(7200))
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
}

async fn live_row(c: &CoreFixture, id: Uuid) -> (String, Option<String>, bool) {
	sqlx::query_as(
		"SELECT state, stop_reason, termination_confirmed FROM core_live_previews WHERE id = $1",
	)
	.bind(id)
	.fetch_one(c.f.store.pool.fixture_driver())
	.await
	.unwrap()
}

#[rstest::rstest]
#[tokio::test]
async fn a_run_without_a_live_preview_reads_null(#[future] capability_fixture: CoreFixture) {
	let c = capability_fixture.await;
	let run = admit(&c).await;
	let (status, body) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("/api/executions/{}/live-preview", run.id),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{body}");
	assert_eq!(body, json!({"live_preview": null, "may_stop": true}));
}

#[rstest::rstest]
#[tokio::test]
async fn live_preview_http_returns_unavailable_when_the_pool_times_out(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let run = admit(&c).await;
	// Keep the pool wait well below the application's HTTP deadline.
	let pool =
		c.f.store
			.pool
			.options()
			.clone()
			.max_connections(1)
			.min_connections(0)
			.acquire_timeout(std::time::Duration::from_secs(1))
			.connect_with(c.f.store.pool.connect_options().as_ref().clone())
			.await
			.unwrap();
	let mut federation = c.f.clone();
	federation.store.pool = pool.clone().into();
	let app = common::application_with_settings(federation, Default::default()).await;
	let held = pool.acquire().await.unwrap();
	let error = pool.acquire().await.err().unwrap();
	assert!(matches!(error, sqlx::Error::PoolTimedOut));
	let authorization = format!("Bearer {}", c.token);
	let response = common::http_response(
		&app,
		"GET",
		&format!("/api/executions/{}/live-preview", run.id),
		&[("authorization", &authorization)],
		b"",
	)
	.await;
	assert_eq!(response.status_code(), 503);
	assert_eq!(response.headers()[http::header::RETRY_AFTER], "1");
	drop(held);
	drop(app);
	pool.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn missing_runs_and_administrator_refusals_are_distinct(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	for (token, expected) in [(&c.token, 404), (&c.f.config.api_token, 403)] {
		for (method, suffix) in [("GET", ""), ("POST", "/stop")] {
			let (status, body) = request(
				&c.app,
				token,
				method,
				&format!("/api/executions/{}/live-preview{suffix}", Uuid::nil()),
				Value::Null,
			)
			.await;
			assert_eq!(status, expected, "{method} {suffix}: {body}");
		}
	}
}

#[rstest::rstest]
#[tokio::test]
async fn live_preview_stop_authority_belongs_to_the_viewer(
	#[future] capability_fixture: CoreFixture,
) {
	let mut c = capability_fixture.await;
	let run = admit(&c).await;
	let (area, _) = working_area(&c, run.id).await;
	let preview = Uuid::new_v4();
	insert_running(&c, preview, run.id, area, 1, "running").await;
	let credential = common::issued_credential(&c.f.store, "acme", "bob").await;
	let bob = credential["token"].as_str().unwrap();
	c.policy["policies"].as_array_mut().unwrap().push(json!({
		"id":"no-run-control","effect":"deny","subjects":{"ids":["alice","bob"]},
		"actions":["run.control"],"resources":{"kinds":["run"]}
	}));
	common::replace_policy(&c.f.store, "acme", c.policy.clone()).await;
	let path = format!("/api/executions/{}/live-preview", run.id);
	let (status, body) = request(&c.app, &c.token, "GET", &path, Value::Null).await;
	assert_eq!(status, 200, "{body}");
	assert_eq!(
		body["may_stop"], true,
		"the requester may stop without run.control"
	);
	// The Area belongs to Alice, so Bob cannot read even its status. A Run's
	// cancellation authority also requires this same visibility decision.
	let (status, body) = request(&c.app, bob, "GET", &path, Value::Null).await;
	assert_eq!(status, 404, "{body}");
	let stop = format!("{path}/stop");
	let (status, body) = request(&c.app, bob, "POST", &stop, Value::Null).await;
	assert_eq!(status, 404, "{body}");
	assert_eq!(live_row(&c, preview).await.0, "running");
	let (status, body) = request(&c.app, &c.token, "POST", &stop, Value::Null).await;
	assert_eq!(status, 200, "{body}");
	assert_eq!(body["live_preview"]["state"], "stopped");
}

#[rstest::rstest]
#[tokio::test]
async fn a_deployment_without_a_preview_domain_issues_no_live_ticket(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let (status, body) = request(
		&c.app,
		&c.token,
		"POST",
		"/api/previews/live-tickets",
		json!({"live_preview_id": Uuid::nil()}),
	)
	.await;
	assert_eq!(status, 404, "{body}");
	let run = admit(&c).await;
	let (area, _) = working_area(&c, run.id).await;
	let preview = Uuid::new_v4();
	insert_running(&c, preview, run.id, area, 1, "running").await;
	let (status, body) = request(
		&c.app,
		&c.token,
		"POST",
		"/api/previews/live-tickets",
		json!({"live_preview_id": preview}),
	)
	.await;
	assert_eq!(status, 409, "{body}");
	assert_eq!(body["error"]["code"], "PREVIEW_UNAVAILABLE");
}

#[rstest::rstest]
#[tokio::test]
async fn invalid_live_preview_inputs_use_the_house_json_contract(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let limits =
		json!({"tenant":"acme","idle_seconds":600,"absolute_seconds":3600,"expected_revision":0});
	let ticket = json!({"live_preview_id":Uuid::nil()});
	for (method, path, valid) in [
		("POST", "/api/previews/live-tickets", ticket),
		("PUT", "/api/preview-limits/acme", limits),
	] {
		let mut unknown = valid.clone();
		unknown["unexpected"] = json!(true);
		for input in [json!({}), unknown] {
			let (status, body) = request(&c.app, &c.token, method, path, input).await;
			assert_eq!(status, 422, "{method} {path}: {body}");
		}
	}
}

#[rstest::rstest]
#[tokio::test]
async fn a_tenant_lowers_its_limits_within_the_deployment_ceilings(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	let (f, url, schema) = fixture.runtime.parts();
	bootstrap(&f, &fixture.application, "http://127.0.0.1:9").await;
	let admin = common::BrowserMapping::new(&f, "acme", "alice").await;
	let (status, body) = admin
		.send("GET", "/api/preview-limits/acme", Value::Null)
		.await;
	assert_eq!(status, 200, "{body}");
	assert_eq!(body["idle_seconds"], 900);
	assert_eq!(body["absolute_seconds"], 7200);
	assert_eq!(body["ceiling_idle_seconds"], 900);
	assert_eq!(body["ceiling_absolute_seconds"], 7200);
	assert_eq!(body["background_maximum_seconds"], 14_400);
	assert_eq!(body["ceiling_background_maximum_seconds"], 14_400);
	let (status, body) = admin
		.send(
			"PUT",
			"/api/preview-limits/acme",
			json!({"tenant":"acme","idle_seconds":600,"absolute_seconds":3600,
				"expected_revision":0,"background_maximum_seconds":14401}),
		)
		.await;
	assert_eq!(status, 400, "{body}");
	assert_eq!(body["error"]["code"], "BACKGROUND_TIME_LIMIT_EXCEEDED");
	assert_eq!(body["error"]["details"]["maximum_seconds"], 14_400);
	let (status, body) = admin
		.send(
			"PUT",
			"/api/preview-limits/acme",
			json!({"tenant":"acme","idle_seconds":600,"absolute_seconds":3600,"expected_revision":0,"background_maximum_seconds":7200}),
		)
		.await;
	assert_eq!(status, 200, "{body}");
	assert_eq!(body["idle_seconds"], 600);
	assert_eq!(body["absolute_seconds"], 3600);
	assert_eq!(body["revision"], 1);
	assert_eq!(body["background_maximum_seconds"], 7200);
	let (status, body) = admin
		.send(
			"PUT",
			"/api/preview-limits/acme",
			json!({"tenant":"acme","idle_seconds":3600,"absolute_seconds":7200,"expected_revision":1}),
		)
		.await;
	assert_eq!(status, 200, "{body}");
	assert_eq!(
		body["idle_seconds"], 900,
		"a Tenant cannot raise the Deployment's idle ceiling"
	);
	assert_eq!(body["absolute_seconds"], 7200);
	assert_eq!(body["background_maximum_seconds"], 7200);
	let (status, body) = admin
		.send(
			"PUT",
			"/api/preview-limits/acme",
			json!({"tenant":"acme","idle_seconds":600,"absolute_seconds":3600,"expected_revision":0}),
		)
		.await;
	assert_eq!(status, 409, "{body}");
	cleanup(f, &url, &schema).await;
}

#[rstest::rstest]
#[tokio::test]
async fn cancelling_the_run_stops_its_live_preview(#[future] capability_fixture: CoreFixture) {
	let c = capability_fixture.await;
	let run = admit(&c).await;
	let (area, _digest) = working_area(&c, run.id).await;
	let preview = Uuid::new_v4();
	insert_running(&c, preview, run.id, area, 1, "running").await;
	let (status, body) = request(
		&c.app,
		&c.token,
		"POST",
		&format!("/api/executions/{}/control", run.id),
		json!({"action":"cancel"}),
	)
	.await;
	assert_eq!(status, 200, "{body}");
	let (state, reason, confirmed) = live_row(&c, preview).await;
	assert_eq!(state, "stopped");
	assert_eq!(reason.as_deref(), Some("run_cancelled"));
	assert!(!confirmed, "the Pod proof is still owed");
}

#[rstest::rstest]
#[tokio::test]
async fn a_newer_revision_marks_a_running_preview_stale(#[future] capability_fixture: CoreFixture) {
	let c = capability_fixture.await;
	let run = admit(&c).await;
	let (area, digest) = working_area(&c, run.id).await;
	let preview = Uuid::new_v4();
	insert_running(&c, preview, run.id, area, 1, "running").await;
	let (status, body) = request(
		&c.app,
		&c.token,
		"POST",
		&path_for_patch(run.id),
		json!({"idempotency_key":Uuid::new_v4(),"expected_revision":2,"preconditions":{"index.html":digest},"patch":"*** Begin Patch\n*** Update File: index.html\n@@\n-<html>live</html>\n+<html>newer</html>\n*** End Patch"}),
	)
	.await;
	assert_eq!(
		status, 200,
		"a later publication advances the revision: {body}"
	);
	let (status, body) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("/api/executions/{}/live-preview", run.id),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{body}");
	assert_eq!(body["live_preview"]["state"], "stale");
	assert_eq!(body["live_preview"]["revision"], 1);
	assert_eq!(body["live_preview"]["stop_reason"], Value::Null);
	// The stored state keeps running: stale is a visible state, not a stop.
	let (state, reason, _) = live_row(&c, preview).await;
	assert_eq!(state, "running");
	assert_eq!(reason, None);
}

/// Exercise cleanup when the Runner starts a preview after cancellation or
/// returns an error after receiving the start request.
#[rstest::rstest]
#[case::stop_confirmed(Some(false))]
#[case::stop_retry_after_earlier_proof(Some(true))]
#[case::stop_retry_after_failed_start(None)]
#[tokio::test]
async fn live_preview_start_requires_termination_proof_after_cancel_or_failure(
	#[future] capability_fixture: CoreFixture,
	#[case] earlier_stop_proof: Option<bool>,
) {
	use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
	let failed_start = earlier_stop_proof.is_none();
	let fail_cancel = earlier_stop_proof != Some(false);
	let reason = if failed_start {
		"start_failed"
	} else {
		"run_cancelled"
	};
	let case = "M6 Live preview start racing the cancel";
	let note =
		|what: &str, value: &dyn std::fmt::Debug| eprintln!("#781 {case} | {what} | {value:?}");
	let c = capability_fixture.await;
	let run = admit(&c).await;
	let (_area, _) = working_area(&c, run.id).await;
	let run = c.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	// The stub Runner.
	let released = Arc::new(AtomicBool::new(false));
	let dispatched = Arc::new(AtomicUsize::new(0));
	let cancels = Arc::new(AtomicUsize::new(0));
	let router = {
		let (released, dispatched, cancels) =
			(released.clone(), dispatched.clone(), cancels.clone());
		reinhardt::test::stub::StubRouter::new()
			.post("/v2/pods/ensure", |_request| async {
				Ok(reinhardt::Response::ok()
					.with_json(&json!({"protocol":"aidash-runner/2","pod":"pod","claim":"claim"}))
					.unwrap())
			})
			.post("/v2/previews/start", move |_request| {
				let (released, dispatched) = (released.clone(), dispatched.clone());
				async move {
					dispatched.fetch_add(1, Ordering::SeqCst);
					// The Runner answers once the port accepts connections.
					while !released.load(Ordering::SeqCst) {
						tokio::time::sleep(std::time::Duration::from_millis(20)).await;
					}
					if failed_start {
						return Ok(reinhardt::Response::new(
							http::StatusCode::INTERNAL_SERVER_ERROR,
						));
					}
					Ok(reinhardt::Response::ok()
						.with_json(&json!({"operation_id":"preview","address":"10.0.0.9:3000"}))
						.unwrap())
				}
			})
			.post("/v2/previews/stop", move |_request| {
				let cancels = cancels.clone();
				async move {
					cancels.fetch_add(1, Ordering::SeqCst);
					if fail_cancel {
						return Ok(reinhardt::Response::new(
							http::StatusCode::INTERNAL_SERVER_ERROR,
						));
					}
					Ok(reinhardt::Response::ok()
						.with_json(&json!({"operation_id":"preview","status":"stopped"}))
						.unwrap())
				}
			})
			.into_server_router()
	};
	let runner = reinhardt::test::fixtures::server::test_server_guard(router).await;
	// A store that reaches the stub Runner and has a preview domain. The
	// application keeps its own store, so its cancel marks rows as it would.
	let mut store = c.f.store.clone();
	let mut profile = (*c.f.store.capabilities.0).clone();
	profile.runner = Some(
		serde_json::from_value(json!({
			"endpoint": runner.url, "token_env": "AIDASH_COMMAND_CLEANUP_TEST_TOKEN",
			"image": "stub", "runtime_class": "stub", "namespace": "stub",
		}))
		.unwrap(),
	);
	store.capabilities = aidash_server::capabilities::Runtime::new(profile).unwrap();
	store.preview_domain = Some("preview.example.test".into());
	let authority =
		aidash_server::authorization::services::execution::StepAuthority::begin(&c.f, &run)
			.await
			.unwrap();
	let start = {
		let (store, run) = (store.clone(), run.clone());
		tokio::spawn(async move {
			authority
				.live_preview_start(&store, &run, "python3 -m http.server 3000", 3000)
				.await
		})
	};
	let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
	while dispatched.load(Ordering::SeqCst) == 0 {
		assert!(
			!start.is_finished(),
			"the start ended before its dispatch: {:?}",
			start.await
		);
		assert!(
			tokio::time::Instant::now() < deadline,
			"no dispatch reached the stub Runner"
		);
		tokio::time::sleep(std::time::Duration::from_millis(50)).await;
	}
	let row: (Uuid, String) =
		sqlx::query_as("SELECT id, state FROM core_live_previews WHERE run_id = $1")
			.bind(run.id)
			.fetch_one(c.f.store.pool.fixture_driver())
			.await
			.unwrap();
	note("row while the start waits for the Runner", &row);
	if let Some(earlier_stop_proof) = earlier_stop_proof {
		let (status, body) = request(
			&c.app,
			&c.token,
			"POST",
			&format!("/api/executions/{}/control", run.id),
			json!({"action":"cancel"}),
		)
		.await;
		assert_eq!(status, 200, "cancel: {body}");
		note("cancel status", &(status, &body["control"]));
		note(
			"row after the cancel (state, stop_reason, confirmed)",
			&live_row(&c, row.0).await,
		);
		if earlier_stop_proof {
			// A prior sweep confirmed termination before this late running reply.
			sqlx::query("UPDATE core_live_previews SET termination_confirmed = true WHERE id = $1")
				.bind(row.0)
				.execute(c.f.store.pool.fixture_driver())
				.await
				.unwrap();
		}
	}
	released.store(true, Ordering::SeqCst);
	let started = start.await.unwrap();
	let result = started.as_ref().expect("start result");
	assert_eq!(result["status"]["state"], "stopped");
	assert_eq!(result["status"]["stop_reason"], reason);
	assert_eq!(
		live_row(&c, row.0).await,
		(
			String::from("stopped"),
			Some(reason.to_owned()),
			!fail_cancel
		)
	);
	if failed_start {
		use reinhardt::query::{Alias, Expr, PostgresQueryBuilder, Query};
		let hold: bool = sqlx::query_scalar(
			&Query::select()
				.expr(Expr::exists(
					Query::select()
						.expr(Expr::value(1))
						.from(Alias::new("core_retention_holds"))
						.and_where(Expr::col("holder_kind").eq("live_preview"))
						.and_where(Expr::col("holder_id").eq(row.0.to_string()))
						.to_owned(),
				))
				.to_string(PostgresQueryBuilder),
		)
		.fetch_one(c.f.store.pool.fixture_driver())
		.await
		.unwrap();
		assert!(
			hold,
			"the revision stays retained until the Runner confirms the stop"
		);
	}
	note(
		"live_preview_start result",
		&started
			.as_ref()
			.map(|value| value["status"]["state"].clone())
			.map_err(|error| error.to_string()),
	);
	note(
		"row after the start finished (state, stop_reason, confirmed)",
		&live_row(&c, row.0).await,
	);
	let (status, body) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("/api/executions/{}/live-preview", run.id),
		Value::Null,
	)
	.await;
	note(
		"GET live-preview: status, state, stop_reason",
		&(
			status,
			&body["live_preview"]["state"],
			&body["live_preview"]["stop_reason"],
		),
	);
	let (_, run_body) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("/api/executions/{}", run.id),
		Value::Null,
	)
	.await;
	note(
		"Run phase, control",
		&(&run_body["phase"], &run_body["control"]),
	);
	tokio::time::sleep(std::time::Duration::from_secs(3)).await;
	note(
		"Runner cancel requests within 3 s",
		&cancels.load(Ordering::SeqCst),
	);
	let holds: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM core_live_previews WHERE run_id = $1 AND state <> 'stopped'",
	)
	.bind(run.id)
	.fetch_one(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	assert_eq!(holds, 0);
	assert!(
		cancels.load(Ordering::SeqCst) > 0,
		"Runner must be cancelled"
	);
	assert_eq!(body["live_preview"]["state"], "stopped");
	assert_eq!(body["live_preview"]["stop_reason"], reason);
	note("rows of the cancelled Run not stopped", &holds);
	drop(runner);
	c.close().await;
}

use super::preview_tests::{
	DASHBOARD, PreviewGateway, assert_confined, issue_ticket, offer_previews, ticket_parts,
};
use reinhardt_test::msw::{MockResponse, MockServiceWorker, rest};

/// The port a started msw worker listens on, which the Live preview declares.
fn port_of(worker: &MockServiceWorker) -> u16 {
	reqwest::Url::parse(&worker.url()).unwrap().port().unwrap()
}

/// The preview's Web server inside the Pod: it sets headers of its own that
/// the gateway must not pass through, and echoes what it receives.
async fn pod_web_server() -> MockServiceWorker {
	let app = MockServiceWorker::new();
	app.handle(
		rest::get("/").respond(
			MockResponse::text("<html>live</html>")
				.with_header("content-type", "text/html")
				.with_header("content-security-policy", "default-src *")
				.with_header("cross-origin-resource-policy", "cross-origin")
				.with_header("set-cookie", "app=1; Path=/"),
		),
	);
	app.handle(rest::post("/api/echo").respond_with(|request| {
		MockResponse::text(request.body.clone().unwrap_or_default()).with_status(201)
	}));
	app.start().await;
	app
}

/// The Runner's Execution Pod API for Live previews (#745): the preview's
/// address answers with the Web server's port, and a stop is confirmed.
async fn preview_runner(address: String) -> MockServiceWorker {
	let runner = MockServiceWorker::new();
	runner.handle(rest::post("/v2/pods/ensure").respond(MockResponse::json(
		json!({"protocol":"aidash-runner/2","pod":"pod","claim":"claim"}),
	)));
	runner.handle(rest::post("/v2/previews/start").respond(MockResponse::json(
		json!({"operation_id":"preview","address":address}),
	)));
	runner.handle(rest::post("/v2/previews/stop").respond_with(|request| {
		let body: Value = request.body_json().unwrap();
		MockResponse::json(json!({"operation_id":body["operation_id"],"status":"stopped"}))
	}));
	runner.start().await;
	runner
}

/// A store that reaches `runner` and offers previews, as the worker's would.
fn runner_store(c: &CoreFixture, runner: &MockServiceWorker) -> aidash_server::store::Store {
	let mut store = c.f.store.clone();
	let mut profile = (*c.f.store.capabilities.0).clone();
	profile.runner = Some(
		serde_json::from_value(json!({
			"endpoint": runner.url(), "token_env": "AIDASH_COMMAND_CLEANUP_TEST_TOKEN",
			"image": "stub", "runtime_class": "stub", "namespace": "stub",
		}))
		.unwrap(),
	);
	store.capabilities = aidash_server::capabilities::Runtime::new(profile).unwrap();
	store.preview_domain = Some("localhost".into());
	store
}

/// Start the Run's Live preview through the tool's path, after its admission.
async fn start_live(
	c: &CoreFixture,
	store: &aidash_server::store::Store,
	run: &aidash_server::domain::Run,
	port: u16,
) -> aidash_server::Result<Value> {
	let authority =
		aidash_server::authorization::services::execution::StepAuthority::begin(&c.f, run)
			.await
			.unwrap();
	authority
		.live_preview_start(store, run, "npm run dev", port)
		.await
}

async fn live_holds(c: &CoreFixture, id: Uuid) -> i64 {
	sqlx::query_scalar(
		"SELECT count(*) FROM core_retention_holds
		 WHERE holder_kind = 'live_preview' AND holder_id = $1",
	)
	.bind(id.to_string())
	.fetch_one(c.f.store.pool.fixture_driver())
	.await
	.unwrap()
}

fn stops_of(runner: &MockServiceWorker, id: Uuid) -> usize {
	runner
		.calls_to("/v2/previews/stop")
		.all()
		.iter()
		.filter(|call| call.body_json::<Value>().unwrap()["operation_id"] == json!(id.to_string()))
		.count()
}

/// Ticket, exchange and cookie for the Live preview `id`.
async fn open_live(c: &CoreFixture, gateway: &PreviewGateway, id: Uuid) -> (String, String) {
	let (status, issued) = issue_ticket(
		c,
		"/api/previews/live-tickets",
		json!({"live_preview_id": id}),
	)
	.await;
	assert_eq!(status, 200, "{issued}");
	let (host, ticket) = ticket_parts(&issued);
	let cookie = gateway.exchange(&host, &ticket).await;
	(host, cookie)
}

/// Start the serving runtime. Its retention loop makes a pass on startup.
async fn preview_runtime(
	c: &CoreFixture,
	store: &aidash_server::store::Store,
) -> aidash_server::bootstrap::RuntimeTasks {
	let mut federation = c.f.clone();
	federation.store = store.clone();
	aidash_server::bootstrap::RuntimeTasks::start(
		federation,
		0,
		reinhardt::server::ShutdownCoordinator::new(std::time::Duration::from_secs(20)),
		Some(aidash_server::sse::Service::new(Default::default())),
	)
	.await
	.unwrap()
}

async fn wait_for_preview_stop(
	c: &CoreFixture,
	runner: &MockServiceWorker,
	id: Uuid,
	attempt: usize,
	expect_proof: bool,
) {
	tokio::time::timeout(std::time::Duration::from_secs(30), async {
		loop {
			if stops_of(runner, id) >= attempt && (!expect_proof || live_row(c, id).await.2) {
				return;
			}
			tokio::time::sleep(std::time::Duration::from_millis(50)).await;
		}
	})
	.await
	.expect("the retention pass should reach the Runner and apply its proof");
}

#[rstest::rstest]
#[tokio::test]
async fn a_live_preview_reaches_its_pod_only_through_the_gateway_and_stops_when_idle(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let run = admit(&c).await;
	working_area(&c, run.id).await;
	let run = c.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	let app = pod_web_server().await;
	let port = port_of(&app);
	let runner = preview_runner(format!("127.0.0.1:{port}")).await;
	let store = runner_store(&c, &runner);
	offer_previews(&c);
	let gateway = PreviewGateway::start(&c, None).await;

	let started = start_live(&c, &store, &run, port).await.unwrap();
	assert_eq!(started["status"]["state"], "running", "{started}");
	assert!(
		started.get("url").is_none() && !started.to_string().contains("127.0.0.1"),
		"a start never hands out an address for viewing: {started}"
	);
	let id: Uuid = serde_json::from_value(started["status"]["id"].clone()).unwrap();
	assert_eq!(live_holds(&c, id).await, 1, "the pinned revision is held");
	let start = runner.calls_to("/v2/previews/start").first().unwrap();
	let start: Value = start.body_json().unwrap();
	assert_eq!(start["port"], port);
	assert_eq!(start["operation_id"], id.to_string());
	let (host, cookie) = open_live(&c, &gateway, id).await;

	// The viewer's credentials and addresses stay at the gateway.
	let page = gateway
		.request(reqwest::Method::GET, &host, "/?tab=1", Some(&cookie))
		.header("accept", "text/html")
		.header("authorization", "Bearer viewer-secret")
		.header("x-forwarded-for", "203.0.113.9")
		.send()
		.await
		.unwrap();
	assert_eq!(page.status(), 200);
	assert_confined(&page, Some(DASHBOARD));
	let policy = page.headers()["content-security-policy"].to_str().unwrap();
	assert!(
		!policy.contains("default-src *"),
		"the Pod cannot replace the confinement: {policy}"
	);
	assert_eq!(page.headers()["set-cookie"], "app=1; Path=/");
	assert_eq!(page.text().await.unwrap(), "<html>live</html>");
	let forwarded = app.calls_to("/").first().unwrap();
	assert_eq!(forwarded.method, "GET");
	assert!(forwarded.url.ends_with("/?tab=1"), "{}", forwarded.url);
	assert_eq!(forwarded.headers["accept"], "text/html");
	for name in [
		"cookie",
		"authorization",
		"x-forwarded-for",
		"sec-fetch-site",
	] {
		assert!(
			!forwarded.headers.contains_key(name),
			"{name} reached the Pod: {:?}",
			forwarded.headers
		);
	}
	assert!(
		!format!("{:?}", forwarded.headers).contains(&cookie),
		"the session never reaches the Pod"
	);
	let echoed = gateway
		.request(reqwest::Method::POST, &host, "/api/echo", Some(&cookie))
		.header("content-type", "application/json")
		.body(r#"{"draft":1}"#)
		.send()
		.await
		.unwrap();
	assert_eq!(echoed.status(), 201);
	assert_eq!(echoed.text().await.unwrap(), r#"{"draft":1}"#);

	// Held back while a Read Recheck cannot be confirmed (ADR 0129).
	let calls = app.all_calls().len();
	sqlx::query("UPDATE core_live_previews SET unconfirmed_since = now() WHERE id = $1")
		.bind(id)
		.execute(c.f.store.pool.fixture_driver())
		.await
		.unwrap();
	let held = gateway.get(&host, "/", Some(&cookie)).await;
	assert_eq!(held.status(), 503);
	assert_eq!(held.text().await.unwrap(), "preview unavailable");
	assert_eq!(app.all_calls().len(), calls, "nothing reached the Pod");
	sqlx::query("UPDATE core_live_previews SET unconfirmed_since = NULL WHERE id = $1")
		.bind(id)
		.execute(c.f.store.pool.fixture_driver())
		.await
		.unwrap();
	assert_eq!(gateway.get(&host, "/", Some(&cookie)).await.status(), 200);

	// A request refreshes the idle deadline at most once a minute.
	sqlx::query(
		"UPDATE core_live_previews SET last_request_at = now() - interval '120 seconds' WHERE id = $1",
	)
	.bind(id)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	assert_eq!(gateway.get(&host, "/", Some(&cookie)).await.status(), 200);
	let refreshed: bool = sqlx::query_scalar(
		"SELECT last_request_at > now() - interval '30 seconds' FROM core_live_previews WHERE id = $1",
	)
	.bind(id)
	.fetch_one(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	assert!(refreshed, "an active request moves the idle deadline");

	// The Pod going away is a gateway error, not a stop.
	app.stop().await;
	let unreachable = gateway.get(&host, "/", Some(&cookie)).await;
	assert_eq!(unreachable.status(), 502);
	assert_eq!(live_row(&c, id).await.0, "running");

	// Past the idle limit the next request stops it; the hold waits for proof.
	sqlx::query(
		"UPDATE core_live_previews SET last_request_at = now() - interval '901 seconds' WHERE id = $1",
	)
	.bind(id)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	let idle = gateway.get(&host, "/", Some(&cookie)).await;
	assert_eq!(idle.status(), 410);
	assert_eq!(idle.text().await.unwrap(), "preview stopped");
	assert_eq!(
		live_row(&c, id).await,
		("stopped".into(), Some("idle".into()), false)
	);
	assert_eq!(live_holds(&c, id).await, 1, "held until the Pod is gone");
	assert_eq!(
		gateway.get(&host, "/", Some(&cookie)).await.status(),
		403,
		"a stopped preview is no longer served"
	);
	assert_eq!(stops_of(&runner, id), 0);
	let runtime = preview_runtime(&c, &store).await;
	wait_for_preview_stop(&c, &runner, id, 1, true).await;
	runtime.shutdown().await.unwrap();
	assert_eq!(stops_of(&runner, id), 1, "the sweep asks the Runner");
	assert_eq!(
		live_row(&c, id).await,
		("stopped".into(), Some("idle".into()), true)
	);
	assert_eq!(live_holds(&c, id).await, 0, "the proof releases the hold");
	let (status, body) = issue_ticket(
		&c,
		"/api/previews/live-tickets",
		json!({"live_preview_id": id}),
	)
	.await;
	assert_eq!(status, 404, "no ticket for a stopped preview: {body}");
	gateway.stop().await;
	c.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_replacement_and_the_absolute_limit_stop_a_live_preview_and_proof_settles_each(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let run = admit(&c).await;
	working_area(&c, run.id).await;
	let run = c.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	let app = pod_web_server().await;
	let port = port_of(&app);
	let runner = preview_runner(format!("127.0.0.1:{port}")).await;
	let mut store = runner_store(&c, &runner);
	offer_previews(&c);
	let gateway = PreviewGateway::start(&c, None).await;

	// A Deployment that admits one Pod port refuses any other.
	store.preview_pod_port = Some(3000);
	let error = start_live(&c, &store, &run, port).await.unwrap_err();
	assert!(
		error.to_string().contains("PREVIEW_PORT_NOT_ALLOWED"),
		"{error}"
	);
	store.preview_pod_port = None;
	assert_eq!(runner.calls_to("/v2/previews/start").count(), 0);

	// One Live preview per Run: a second start replaces the first.
	let first = start_live(&c, &store, &run, port).await.unwrap();
	let first: Uuid = serde_json::from_value(first["status"]["id"].clone()).unwrap();
	let second = start_live(&c, &store, &run, port).await.unwrap();
	assert_eq!(second["status"]["state"], "running", "{second}");
	let second: Uuid = serde_json::from_value(second["status"]["id"].clone()).unwrap();
	assert_eq!(
		live_row(&c, first).await,
		("stopped".into(), Some("replaced".into()), true)
	);
	assert_eq!(stops_of(&runner, first), 1);
	assert_eq!(live_holds(&c, first).await, 0);
	assert_eq!(live_holds(&c, second).await, 1);
	let running: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM core_live_previews WHERE run_id = $1 AND state = 'running'",
	)
	.bind(run.id)
	.fetch_one(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	assert_eq!(running, 1);

	// The absolute limit stops it even while it is in use.
	let (host, cookie) = open_live(&c, &gateway, second).await;
	assert_eq!(gateway.get(&host, "/", Some(&cookie)).await.status(), 200);
	sqlx::query(
		"UPDATE core_live_previews SET expires_at = now() - interval '1 second' WHERE id = $1",
	)
	.bind(second)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	let ended = gateway.get(&host, "/", Some(&cookie)).await;
	assert_eq!(ended.status(), 410);
	assert_eq!(
		live_row(&c, second).await,
		("stopped".into(), Some("absolute".into()), false)
	);

	// Without the Runner's proof the hold stays; the next sweep retries.
	runner.reset_handlers();
	runner.handle(
		rest::post("/v2/previews/stop")
			.respond(MockResponse::json(json!({"error":"unavailable"})).with_status(503)),
	);
	let runtime = preview_runtime(&c, &store).await;
	wait_for_preview_stop(&c, &runner, second, 1, false).await;
	runtime.shutdown().await.unwrap();
	assert_eq!(
		live_row(&c, second).await,
		("stopped".into(), Some("absolute".into()), false)
	);
	assert_eq!(live_holds(&c, second).await, 1, "no proof, no release");
	runner.reset_handlers();
	runner.handle(rest::post("/v2/previews/stop").respond_with(|request| {
		let body: Value = request.body_json().unwrap();
		MockResponse::json(json!({"operation_id":body["operation_id"],"status":"stopped"}))
	}));
	let prior_attempts = stops_of(&runner, second);
	let runtime = preview_runtime(&c, &store).await;
	wait_for_preview_stop(&c, &runner, second, prior_attempts + 1, true).await;
	runtime.shutdown().await.unwrap();
	assert_eq!(
		live_row(&c, second).await,
		("stopped".into(), Some("absolute".into()), true)
	);
	assert_eq!(live_holds(&c, second).await, 0);
	gateway.stop().await;
	c.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_viewer_who_loses_read_stops_the_live_preview_at_the_next_request(
	#[future] capability_fixture: CoreFixture,
) {
	let mut c = capability_fixture.await;
	let run = admit(&c).await;
	working_area(&c, run.id).await;
	let run = c.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	let app = pod_web_server().await;
	let port = port_of(&app);
	let runner = preview_runner(format!("127.0.0.1:{port}")).await;
	let store = runner_store(&c, &runner);
	offer_previews(&c);
	let gateway = PreviewGateway::start(&c, None).await;
	let started = start_live(&c, &store, &run, port).await.unwrap();
	let id: Uuid = serde_json::from_value(started["status"]["id"].clone()).unwrap();
	let (host, cookie) = open_live(&c, &gateway, id).await;
	assert_eq!(gateway.get(&host, "/", Some(&cookie)).await.status(), 200);
	let calls = app.all_calls().len();

	// A Working Area read that fails is an outage, not a refusal: the request
	// is refused and the preview keeps running (ADR 0070).
	let owner = sqlx::PgPool::connect(&c.owner_url).await.unwrap();
	let rename = |from: &str, to: &str| format!("ALTER TABLE {from} RENAME TO {to}");
	sqlx::query(&rename("core_areas", "core_areas_away"))
		.execute(&owner)
		.await
		.unwrap();
	let outage = gateway.get(&host, "/", Some(&cookie)).await;
	sqlx::query(&rename("core_areas_away", "core_areas"))
		.execute(&owner)
		.await
		.unwrap();
	owner.close().await;
	assert_eq!(outage.status(), 500);
	assert_eq!(app.all_calls().len(), calls, "nothing reached the Pod");
	assert_eq!(live_row(&c, id).await, ("running".into(), None, false));
	assert_eq!(gateway.get(&host, "/", Some(&cookie)).await.status(), 200);
	let calls = app.all_calls().len();

	c.policy["policies"].as_array_mut().unwrap().push(json!({
		"id":"no-file-read","effect":"deny","subjects":{"ids":["alice"]},
		"actions":["file.read"],"resources":{"kinds":["working_area"]}
	}));
	common::replace_policy(&c.f.store, "acme", c.policy.clone()).await;
	let refused = gateway.get(&host, "/", Some(&cookie)).await;
	assert_eq!(refused.status(), 404, "file.read masks the Working Area");
	assert_eq!(app.all_calls().len(), calls, "nothing reached the Pod");
	assert_eq!(
		live_row(&c, id).await,
		(
			"stopped".into(),
			Some("run_authority_revoked".into()),
			false
		)
	);
	gateway.stop().await;
	c.close().await;
}

/// A development server's hot-reload socket: it accepts a WebSocket upgrade
/// and echoes what it receives, and answers plain requests with a page. msw
/// cannot switch protocols, so this one is a bare listener. It keeps every
/// request head it received.
async fn hot_reload_server() -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let port = listener.local_addr().unwrap().port();
	let heads = Arc::new(std::sync::Mutex::new(Vec::new()));
	let seen = heads.clone();
	tokio::spawn(async move {
		loop {
			let Ok((mut socket, _)) = listener.accept().await else {
				return;
			};
			let seen = seen.clone();
			tokio::spawn(async move {
				let mut head = Vec::new();
				let mut byte = [0_u8; 1];
				while !head.ends_with(b"\r\n\r\n") {
					if socket.read(&mut byte).await.unwrap_or(0) == 0 {
						return;
					}
					head.push(byte[0]);
				}
				let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
				seen.lock().unwrap().push(head.clone());
				if !head.contains("upgrade: websocket") {
					let _ = socket
						.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npage")
						.await;
					return;
				}
				let _ = socket
					.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\nContent-Security-Policy: default-src *\r\n\r\n")
					.await;
				let mut buffer = [0_u8; 1024];
				loop {
					match socket.read(&mut buffer).await {
						Ok(0) | Err(_) => return,
						Ok(read) => {
							if socket.write_all(&buffer[..read]).await.is_err() {
								return;
							}
						}
					}
				}
			});
		}
	});
	(port, heads)
}

#[rstest::rstest]
#[tokio::test]
async fn a_hot_reload_socket_is_tunnelled_and_keeps_its_preview_slot_until_it_closes(
	#[future] capability_fixture: CoreFixture,
) {
	use tokio::io::{AsyncReadExt, AsyncWriteExt};
	let c = capability_fixture.await;
	let run = admit(&c).await;
	working_area(&c, run.id).await;
	let run = c.f.store.run(&TEST_FIXTURE, run.id).await.unwrap();
	let (port, heads) = hot_reload_server().await;
	let runner = preview_runner(format!("127.0.0.1:{port}")).await;
	let store = runner_store(&c, &runner);
	offer_previews(&c);
	// One slot for the preview, so the tunnel's hold on it is visible.
	let gateway = PreviewGateway::start(&c, Some((8, 8, 1))).await;
	let started = start_live(&c, &store, &run, port).await.unwrap();
	let id: Uuid = serde_json::from_value(started["status"]["id"].clone()).unwrap();
	let (host, cookie) = open_live(&c, &gateway, id).await;
	tokio::time::sleep(std::time::Duration::from_millis(200)).await;

	let mut socket = tokio::net::TcpStream::connect(gateway.address)
		.await
		.unwrap();
	socket
		.write_all(
			format!(
				"GET /hmr HTTP/1.1\r\nHost: {host}\r\nCookie: {}={cookie}\r\nAuthorization: Bearer viewer-secret\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: https://{host}\r\n\r\n",
				aidash_domain::preview::COOKIE
			)
			.as_bytes(),
		)
		.await
		.unwrap();
	let (status, headers, _) = super::preview_tests::read_response(&mut socket).await;
	assert_eq!(status, 101);
	assert_eq!(headers["upgrade"].to_ascii_lowercase(), "websocket");
	assert_eq!(
		headers["sec-websocket-accept"],
		"s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
	);
	let policy = &headers["content-security-policy"];
	assert!(
		policy.contains(&format!("frame-ancestors {DASHBOARD};")),
		"the gateway's policy, not the Pod's: {policy}"
	);
	assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
	socket.write_all(b"reload?").await.unwrap();
	let mut echo = [0_u8; 7];
	tokio::time::timeout(
		std::time::Duration::from_secs(10),
		socket.read_exact(&mut echo),
	)
	.await
	.expect("the tunnel carries bytes both ways")
	.unwrap();
	assert_eq!(&echo, b"reload?");
	let upgrade = heads
		.lock()
		.unwrap()
		.iter()
		.find(|head| head.starts_with("get /hmr"))
		.cloned()
		.unwrap();
	assert!(
		upgrade.contains("sec-websocket-key: dghlihnhbxbszsbub25jzq=="),
		"{upgrade}"
	);
	assert!(!upgrade.contains("cookie"), "{upgrade}");
	assert!(!upgrade.contains("viewer-secret"), "{upgrade}");

	// The open tunnel holds the preview's only slot.
	let mut other = tokio::net::TcpStream::connect(gateway.address)
		.await
		.unwrap();
	let (status, _, body) =
		super::preview_tests::on_connection(&mut other, &host, "/", Some(&cookie)).await;
	assert_eq!((status, body.as_str()), (503, "preview_connection_limit"));
	drop(socket);
	let freed = async {
		loop {
			let mut stream = tokio::net::TcpStream::connect(gateway.address)
				.await
				.unwrap();
			// A proxied body is streamed in chunks; the status is enough here.
			let (status, _, _) =
				super::preview_tests::on_connection(&mut stream, &host, "/", Some(&cookie)).await;
			if status == 200 {
				return;
			}
			tokio::time::sleep(std::time::Duration::from_millis(50)).await;
		}
	};
	tokio::time::timeout(std::time::Duration::from_secs(10), freed)
		.await
		.expect("closing the tunnel gives its slot back");
	gateway.stop().await;
	c.close().await;
}
