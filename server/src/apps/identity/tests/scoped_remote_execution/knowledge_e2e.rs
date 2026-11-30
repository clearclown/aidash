use super::*;
use reinhardt_test::msw::{MockResponse, MockServiceWorker, rest};

pub(super) async fn provider(script: &ModelScript) -> MockServiceWorker {
	let worker = MockServiceWorker::new();
	worker.handle(rest::get("/v1/models/fixture/endpoints").respond(MockResponse::json(json!({
		"data":{"architecture":{"input_modalities":["text","image"]},"endpoints":[{"tag":"fixture/verified","context_length":128000}]}
	}))));
	worker.handle(
		rest::get("/v1/endpoints/zdr").respond(MockResponse::json(json!({
			"data":[{"model_id":"fixture","tag":"fixture/verified","safety_retention":false}]
		}))),
	);
	let calls = script.material_calls.clone();
	let round = AtomicUsize::new(0);
	worker.handle(rest::post("/v1/chat/completions").respond_with(move |request| {
		let body: Value = request.body_json().unwrap();
		if let Some(input) = reflection_input(&body) {
			let unit = &input["context"][0];
			let answer = json!({"step":"answer","reflection":{
				"text":"The report cites an admitted participant fact.",
				"evidence":[{"kind":"unit","bank":unit["bank"],"id":unit["id"],"revision":unit["revision"]}]
			}});
			return MockResponse::json(json!({
				"choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":answer.to_string()}}],
				"usage":{"prompt_tokens":5,"completion_tokens":3}
			}));
		}
		let round = round.fetch_add(1, Ordering::Relaxed) + 1;
		let (reason, message) = match calls.try_lock().unwrap().pop_front() {
			Some((name, arguments)) => (
				"tool_calls",
				json!({"role":"assistant","tool_calls":[{"id":format!("material-{round}"),"type":"function","function":{"name":name,"arguments":arguments.to_string()}}]}),
			),
			None => ("stop", json!({"role":"assistant","content":"Done."})),
		};
		MockResponse::json(json!({"choices":[{"index":0,"finish_reason":reason,"message":message}],"usage":{"prompt_tokens":1,"completion_tokens":1}}))
	}));
	worker.handle(rest::post("/v1/embeddings").respond_with(|request| {
		assert!(!request.headers.contains_key("authorization"));
		let body: Value = request.body_json().unwrap();
		MockResponse::json(json!({"model":body["model"],"data":[{"index":0,"embedding":[1.0,0.0,0.0]}],"usage":{"prompt_tokens":1,"total_tokens":1}}))
	}));
	worker.start().await;
	worker
}

fn reflection_input(model_request: &Value) -> Option<Value> {
	let input =
		serde_json::from_str::<Value>(model_request["messages"][1]["content"].as_str()?).ok()?;
	input["context"].is_array().then_some(input)
}

