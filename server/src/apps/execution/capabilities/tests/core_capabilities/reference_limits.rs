use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

#[rstest::rstest]
#[tokio::test]
async fn a_reference_set_has_no_aggregate_cap_and_configuring_never_rewrites_versions(
	#[future]
	#[from(running_reference_fixture)]
	reference_fixture: (CoreFixture, CapabilityWorker),
) {
	// #1168 decision 5: no file count, size or text cap; the Tenant's storage
	// bounds the files. A profile that still names the old caps changes nothing.
	let (mut c, worker) = Box::pin(reference_fixture).await;
	let mut profile = (*c.f.store.capabilities.0).clone();
	profile.limits = serde_json::from_value(
		json!({"reference_files":1,"reference_text_bytes":50,"reference_bytes":1}),
	)
	.unwrap();
	c.f.store.capabilities = Runtime::new(profile).unwrap();
	c.app.context.set_singleton(c.f.clone());
	let stop = worker.stop.clone();
	let mut bindings = vec![];
	for index in 0..2 {
		let bytes = "東京".repeat(5).into_bytes();
		let digest = aidash_server::capabilities::objects::digest(&bytes);
		let (status, upload) = request(&c.app,&c.token,"POST","/api/references/uploads",json!({"idempotency_key":Uuid::new_v4(),"name":format!("fixture-{index}.txt"),"media_type":"text/plain","size":bytes.len(),"digest":digest})).await;
		assert_eq!(status, 200, "{upload}");
		let path = format!(
			"/api/references/{}",
			upload["reference_id"].as_str().unwrap()
		);
		assert_eq!(
			request(
				&c.app,
				&c.token,
				"POST",
				&format!("{path}/chunks"),
				json!({"offset":0,"data":STANDARD.encode(&bytes)})
			)
			.await
			.0,
			200
		);
		assert_eq!(
			request(
				&c.app,
				&c.token,
				"POST",
				&format!("{path}/commit"),
				Value::Null
			)
			.await
			.0,
			200
		);
		let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
		let ready = loop {
			let (_, ready) = request(&c.app, &c.token, "GET", &path, Value::Null).await;
			if ready["state"] == "ready" {
				break ready;
			}
			assert!(tokio::time::Instant::now() < deadline, "{ready}");
			tokio::time::sleep(std::time::Duration::from_millis(150)).await;
		};
		assert_eq!(ready["extraction_state"], "ready");
		assert!(ready["extraction"].is_null());
		bindings.push(json!({"reference_id":upload["reference_id"],"digest":digest,"path":format!("fixture-{index}.txt")}));
	}
	let before =
		c.f.registry
			.get(
				&aidash_domain::tenancy::TenantName::new("acme").unwrap(),
				"research",
				"1.1.0",
			)
			.await
			.unwrap();
	let source = register_reference_source(&c, "fixture-reference-set", &bindings).await;
	let input = json!({"idempotency_key":Uuid::new_v4(),"source_version":"1.1.0","new_version":"1.2.0","bindings":[source],"remove_default":[]});
	let path = "/api/agents/research/capabilities";
	let (status, saved) = request(&c.app, &c.token, "POST", path, input).await;
	assert_eq!(status, 200, "{saved}");
	assert_eq!(saved["entry"]["version"], "1.2.0");
	assert_eq!(
		saved["entry"]["config"]["bindings"][0]["target"]["id"],
		json!("fixture-reference-set")
	);
	assert_eq!(
		c.f.registry
			.get(
				&aidash_domain::tenancy::TenantName::new("acme").unwrap(),
				"research",
				"1.1.0"
			)
			.await
			.unwrap(),
		before
	);
	stop.send(true).unwrap();
	worker.await.unwrap().unwrap();
	c.close().await;
}

