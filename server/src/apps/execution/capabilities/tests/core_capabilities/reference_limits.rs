use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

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
		"pages" => (
			include_bytes!(concat!(
				env!("CARGO_MANIFEST_DIR"),
				"/src/apps/execution/tests/fixtures/reference-errors/too-many-pages.pdf"
			))
			.to_vec(),
			"page_limit",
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
async fn isolated_extraction_reports_limits_without_losing_authorized_original(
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
		assert_eq!(ready["pages_without_text"], json!([1]), "{ready}");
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
	let (status,oversized)=request(&c.app,&c.token,"POST","/api/references/uploads",json!({"idempotency_key":Uuid::new_v4(),"name":"too-big.pdf","media_type":"application/pdf","size":(10<<20)+1,"digest":"a".repeat(64)})).await;
	assert_eq!(status, 400, "{oversized}");
	assert_eq!(oversized["error"]["code"], "REFERENCE_UPLOAD_LIMIT");
	stop.send(true).unwrap();
	worker.await.unwrap().unwrap();
	c.close().await;
}
