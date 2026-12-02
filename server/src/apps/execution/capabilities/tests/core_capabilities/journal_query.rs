//! Builtin-to-Runner/1 integration with a recording protocol peer.
use super::*;
use aidash_application::ports::execution::ExecutionStore as _;
use aidash_domain::context::ContextEvent;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::sync::{
	Mutex,
	atomic::{AtomicBool, Ordering},
};

#[rstest::rstest]
#[tokio::test]
async fn builtin_sends_the_current_journal_to_the_same_run_session(
	#[future] capability_fixture: CoreFixture,
) {
	let mut c = capability_fixture.await;
	let (status, body) = request(
		&c.app,
		&c.token,
		"POST",
		&format!("/api/tasks/{}/delegate", c.task),
		json!({"node_id":c.f.config.deployment,"agent":{"id":"research","version":"1.1.0"}}),
	)
	.await;
	assert_eq!(status, 200, "{body}");
	let worker = Uuid::new_v4();
	let mut run = c.f.store.lease_run(worker, 300).await.unwrap().unwrap();
	let executor = c.f.store.for_run(TEST_FIXTURE);
	let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
	let records = calls.clone();
	let change_during_cell = Arc::new(AtomicBool::new(false));
	let interrupt_ack = Arc::new(AtomicBool::new(false));
	let stop_unconfirmed = Arc::new(AtomicBool::new(false));
	let change = change_during_cell.clone();
	let interrupt = interrupt_ack.clone();
	let stuck = stop_unconfirmed.clone();
	let cell_uncertain = Arc::new(AtomicBool::new(false));
	let uncertain = cell_uncertain.clone();
	let driver = c.f.store.pool.fixture_driver().clone();
	let run_id = run.id;
	let profile = (*c.f.store.capabilities.0).clone();
	let health = json!({"protocol":"aidash-runner/1","verified":true,"python_verified":true,
		"image":"fixture@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
		"runtime_class":"fixture","instance":"runner-one","probe":{"resources":{
		"cpu":profile.cpu,"memory_bytes":profile.memory_bytes,"swap_bytes":0,"processes":profile.processes,
		"working_bytes":profile.working_bytes,"temporary_bytes":profile.temporary_bytes}}});
	let router = reinhardt::ServerRouter::new().handler("/{*rest}", upstream_fixtures::any_handler(move |request: reinhardt::Request| {
		assert_eq!(request.headers.get("authorization").unwrap(), "Bearer aidash-command-cleanup-fixture");
		let path = request.uri.path().to_owned();
		let body = request.json::<Value>().unwrap_or(Value::Null);
		let mut calls = records.lock().unwrap();
		calls.push(json!({"path":path,"body":body}));
		let response = if path == "/v1/health" { health.clone() }
		else if path == "/v1/operations" { json!({"status":"awaiting_files"}) }
		else if path.contains("/inputs/") { json!({"received":true}) }
		else if path.ends_with("/start") && uncertain.load(Ordering::SeqCst) {
			json!({"status":"uncertain"})
		} else if path.ends_with("/start") && stuck.load(Ordering::SeqCst) {
			json!({"status":"cancelling"})
		} else if path.ends_with("/start") {
			let uploaded = calls.iter().rev().find(|call| call["path"].as_str().is_some_and(|path| path.contains("/inputs/"))).unwrap();
			let bytes = STANDARD.decode(uploaded["body"]["data"].as_str().unwrap()).unwrap();
			let latest = std::str::from_utf8(&bytes).unwrap().lines().last().unwrap_or("");
			json!({"status":"completed","writer_frozen":true,"stdout":STANDARD.encode(latest),"truncated":false})
		} else if path.ends_with("/cancel") {
			if stuck.load(Ordering::SeqCst) {
				json!({"status":"cancelling","termination_confirmed":false})
			} else {
				json!({"status":"cancelled","termination_confirmed":true,"output_digest":"stopped-cell"})
			}
		} else if path.starts_with("/v1/sessions/") && !path.ends_with("/stop") { json!({"live":true}) }
		else if path.ends_with("/stop") { json!({"termination_confirmed":true}) }
		else if path.ends_with("/ack") { json!({"acknowledged":!interrupt.swap(false, Ordering::SeqCst)}) }
		else if path.starts_with("/v1/operations/") { json!({"status":"cancelling"}) }
		else { panic!("unexpected runner request: {path}") };
		let change = path.ends_with("/start") && change.swap(false, Ordering::SeqCst);
		let driver = driver.clone();
		async move {
			if response["status"] == "cancelling" && !path.ends_with("/start") && !path.ends_with("/cancel") {
				// Step through the polling budget in increments below the HTTP timeout.
				tokio::time::pause();
				tokio::time::advance(std::time::Duration::from_secs(5)).await;
				tokio::time::resume();
			}
			if change {
				let event = serde_json::to_value(ContextEvent::ModelMediaObservation {
					text: "changed during cell".into(), through_seq: None, truncated: false,
				}).unwrap();
				sqlx::query("UPDATE run_context_events SET event=$1, digest=$2 WHERE run_id=$3 AND seq=(SELECT max(seq) FROM run_context_events WHERE run_id=$3)")
					.bind(&event)
					.bind(aidash_domain::registry::rules::digest(&event))
					.bind(run_id)
					.execute(&driver)
					.await
					.unwrap();
			}
			reinhardt::Response::ok().with_json(&response).unwrap()
		}
	}));
	let runner = upstream_fixtures::upstream(Arc::new(router)).await;
	let mut profile = profile;
	profile.operation_seconds = 1;
	profile.maximum_seconds = 1;
	profile.admission = true;
	profile.runner = Some(
		serde_json::from_value(
			json!({"endpoint":runner.url,"token_env":"AIDASH_COMMAND_CLEANUP_TEST_TOKEN",
		"image":"fixture@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
		"runtime_class":"fixture","namespace":"fixture"}),
		)
		.unwrap(),
	);
	c.f.store.capabilities = Runtime::new(profile).unwrap();
	let tool = aidash_server::tool::builtins()
		.remove("journal_query")
		.unwrap();
	for (index, text) in ["first journal entry", "second journal entry"]
		.into_iter()
		.enumerate()
	{
		run.context.push(ContextEvent::ModelMediaObservation {
			text: text.into(),
			through_seq: None,
			truncated: false,
		});
		executor.journal_context(&run, worker).await.unwrap();
		let key = format!("journal-cell-{index}");
		let input = json!({"code":"journal()"});
		c.f.store
			.invocation_start(
				&TEST_FIXTURE,
				&run,
				worker,
				&key,
				"journal_query",
				&input,
				true,
			)
			.await
			.unwrap();
		let context = aidash_server::tool::ToolContext {
			home: aidash_server::federation::Home::new(c.f.clone(), run.clone()),
			store: c.f.store.clone(),
			run: run.clone(),
			scope: TEST_FIXTURE,
		};
		let output = tool.invoke(&context, input, &key).await.unwrap();
		assert!(
			output["stdout"].as_str().unwrap().contains(text),
			"{output}"
		);
		c.f.store
			.invocation_finish(&TEST_FIXTURE, &run, worker, &key, &output)
			.await
			.unwrap();
	}
	// A withdrawal in the exported Journal ends the old heap before another
	// cell can run, then a subsequent invocation receives a fresh session.
	run.context.push(ContextEvent::tool(
		aidash_domain::provider::ToolCall {
			id: "call-withdrawn".into(),
			name: "research_fetch".into(),
			arguments: json!({}),
		},
		ContextEvent::revoked_result("call-withdrawn"),
	));
	executor.journal_context(&run, worker).await.unwrap();
	let context = aidash_server::tool::ToolContext {
		home: aidash_server::federation::Home::new(c.f.clone(), run.clone()),
		store: c.f.store.clone(),
		run: run.clone(),
		scope: TEST_FIXTURE,
	};
	let input = json!({"code":"journal()"});
	c.f.store
		.invocation_start(
			&TEST_FIXTURE,
			&run,
			worker,
			"journal-reset",
			"journal_query",
			&input,
			true,
		)
		.await
		.unwrap();
	let reset = tool
		.invoke(&context, input.clone(), "journal-reset")
		.await
		.unwrap();
	assert_eq!(reset["error"]["code"], "SESSION_RESET");
	c.f.store
		.invocation_finish(&TEST_FIXTURE, &run, worker, "journal-reset", &reset)
		.await
		.unwrap();
	c.f.store
		.invocation_start(
			&TEST_FIXTURE,
			&run,
			worker,
			"journal-fresh",
			"journal_query",
			&input,
			true,
		)
		.await
		.unwrap();
	let fresh = tool.invoke(&context, input, "journal-fresh").await.unwrap();
	assert!(fresh["stdout"].as_str().unwrap().contains("call-withdrawn"));
	c.f.store
		.invocation_finish(&TEST_FIXTURE, &run, worker, "journal-fresh", &fresh)
		.await
		.unwrap();
	let requests = calls.lock().unwrap().clone();
	let sessions: Vec<_> = requests
		.iter()
		.filter(|call| call["path"] == "/v1/operations")
		.map(|call| call["body"]["session_id"].clone())
		.collect();
	for request in requests
		.iter()
		.filter(|call| call["path"] == "/v1/operations")
	{
		assert_eq!(request["body"]["kind"], "journal");
		assert_eq!(request["body"]["runner_instance"], "runner-one");
		assert_eq!(request["body"]["files"][0]["scope"], "journal");
		assert!(request["body"].get("egress").is_none());
	}
	assert_eq!(sessions.len(), 3);
	assert_eq!(sessions[0], sessions[1]);
	assert_ne!(sessions[1], sessions[2]);
	assert!(requests.iter().any(|call| {
		call["path"]
			.as_str()
			.is_some_and(|path| path.ends_with("/stop"))
	}));
	assert!(
		requests
			.iter()
			.filter(|call| call["path"]
				.as_str()
				.is_some_and(|path| path.ends_with("/stop")))
			.all(|call| call["body"]["instance"] == "runner-one")
	);
	assert_eq!(
		requests
			.iter()
			.filter(|call| call["path"]
				.as_str()
				.is_some_and(|path| path.ends_with("/ack")))
			.count(),
		3
	);
	// Change the generation after the cell runs, then lose the first receipt.
	// Restoring exactly the old Journal makes the old authority fingerprint
	// match again, so only the durable discard can force a fresh session.
	let driver = c.f.store.pool.fixture_driver();
	let (seq, event, digest): (i64, Value, String) = sqlx::query_as(
		"SELECT seq, event, digest FROM run_context_events WHERE run_id=$1 ORDER BY seq DESC LIMIT 1",
	)
	.bind(run.id)
	.fetch_one(driver)
	.await
	.unwrap();
	let input = json!({"code":"journal()"});
	let key = "journal-withdrawn-during-cell";
	c.f.store
		.invocation_start(
			&TEST_FIXTURE,
			&run,
			worker,
			key,
			"journal_query",
			&input,
			true,
		)
		.await
		.unwrap();
	change_during_cell.store(true, Ordering::SeqCst);
	interrupt_ack.store(true, Ordering::SeqCst);
	let error = tool.invoke(&context, input.clone(), key).await.unwrap_err();
	assert!(
		error.to_string().contains("JOURNAL_RECEIPT_UNCONFIRMED"),
		"{error}"
	);
	sqlx::query("UPDATE run_context_events SET event=$1, digest=$2 WHERE run_id=$3 AND seq=$4")
		.bind(event)
		.bind(digest)
		.bind(run.id)
		.bind(seq)
		.execute(driver)
		.await
		.unwrap();
	let recovered = tool.invoke(&context, input.clone(), key).await.unwrap();
	assert_eq!(recovered["error"]["code"], "SESSION_RESET");
	assert_ne!(recovered["session_id"], sessions[2]);
	let fresh = tool.invoke(&context, input, key).await.unwrap();
	assert!(fresh["stdout"].as_str().unwrap().contains("call-withdrawn"));
	c.f.store
		.invocation_finish(&TEST_FIXTURE, &run, worker, key, &fresh)
		.await
		.unwrap();
	let requests = calls.lock().unwrap().clone();
	let submitted: Vec<_> = requests
		.iter()
		.filter(|call| call["path"] == "/v1/operations")
		.collect();
	assert_eq!(submitted.len(), 5);
	let discarded = &submitted[3]["body"];
	let ack = format!(
		"/v1/operations/{}/ack",
		discarded["operation_id"].as_str().unwrap()
	);
	assert_eq!(
		requests.iter().filter(|call| call["path"] == ack).count(),
		2
	);
	assert_ne!(
		discarded["operation_id"],
		submitted[4]["body"]["operation_id"]
	);
	assert_eq!(submitted[4]["body"]["session_id"], recovered["session_id"]);

	let input = json!({"code":"journal()"});
	let key = "journal-stop-unconfirmed";
	c.f.store
		.invocation_start(
			&TEST_FIXTURE,
			&run,
			worker,
			key,
			"journal_query",
			&input,
			true,
		)
		.await
		.unwrap();
	stop_unconfirmed.store(true, Ordering::SeqCst);
	let output = tool.invoke(&context, input.clone(), key).await.unwrap();
	assert_eq!(output["error"]["code"], "JOURNAL_OPERATION_PENDING");
	assert_eq!(output["error"]["retryable"], false);
	// A worker can lose its lease before committing the tool result.
	let replay = tool.invoke(&context, input.clone(), key).await.unwrap();
	assert_eq!(replay, output);
	c.f.store
		.invocation_finish(&TEST_FIXTURE, &run, worker, key, &output)
		.await
		.unwrap();
	let finished =
		c.f.store
			.invocation_start(
				&TEST_FIXTURE,
				&run,
				worker,
				key,
				"journal_query",
				&input,
				true,
			)
			.await
			.unwrap();
	assert_eq!(finished.status, "COMPLETED");
	assert_eq!(finished.result, Some(output));

	let key = "journal-during-stop";
	let busy = tool.invoke(&context, input.clone(), key).await.unwrap();
	assert_eq!(busy["error"]["code"], "JOURNAL_TERMINATION_UNCONFIRMED");
	let (operation_id, session_id, digest) = {
		let calls = calls.lock().unwrap();
		let submissions: Vec<_> = calls
			.iter()
			.filter(|call| call["path"] == "/v1/operations")
			.collect();
		assert_eq!(
			submissions.len(),
			6,
			"the stuck kernel must not accept another cell"
		);
		let request = &submissions[5]["body"];
		(
			request["operation_id"].as_str().unwrap().to_owned(),
			request["session_id"].as_str().unwrap().to_owned(),
			request["digest"].clone(),
		)
	};
	let cancel = format!("/v1/operations/{operation_id}/cancel");
	let session_stop = format!("/v1/sessions/{session_id}/stop");
	let ack = format!("/v1/operations/{operation_id}/ack");
	let (stop, stopping) = tokio::sync::watch::channel(false);
	let cleanup = tokio::spawn(aidash_server::capabilities::reclamation::run(
		c.f.store.clone(),
		stopping,
	));
	let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
	loop {
		let requests = calls.lock().unwrap().clone();
		assert!(
			!requests
				.iter()
				.any(|call| call["path"] == ack || call["path"] == session_stop)
		);
		if let Some(request) = requests.iter().find(|call| call["path"] == cancel) {
			assert_eq!(
				request["body"],
				json!({"digest":digest,"instance":"runner-one"})
			);
			break;
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"the active Run's kernel was not cancelled"
		);
		tokio::time::sleep(std::time::Duration::from_millis(50)).await;
	}
	stop_unconfirmed.store(false, Ordering::SeqCst);
	let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
	while !calls.lock().unwrap().iter().any(|call| call["path"] == ack) {
		assert!(
			tokio::time::Instant::now() < deadline,
			"termination was not acknowledged"
		);
		tokio::time::sleep(std::time::Duration::from_millis(50)).await;
	}
	let reset = tool
		.invoke(&context, input.clone(), "journal-after-stop")
		.await
		.unwrap();
	assert_eq!(reset["error"]["code"], "SESSION_RESET");
	assert_ne!(reset["session_id"], session_id);
	// A completed cell leaves its receipt pending until the worker commits the
	// invocation; commit it as the worker does, so the next call may proceed.
	let key = "journal-after-reset";
	c.f.store
		.invocation_start(
			&TEST_FIXTURE,
			&run,
			worker,
			key,
			"journal_query",
			&input,
			true,
		)
		.await
		.unwrap();
	let resumed = tool.invoke(&context, input.clone(), key).await.unwrap();
	assert!(
		resumed["stdout"]
			.as_str()
			.unwrap()
			.contains("call-withdrawn")
	);
	c.f.store
		.invocation_finish(&TEST_FIXTURE, &run, worker, key, &resumed)
		.await
		.unwrap();
	let requests = calls.lock().unwrap().clone();
	let ack_index = requests
		.iter()
		.position(|call| call["path"] == ack)
		.unwrap();
	assert!(
		requests[..ack_index]
			.iter()
			.any(|call| call["path"] == session_stop)
	);
	assert_eq!(
		requests[ack_index]["body"],
		json!({"digest":digest,"output_digest":"stopped-cell"})
	);

	// An uncertain cell whose stop the Runner does not confirm is a call
	// error too; reclamation finishes the stop while the Run continues.
	cell_uncertain.store(true, Ordering::SeqCst);
	stop_unconfirmed.store(true, Ordering::SeqCst);
	let key = "journal-uncertain";
	let output = tool.invoke(&context, input.clone(), key).await.unwrap();
	assert_eq!(output["error"]["code"], "JOURNAL_TERMINATION_UNCONFIRMED");
	assert_eq!(output["error"]["retryable"], false);
	let replay = tool.invoke(&context, input.clone(), key).await.unwrap();
	assert_eq!(replay, output);
	let (operation_id, digest) = {
		let calls = calls.lock().unwrap();
		let request = &calls
			.iter()
			.rev()
			.find(|call| call["path"] == "/v1/operations")
			.unwrap()["body"];
		(
			request["operation_id"].as_str().unwrap().to_owned(),
			request["digest"].clone(),
		)
	};
	let ack = format!("/v1/operations/{operation_id}/ack");
	cell_uncertain.store(false, Ordering::SeqCst);
	stop_unconfirmed.store(false, Ordering::SeqCst);
	let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
	while !calls.lock().unwrap().iter().any(|call| call["path"] == ack) {
		assert!(
			tokio::time::Instant::now() < deadline,
			"the uncertain cell's termination was not acknowledged"
		);
		tokio::time::sleep(std::time::Duration::from_millis(50)).await;
	}
	assert_eq!(
		calls
			.lock()
			.unwrap()
			.iter()
			.find(|call| call["path"] == ack)
			.unwrap()["body"],
		json!({"digest":digest,"output_digest":"stopped-cell"})
	);
	let reset = tool
		.invoke(&context, input, "journal-after-uncertain")
		.await
		.unwrap();
	assert_eq!(reset["error"]["code"], "SESSION_RESET");

	use reinhardt::query::{
		Alias, Expr, ExprTrait as _, PostgresQueryBuilder, Query, QueryStatementBuilder as _,
	};
	sqlx::query(
		&Query::update()
			.table(Alias::new("task_executions"))
			.value(Alias::new("phase"), "COMPLETED")
			.and_where(Expr::col("id").eq(Expr::value(run.id)))
			.to_string(PostgresQueryBuilder),
	)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
	loop {
		let count: i64 = sqlx::query_scalar(
			&Query::select()
				.expr(reinhardt::query::Func::count(Expr::asterisk().into()))
				.from(Alias::new("core_records"))
				.and_where(Expr::col("kind").eq("journal_session"))
				.to_string(PostgresQueryBuilder),
		)
		.fetch_one(c.f.store.pool.fixture_driver())
		.await
		.unwrap();
		if count == 0 {
			break;
		}
		assert!(
			tokio::time::Instant::now() < deadline,
			"terminal Run's kernel was not reclaimed"
		);
		tokio::time::sleep(std::time::Duration::from_millis(50)).await;
	}
	stop.send(true).unwrap();
	cleanup.await.unwrap().unwrap();
	assert!(
		calls
			.lock()
			.unwrap()
			.iter()
			.filter(|call| call["path"]
				.as_str()
				.is_some_and(|path| path.ends_with("/stop")))
			.count() >= 2
	);
	c.close().await;
	drop(runner);
}
