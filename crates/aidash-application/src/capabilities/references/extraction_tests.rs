//! A Reference file's extraction step by step against a fake Runner (#1168).
use super::*;
use crate::ports::capabilities::references::Limits;
use aidash_domain::capabilities::extraction::Summary;
use async_trait::async_trait;
use sha2::Digest as _;
use std::sync::{Arc, Mutex};

const TEXT: &[u8] = b"[Page 1]\nfirst\n\x0c[Page 2: skipped after 30 s]\n\n";
const ORIGINAL: &[u8] = b"%PDF-1.7 a two page book";

#[derive(Clone, Copy, PartialEq)]
enum Runner {
	Completes,
	TruncatesSummary,
	RefusesQuota,
}

struct State {
	record: Record,
	runner: Runner,
	dispatched: Option<Value>,
	staged: Vec<u8>,
	object: Option<(String, u64, Vec<u8>)>,
}

#[derive(Clone)]
struct Shared(Arc<Mutex<State>>);

fn digest(bytes: &[u8]) -> String {
	format!("{:x}", sha2::Sha256::digest(bytes))
}

fn shared(runner: Runner) -> Shared {
	let original = FileEntry {
		file_id: Uuid::from_u128(11),
		path: "book.pdf".into(),
		digest: digest(ORIGINAL),
		size: ORIGINAL.len() as u64,
		media_type: "application/pdf".into(),
		scope: FileScope::References,
		provenance: json!({}),
	};
	Shared(Arc::new(Mutex::new(State {
		record: Record {
			id: Uuid::from_u128(7),
			tenant: "acme".into(),
			owner: "alice".into(),
			area_id: None,
			kind: "reference".into(),
			state: "extracting".into(),
			revision: 1,
			data: json!({"input":{"idempotency_key":Uuid::from_u128(1),"name":"book.pdf",
				"media_type":"application/pdf","size":ORIGINAL.len(),"digest":digest(ORIGINAL)},
				"original":original,"operation_id":Uuid::from_u128(9),"uploaded_bytes":ORIGINAL.len()}),
			expires_at: None,
		},
		runner,
		dispatched: None,
		staged: Vec::new(),
		object: None,
	})))
}

#[async_trait]
impl ReferenceRepository for Shared {
	async fn snapshot(&self, _: Uuid) -> Result<Record> {
		Ok(self.0.lock().unwrap().record.clone())
	}
	async fn begin(&self, _: &Record) -> Result<Box<dyn ReferenceScope + '_>> {
		Ok(Box::new(self.clone()))
	}
	async fn active(&self, _: Uuid) -> Result<Vec<Uuid>> {
		Ok(vec![])
	}
	async fn receipts(&self, _: Uuid) -> Result<Vec<(Uuid, Value)>> {
		Ok(vec![])
	}
	async fn acknowledge(&self, _: Uuid) -> Result<()> {
		Ok(())
	}
	async fn request(&self, _: &str, _: &str, _: Option<Value>) -> Result<Value> {
		unreachable!("the scope asks the Runner")
	}
}