#[rstest::rstest]
#[tokio::test]
async fn e2e_knowledge_remote_memory_writes_only_the_home_participant_bank(
	#[future(awt)]
	#[with(true, false, false, true, (false, false, 32), false, false, false, true, false, true)]
	scoped_pair: Pair,
) {
	let p = scoped_pair;
	let native = p.native.as_ref().unwrap();
	let unit = Uuid::new_v4();
	let text = "Rhodium is the marker written by the remote researcher";
	let change = json!({
		"operation":"add","id":unit,
		"content":{"text":text,"kind":"world","learning":"fact","verification":"unverified","entities":[],"evidence":[],"links":[]}
	});
	p.model.material_calls.lock().await.extend([
		("memory_mutate".into(), json!({"changes":[change]})),
		(
			"memory_recall".into(),
			json!({"text":"Rhodium","time":null,"kinds":[],"max_tokens":8192}),
		),
		(
			"memory_reflect".into(),
			json!({"text":"Rhodium research","time":null,"kinds":[],"max_tokens":8192}),
		),
	]);

	let written = receiver_material::read_result(&p, 1).await;
	assert_eq!(written[0]["id"], json!(unit), "{written}");
	assert_eq!(written[0]["bank"], native["bank"], "{written}");
	let recalled = receiver_material::read_result(&p, 2).await;
	assert_eq!(recalled["result"], "recall", "{recalled}");
	assert_eq!(recalled["value"]["status"], "ready", "{recalled}");
	assert!(
		recalled["value"]["units"]
			.as_array()
			.unwrap()
			.iter()
			.any(|row| row["id"] == json!(unit) && row["content"]["text"] == text),
		"{recalled}"
	);
	let reflected = receiver_material::read_result(&p, 3).await;
	assert_eq!(reflected["result"], "reflection", "{reflected}");
	assert_eq!(
		reflected["value"]["text"], "The report cites an admitted participant fact.",
		"{reflected}"
	);
	let evidence = reflected["value"]["evidence"].as_array().unwrap();
	assert_eq!(evidence.len(), 1, "{reflected}");
	assert_eq!(evidence[0]["bank"], native["bank"], "{reflected}");

	let (status, refused) = common::peer_request(
		&p.aa,
		(&p.b, "acme"),
		&node_of(&p.a).parse().unwrap(),
		"",
		"/federation/v0.1/scoped/execution/commands",
		json!({"grant_id":p.grant,"admission_id":p.admission,"operation":"memory_mutate","data":{
			"run_id":p.admission,"key":"refuse-shared-delete",
			"changes":[{"operation":"delete","id":native["shared"],"expected_revision":1}]
		}}),
	)
	.await;
	assert_eq!(status, 403, "{refused}");

	let on_home: bool = sqlx::query_scalar("SELECT NOT deleted FROM memory_units WHERE id = $1")
		.bind(unit)
		.fetch_one(p.a.store.pool.fixture_driver())
		.await
		.unwrap();
	let shared: bool = sqlx::query_scalar("SELECT NOT deleted FROM memory_units WHERE id = $1")
		.bind(serde_json::from_value::<Uuid>(native["shared"].clone()).unwrap())
		.fetch_one(p.a.store.pool.fixture_driver())
		.await
		.unwrap();
	assert!(on_home && shared);
	let receiver: i64 = sqlx::query_scalar("SELECT count(*) FROM memory_units WHERE id = $1")
		.bind(unit)
		.fetch_one(p.b.store.pool.fixture_driver())
		.await
		.unwrap();
	assert_eq!(receiver, 0);
	let provider = p._msw_provider.as_ref().unwrap();
	let reflection = provider
		.all_calls()
		.iter()
		.filter_map(|call| {
			call.body_json::<Value>()
				.ok()
				.and_then(|body| reflection_input(&body))
		})
		.collect::<Vec<_>>();
	assert_eq!(reflection.len(), 1);
	let context = reflection[0]["context"].as_array().unwrap();
	assert!(!context.is_empty());
	assert!(context.iter().all(|row| row["bank"] == native["bank"]));
	assert!(provider.calls_to("/v1/embeddings").count() > 0);
	provider.verify();
	p.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn e2e_knowledge_remote_message_delivers_file_bytes_to_its_home_thread(
	#[future(awt)]
	#[with(false, false, false, false, (false, false, 32), false, false, false, true, true, true)]
	scoped_pair: Pair,
) {
	let p = scoped_pair;
	let thread =
		p.a.store
			.task(&TEST_FIXTURE, p.task)
			.await
			.unwrap()
			.thread_id;
	let mut tools = aidash_domain::federation::tool_lists::DEFAULT_TOOLS.to_vec();
	tools.extend(["attachment_copy", "thread_message:files"]);
	receiver_material::set_lists(&p.a, &p.b, &tools, 1).await;
	receiver_material::set_lists(&p.b, &p.a, &tools, 1).await;
	let home_reader = common::issued_credential(&p.a.store, "acme", "alice").await;
	let (status, mapping) = common::set_peer_mapping(&p.a, "acme", "alice", json!({
		"node":aidash_domain::nodes::NodeName::derived("acme"),"source_node":node_of(&p.b),
		"source_subject":"alice","credential_id":home_reader["credential"]["id"],"enabled":true,"expected_revision":0
	})).await;
	assert_eq!(status, 200, "{mapping}");

	let bytes = b"Data from the report";
	let auth = format!("Bearer {}", p.token);
	let original = common::http_response(
		&p.aa,
		"POST",
		&format!("/api/threads/{thread}/attachments?filename=input.txt&media_type=text%2Fplain&idempotency_key={}", Uuid::new_v4()),
		&[("authorization", &auth), ("content-type", "application/octet-stream")],
		bytes,
	).await;
	assert_eq!(original.status_code(), 200);
	let original = original.json_value().unwrap();
	let (status, posted) = request(&p.aa, &p.token, "POST", &format!("/api/threads/{thread}/channel-messages"), json!({
		"content":"Please attach the report","idempotency_key":Uuid::new_v4(),"attachment_ids":[original["id"]]
	})).await;
	assert_eq!(status, 200, "{posted}");

	// The Run uses the same tools as an Agent that reads and sends a report.
	let content = "Report returned to the Home";
	p.model
		.material_calls
		.lock()
		.await
		.extend([("thread_observe".into(), json!({}))]);
	let observed = receiver_material::read_result(&p, 1).await;
	assert!(
		observed
			.to_string()
			.contains(original["id"].as_str().unwrap()),
		"{observed}"
	);
	let (status, area) = common::get(
		&p.ba,
		&p.receiver_token,
		&format!("/api/executions/{}/working-area", p.admission),
	)
	.await;
	assert_eq!(status, 200, "{area}");
	p.model.material_calls.lock().await.extend([
		("attachment_copy".into(), json!({"id":original["id"],"path":"report.txt","expected_revision":area["revision"],"idempotency_key":Uuid::new_v4()})),
		("thread_message".into(), json!({"content":content,"files":["report.txt"]})),
	]);
	let copied = receiver_material::read_result(&p, 2).await;
	assert_eq!(copied["file"]["path"], "report.txt", "{copied}");
	let sent = receiver_material::read_result(&p, 3).await;
	assert_eq!(sent["sent"], true, "{sent}");

	let (status, history) = common::get(
		&p.aa,
		&p.token,
		&format!("/api/threads/{thread}/message-history"),
	)
	.await;
	assert_eq!(status, 200, "{history}");
	let messages: Vec<_> = history["messages"]
		.as_array()
		.unwrap()
		.iter()
		.filter(|item| item["message"]["content"] == content)
		.collect();
	assert_eq!(messages.len(), 1, "{history}");
	let files = messages[0]["attachments"].as_array().unwrap();
	assert_eq!(files.len(), 1, "{history}");
	assert_eq!(files[0]["filename"], "report.txt");
	assert_ne!(files[0]["id"], original["id"]);
	let download = common::http_response(
		&p.aa,
		"GET",
		&format!(
			"/api/threads/{thread}/attachments/{}",
			files[0]["id"].as_str().unwrap()
		),
		&[("authorization", &auth)],
		b"",
	)
	.await;
	assert_eq!(download.status_code(), 200);
	assert_eq!(download.body().as_ref(), bytes);

	let receiver: i64 =
		sqlx::query_scalar("SELECT count(*) FROM channel_attachments WHERE id = $1")
			.bind(serde_json::from_value::<Uuid>(files[0]["id"].clone()).unwrap())
			.fetch_one(p.b.store.pool.fixture_driver())
			.await
			.unwrap();
	assert_eq!(receiver, 0);
	p.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn e2e_knowledge_memory_history_keeps_audit_revisions_and_withholds_deleted_content(
	#[future(awt)]
	#[with(true, false, false, true, (false, false, 32), false, false, false, true, false, true)]
	scoped_pair: Pair,
) {
	let p = scoped_pair;
	let native = p.native.as_ref().unwrap();
	let thread =
		p.a.store
			.task(&TEST_FIXTURE, p.task)
			.await
			.unwrap()
			.thread_id;
	let base = format!("/api/threads/{thread}/memory");
	let unit = native["private"].clone();
	let operate = async |action: Value| {
		common::post(
			&p.aa, &p.token, &format!("{base}/operate"),
			json!({"operation_id":Uuid::new_v4(),"provider":native["provider"],"bank":native["bank"],"action":action}),
		).await
	};
	let mutate = async |operation_id: Uuid, change: Value| {
		common::post(
			&p.aa, &p.token, &format!("{base}/units/mutate"),
			json!({"operation_id":operation_id,"provider":native["provider"],"bank":native["bank"],"changes":[change]}),
		).await
	};
	let history = |revision, before| json!({"action":"history","id":unit,"expected_revision":revision,"before":before});
	let (status, initial) = operate(history(1, None::<i64>)).await;
	assert_eq!(status, 200, "{initial}");
	assert_eq!(initial["value"][0]["revision"], 1, "{initial}");
	let mut content = initial["value"][0]["content"].clone();
	assert!(
		content["text"]
			.as_str()
			.unwrap()
			.starts_with("Native private claim")
	);
	content["text"] = json!("Corrected research claim");
	let corrected = Uuid::new_v4();
	let correction =
		json!({"operation":"correct","id":unit,"expected_revision":1,"content":content});
	let (status, changed) = mutate(corrected, correction.clone()).await;
	assert_eq!(status, 200, "{changed}");
	let (status, repeated) = mutate(corrected, correction.clone()).await;
	assert_eq!(status, 200, "{repeated}");
	assert_eq!(repeated, changed);

	let (status, stale) = operate(history(1, None::<i64>)).await;
	assert_eq!(status, 409, "{stale}");
	assert!(
		stale
			.to_string()
			.contains("observed memory history revision changed"),
		"{stale}"
	);
	let (status, past) = operate(history(2, Some(2))).await;
	assert_eq!(status, 200, "{past}");
	let past = past["value"].as_array().unwrap();
	assert_eq!(past.len(), 1, "{past:?}");
	assert_eq!(past[0]["content"], initial["value"][0]["content"]);

	let (status, deleted) = mutate(
		Uuid::new_v4(),
		json!({"operation":"delete","id":unit,"expected_revision":2}),
	)
	.await;
	assert_eq!(status, 200, "{deleted}");
	let (status, obsolete) = mutate(corrected, correction).await;
	assert_eq!(status, 409, "{obsolete}");
	assert!(
		obsolete
			.to_string()
			.contains("its result has since changed"),
		"{obsolete}"
	);
	assert!(
		!obsolete.to_string().contains("Corrected research claim"),
		"{obsolete}"
	);
	let (status, audit) = operate(history(3, None::<i64>)).await;
	assert_eq!(status, 200, "{audit}");
	let revisions = audit["value"].as_array().unwrap();
	assert_eq!(
		revisions
			.iter()
			.map(|row| row["revision"].as_i64().unwrap())
			.collect::<Vec<_>>(),
		[3, 2, 1]
	);
	assert!(
		revisions.iter().all(|row| row["content"].is_null()),
		"{audit}"
	);

	let (status, inspected) = operate(json!({"action":"inspect","after":null})).await;
	assert_eq!(status, 200, "{inspected}");
	let items = inspected["value"]["items"].as_array().unwrap();
	let tombstone = items.iter().find(|item| item["id"] == unit).unwrap();
	assert_eq!(tombstone["revision"], 3);
	assert_eq!(tombstone["deleted"], true);
	assert_eq!(tombstone["disclosure_current"], false);
	assert!(
		inspected["value"]["purge_jobs"]
			.as_array()
			.unwrap()
			.iter()
			.any(|job| job["unit_id"] == unit && job["revision"] == 3),
		"{inspected}"
	);
	p.close().await;
}
