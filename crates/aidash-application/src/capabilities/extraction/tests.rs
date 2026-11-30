use super::*;
use sha2::Digest as _;
use std::sync::Mutex;

/// A Runner that stages the original, settles at once and serves one output
/// in parts of `part` bytes.
struct Runner {
	summary: Value,
	output: Option<(&'static str, Vec<u8>)>,
	part: usize,
	calls: Mutex<Vec<String>>,
	staged: Mutex<Vec<u8>>,
}

impl Runner {
	fn new(summary: Value, output: Option<(&'static str, Vec<u8>)>) -> Self {
		Self {
			summary,
			output,
			part: 3,
			calls: Mutex::default(),
			staged: Mutex::default(),
		}
	}
	fn calls(&self) -> Vec<String> {
		self.calls.lock().unwrap().clone()
	}
}

#[async_trait]
impl RunnerTransport for Runner {
	async fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
		self.calls.lock().unwrap().push(format!("{method} {path}"));
		if path == "/v1/operations" {
			let body = body.unwrap();
			assert_eq!(body["usage_tenant"], "acme");
			assert_eq!(body["files"][0]["path"], "original");
			return Ok(json!({"status":"awaiting_files"}));
		}
		if path.contains("/inputs/") {
			let data = STANDARD
				.decode(body.unwrap()["data"].as_str().unwrap())
				.unwrap();
			self.staged.lock().unwrap().extend(data);
			return Ok(json!({}));
		}
		if path.ends_with("/start") {
			return Ok(json!({"status":"running","termination_confirmed":false}));
		}
		if path.ends_with("/ack") {
			return Ok(json!({"acknowledged":true}));
		}
		if let Some(query) = path.split_once("?offset=") {
			let (_, bytes) = self.output.as_ref().unwrap();
			let offset: usize = query.1.parse().unwrap();
			let end = (offset + self.part).min(bytes.len());
			return Ok(json!({"data":STANDARD.encode(&bytes[offset..end])}));
		}
		let stdout = STANDARD.encode(self.summary.to_string());
		let files = self.output.as_ref().map_or(json!([]), |(name, bytes)| {
			let digest = format!("{:x}", sha2::Sha256::digest(bytes));
			json!([{"path":name,"size":bytes.len(),"object_id":digest,"digest":digest}])
		});
		Ok(
			json!({"status":"completed","termination_confirmed":true,"stdout":stdout,"truncated":false,"files":files}),
		)
	}
}

struct Bytes(Vec<u8>);

#[async_trait]
impl OriginalSource for Bytes {
	async fn read_part(&mut self, offset: u64) -> Result<Vec<u8>> {
		let offset = offset as usize;
		Ok(self.0[offset..(offset + 4).min(self.0.len())].to_vec())
	}
}

fn original(bytes: &[u8]) -> Original {
	Original {
		size: bytes.len() as u64,
		digest: format!("{:x}", sha2::Sha256::digest(bytes)),
	}
}

#[tokio::test(start_paused = true)]
async fn a_one_shot_extraction_stages_in_parts_fetches_its_text_in_parts_and_acknowledges() {
	// Arrange
	let text = "[Page 1]\nfirst\n\x0c[Page 2: no text]\n\n"
		.as_bytes()
		.to_vec();
	let runner = Runner::new(
		json!({"state":"ready","output":"extracted.txt","bytes":text.len(),"page_count":2,
			"pages_without_text":[2],"skipped_pages":[]}),
		Some(("extracted.txt", text.clone())),
	);
	let document = b"%PDF-1.7 a small original".to_vec();
	let shot = OneShot {
		transport: &runner,
		tenant: "acme",
		maximum_seconds: 600,
	};
	let mut sink = Collected::default();

	// Act
	let extracted = extract_once(
		&shot,
		&mut Bytes(document.clone()),
		&original(&document),
		&mut sink,
	)
	.await
	.unwrap();

	// Assert
	assert!(extracted.text);
	assert_eq!(extracted.summary.pages_without_text, vec![2]);
	assert_eq!(sink.bytes, text);
	assert_eq!(*runner.staged.lock().unwrap(), document);
	let calls = runner.calls();
	assert!(calls.iter().filter(|call| call.contains("/files/")).count() > 1);
	assert!(calls.last().unwrap().ends_with("/ack"));
}

#[tokio::test(start_paused = true)]
async fn a_page_outside_the_document_is_refused_by_name_and_still_acknowledged() {
	let runner = Runner::new(json!({"state":"page_out_of_range","page_count":4}), None);
	let document = b"%PDF-1.7".to_vec();
	let shot = OneShot {
		transport: &runner,
		tenant: "acme",
		maximum_seconds: 600,
	};
	let error = render_once(
		&shot,
		&mut Bytes(document.clone()),
		&original(&document),
		9,
		&mut Collected::default(),
	)
	.await
	.unwrap_err();
	assert!(
		matches!(&error, Error::Invalid(message) if message == "PAGE_OUT_OF_RANGE: the document has 4 pages"),
		"{error:?}"
	);
	assert!(runner.calls().last().unwrap().ends_with("/ack"));
}

#[tokio::test(start_paused = true)]
async fn a_page_image_is_fetched_whole_and_checked_against_its_digest() {
	let png = b"\x89PNG\r\n\x1a\nimage bytes".to_vec();
	let runner = Runner::new(
		json!({"state":"ready","output":"page.png","bytes":png.len(),"page_count":4}),
		Some(("page.png", png.clone())),
	);
	let document = b"%PDF-1.7".to_vec();
	let shot = OneShot {
		transport: &runner,
		tenant: "acme",
		maximum_seconds: 600,
	};
	let mut sink = Collected::default();
	let summary = render_once(
		&shot,
		&mut Bytes(document.clone()),
		&original(&document),
		2,
		&mut sink,
	)
	.await
	.unwrap();
	assert_eq!(summary.page_count, Some(4));
	assert_eq!(sink.bytes, png);
	assert_eq!(
		sink.digest.unwrap(),
		format!("{:x}", sha2::Sha256::digest(&png))
	);
}

#[tokio::test]
async fn a_changed_output_is_refused() {
	let mut sink = Collected::default();
	sink.begin(3).await.unwrap();
	sink.write(b"abc").await.unwrap();
	assert!(matches!(
		sink.finish(&"0".repeat(64)).await,
		Err(Error::Conflict(message)) if message == "EXTRACTION_OUTPUT_CHANGED"
	));
}