#[async_trait]
impl ReferenceScope for Shared {
	fn principal(&self) -> &str {
		"alice"
	}
	fn identity(&self) -> Value {
		json!({"tenant":"acme","subject":"alice"})
	}
	fn limits(&self) -> Result<Limits> {
		Ok(Limits {
			admission: true,
			staging_seconds: 86400,
			runner_image: Some("runner@sha256:image".into()),
		})
	}
	async fn load(&mut self, _: Uuid) -> Result<Record> {
		Ok(self.0.lock().unwrap().record.clone())
	}
	async fn load_many(&mut self, _: &[Uuid]) -> Result<Vec<Record>> {
		Ok(vec![self.0.lock().unwrap().record.clone()])
	}
	async fn find_existing(&mut self, _: &str) -> Result<Option<Record>> {
		unreachable!()
	}
	async fn require(&mut self, _: Uuid, _: &str, _: &str) -> Result<()> {
		Ok(())
	}
	async fn require_upload(&mut self) -> Result<()> {
		unreachable!()
	}
	async fn cached(&mut self, _: Uuid, _: &str) -> Result<Option<Value>> {
		unreachable!()
	}
	async fn cache(&mut self, _: Uuid, _: &str, _: &Value) -> Result<()> {
		unreachable!()
	}
	async fn insert(
		&mut self,
		_: Uuid,
		_: &str,
		_: Value,
		_: Option<chrono::DateTime<Utc>>,
	) -> Result<Record> {
		unreachable!()
	}
	async fn update(&mut self, record: &mut Record) -> Result<()> {
		record.revision += 1;
		self.0.lock().unwrap().record = record.clone();
		Ok(())
	}
	async fn put(&mut self, _: &str, _: &[u8]) -> Result<(Uuid, String)> {
		unreachable!("the text is written in parts")
	}
	async fn read(&mut self, _: &FileEntry) -> Result<Vec<u8>> {
		unreachable!("the original is read in parts")
	}
	async fn read_chunk(&mut self, _: &FileEntry, offset: u64) -> Result<Vec<u8>> {
		let offset = offset as usize;
		Ok(ORIGINAL[offset..(offset + 8).min(ORIGINAL.len())].to_vec())
	}
	async fn begin_object(&mut self, kind: &str, size: u64) -> Result<()> {
		self.0.lock().unwrap().object = Some((kind.into(), size, Vec::new()));
		Ok(())
	}
	async fn write_original(&mut self, bytes: &[u8]) -> Result<()> {
		let mut state = self.0.lock().unwrap();
		state.object.as_mut().unwrap().2.extend_from_slice(bytes);
		Ok(())
	}
	async fn finish_original(&mut self, expected: &str) -> Result<(Uuid, String)> {
		let state = self.0.lock().unwrap();
		let (_, size, bytes) = state.object.as_ref().unwrap();
		assert_eq!(*size, bytes.len() as u64);
		assert_eq!(digest(bytes), expected);
		Ok((Uuid::from_u128(12), expected.to_owned()))
	}
	async fn verified_health(&mut self) -> Result<Value> {
		Ok(
			json!({"verified":true,"image":"runner@sha256:image","instance":"one","maximum_seconds":600}),
		)
	}
	async fn request(&mut self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
		let mut state = self.0.lock().unwrap();
		match (method, path) {
			("POST", "/v1/operations") => {
				if state.runner == Runner::RefusesQuota {
					return Err(Error::External("runner 413: \"working quota\"".into()));
				}
				state.dispatched = body;
				Ok(json!({"status":"awaiting_files"}))
			}
			("POST", path) if path.contains("/inputs/") => {
				let data = STANDARD
					.decode(body.unwrap()["data"].as_str().unwrap())
					.unwrap();
				state.staged.extend(data);
				Ok(json!({}))
			}
			("POST", path) if path.ends_with("/start") => Ok(json!({"status":"running"})),
			("GET", path) if path.contains("/files/") => {
				let offset: usize = path.rsplit_once("offset=").unwrap().1.parse().unwrap();
				let end = (offset + 5).min(TEXT.len());
				Ok(json!({"data":STANDARD.encode(&TEXT[offset..end])}))
			}
			("GET", _) => {
				let summary = Summary {
					state: "ready".into(),
					output: Some("extracted.txt".into()),
					bytes: TEXT.len() as u64,
					page_count: Some(2),
					pages_without_text: vec![],
					skipped_pages: vec![2],
				};
				Ok(json!({"status":"completed","termination_confirmed":true,
					"stdout":STANDARD.encode(serde_json::to_vec(&summary).unwrap()),
					"truncated":state.runner == Runner::TruncatesSummary,
					"files":[{"path":"extracted.txt","size":TEXT.len(),"object_id":digest(TEXT),"digest":digest(TEXT)}]}))
			}
			other => unreachable!("{other:?}"),
		}
	}
	async fn finish(self: Box<Self>, result: Result<()>) -> Result<()> {
		result
	}
}

async fn drive_until_ready(shared: &Shared) -> Record {
	for _ in 0..4 {
		drive(shared, Uuid::from_u128(7)).await.unwrap();
		let record = shared.0.lock().unwrap().record.clone();
		if record.state == "ready" {
			return record;
		}
	}
	panic!("extraction did not settle");
}

#[tokio::test]
async fn a_book_is_dispatched_with_its_output_staged_in_parts_and_its_text_stored_in_parts() {
	// Arrange
	let shared = shared(Runner::Completes);

	// Act
	let record = drive_until_ready(&shared).await;

	// Assert: the dispatch names the output and the Runner's own time limit.
	let state = shared.0.lock().unwrap();
	let dispatched = state.dispatched.clone().unwrap();
	assert_eq!(dispatched["outputs"], json!(["extracted.txt"]));
	assert_eq!(dispatched["code"], "python -I /opt/aidash/extract.py 570");
	assert_eq!(dispatched["seconds"], 600);
	assert_eq!(state.staged, ORIGINAL);
	let (kind, size, bytes) = state.object.clone().unwrap();
	assert_eq!(
		(kind.as_str(), size, bytes.as_slice()),
		("reference_extraction", TEXT.len() as u64, TEXT)
	);
	assert_eq!(record.data["extraction_state"], "ready");
	assert_eq!(record.data["extraction"]["size"], TEXT.len());
	assert_eq!(record.data["skipped_pages"], json!([2]));
	assert_eq!(record.data["page_count"], 2);
	assert_eq!(record.data["receipt_pending"], true);
}

#[tokio::test]
async fn a_truncated_summary_settles_as_a_failed_extraction() {
	let shared = shared(Runner::TruncatesSummary);
	let record = drive_until_ready(&shared).await;
	assert_eq!(record.data["extraction_state"], "extraction_failed");
	assert!(record.data["extraction"].is_null());
}

#[tokio::test]
async fn a_runner_without_room_for_the_book_settles_by_name_instead_of_retrying() {
	let shared = shared(Runner::RefusesQuota);
	let record = drive_until_ready(&shared).await;
	assert_eq!(record.data["extraction_state"], "runner_working_quota");
	assert_eq!(record.data["receipt_pending"], false);
}