struct ExtractionCase {
	bytes: Vec<u8>,
	expected: &'static str,
}
#[rstest::fixture]
fn extraction_case(#[default("blank")] kind: &str) -> ExtractionCase {
	let (bytes, expected) = match kind {
		"blank" => (
			include_bytes!(concat!(
				env!("CARGO_MANIFEST_DIR"),
				"/src/apps/execution/tests/fixtures/reference-errors/blank.pdf"
			))
			.to_vec(),
			"non_extractable",
		),
		"encrypted" => (
			include_bytes!(concat!(
				env!("CARGO_MANIFEST_DIR"),
				"/src/apps/execution/tests/fixtures/reference-errors/encrypted.pdf"
			))
			.to_vec(),
			"encrypted",
		),
		// 201 blank pages: the old 200-page cap is gone, so every page is
		// extracted and named as having no text (#1168 decision 5).
		"pages" => (
			include_bytes!(concat!(
				env!("CARGO_MANIFEST_DIR"),
				"/src/apps/execution/tests/fixtures/reference-errors/201-blank-pages.pdf"
			))
			.to_vec(),
			"non_extractable",
		),
		"malformed" => (b"%PDF-1.7\nnot a PDF".to_vec(), "malformed"),
		"unsupported" => (vec![0, 255, 0, 128], "unsupported"),
		"text" => ("東京資料\n".repeat(10000).into_bytes(), "ready"),
		_ => unreachable!(),
	};
	ExtractionCase { bytes, expected }
}
#[rstest::rstest]
#[case("blank")]
#[case("encrypted")]
#[case("pages")]
#[case("malformed")]
#[case("unsupported")]
#[case("text")]
#[tokio::test]
async fn isolated_extraction_reports_its_state_without_losing_authorized_original(
	#[future] runtime_fixture: CoreFixture,
	#[case] kind: &str,
	#[with(kind)] extraction_case: ExtractionCase,
	#[from(worker_control)] control_1: WorkerControl,
) {
	let c = Box::pin(runtime_fixture).await;
	let ExtractionCase { bytes, expected } = extraction_case;
	let input = json!({"idempotency_key":Uuid::new_v4(),"name":"fixture.pdf","media_type":"application/pdf","size":bytes.len(),"digest":aidash_server::capabilities::objects::digest(&bytes)});
	let (status, upload) =
		request(&c.app, &c.token, "POST", "/api/references/uploads", input).await;
	assert_eq!(status, 200, "{upload}");
	let path = format!(
		"/api/references/{}",
		upload["reference_id"].as_str().unwrap()
	);
	let (status, uploaded) = request(
		&c.app,
		&c.token,
		"POST",
		&format!("{path}/chunks"),
		json!({"offset":0,"data":STANDARD.encode(&bytes)}),
	)
	.await;
	assert_eq!(status, 200, "{uploaded}");
	let (status, committed) = request(
		&c.app,
		&c.token,
		"POST",
		&format!("{path}/commit"),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{committed}");
	let WorkerControl { stop, receiver: rx } = control_1;
	// Act: start extraction after committing this case-specific uploaded PDF.
	let worker = tokio::spawn(aidash_server::capabilities::operations::run(
		c.f.store.clone(),
		rx,
	));
	let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
	let ready = loop {
		let (status, value) = request(&c.app, &c.token, "GET", &path, Value::Null).await;
		assert_eq!(status, 200, "{value}");
		if value["state"] == "ready" {
			break value;
		}
		assert!(tokio::time::Instant::now() < deadline, "{value}");
		tokio::time::sleep(std::time::Duration::from_millis(150)).await;
	};
	assert_eq!(ready["extraction_state"], expected, "{kind}: {ready}");
	if expected == "non_extractable" {
		// Every page is marked, so an Agent sees why it has nothing to read.
		let pages = ready["page_count"].as_u64().unwrap();
		assert_eq!(pages, if kind == "pages" { 201 } else { 1 }, "{ready}");
		assert_eq!(
			ready["pages_without_text"],
			json!((1..=pages).collect::<Vec<_>>()),
			"{ready}"
		);
		assert_eq!(ready["skipped_pages"], json!([]), "{ready}");
		assert!(!ready["extraction"].is_null());
	} else {
		assert!(ready["extraction"].is_null());
	}
	let (status, original) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("{path}/download"),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{original}");
	assert_eq!(
		STANDARD.decode(original["data"].as_str().unwrap()).unwrap(),
		bytes
	);
	// A whole book is accepted: no Reference file size cap (#1168 decision 5).
	let (status,book)=request(&c.app,&c.token,"POST","/api/references/uploads",json!({"idempotency_key":Uuid::new_v4(),"name":"book.pdf","media_type":"application/pdf","size":182u64<<20,"digest":"a".repeat(64)})).await;
	assert_eq!(status, 200, "{book}");
	stop.send(true).unwrap();
	worker.await.unwrap().unwrap();
	c.close().await;
}

#[rstest::fixture]
async fn running_reference_fixture(
	#[future] runtime_fixture: CoreFixture,
	worker_control: WorkerControl,
) -> (CoreFixture, CapabilityWorker) {
	let c = Box::pin(runtime_fixture).await;
	let worker = CapabilityWorker {
		stop: worker_control.stop,
		handle: tokio::spawn(aidash_server::capabilities::operations::run(
			c.f.store.clone(),
			worker_control.receiver,
		)),
	};
	(c, worker)
}

pub(super) async fn register_reference_source(
	c: &CoreFixture,
	id: &str,
	references: &[Value],
) -> Value {
	let source = json!({"id":id,"version":"1.0.0","kind":"source","name":{"en":id},"description":{"en":"Immutable reference set"},"schema":{},"config":{"schema_version":1,"source":{"adapter":"reference_attachments","references":references}}});
	let (status, result) = request(&c.app, &c.token, "POST", "/api/registry", source).await;
	assert_eq!(status, 200, "{result}");
	let (status, result) = request(
		&c.app,
		&c.token,
		"POST",
		"/api/authorization/acme/catalog",
		json!({"node":aidash_domain::nodes::NodeName::derived("acme"),"entry":{"id":id,"version":"1.0.0"},"expected_revision":0,"enabled":true}),
	)
	.await;
	assert_eq!(status, 200, "{result}");
	json!({"kind":"source","target":{"registry_deployment":c.f.config.deployment,"id":id,"version":"1.0.0"},"narrow":{}})
}
