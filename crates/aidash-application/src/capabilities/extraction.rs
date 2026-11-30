//! The Runner extractor and page renderer, shared by Reference files, Drive
//! indexing and Reference Documents (#1168 decisions 6–8).
//!
//! A Reference file keeps its own durable extraction intent (see
//! `references::drive`) and uses [`settle_extraction`] once the operation ends.
//! Drive indexing, Reference Documents and `page_image` run a one-shot
//! operation with [`extract_once`] or [`render_once`]: dispatch, stage the
//! original in parts, wait, fetch the declared output in parts, acknowledge.
//! Neither side holds a whole document or its whole text.
use crate::{Error, Result, ports::capabilities::runner::RunnerTransport};
pub use aidash_domain::capabilities::extraction as rules;
use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rules::{OperationRequest, OutputFile, RenderSummary, Summary};
use serde_json::{Value, json};
use uuid::Uuid;

/// Where fetched output bytes go, in order.
#[async_trait]
pub trait OutputSink: Send {
	async fn begin(&mut self, size: u64) -> Result<()>;
	async fn write(&mut self, bytes: &[u8]) -> Result<()>;
	/// The bytes are complete; `digest` is their SHA-256, as the Runner saw them.
	async fn finish(&mut self, digest: &str) -> Result<()>;
}

/// Fetching an output: the Runner requests, made with the caller's authority,
/// and the place the bytes go.
#[async_trait]
pub trait OutputTransfer: Send {
	async fn request(&mut self, method: &str, path: &str, body: Option<Value>) -> Result<Value>;
	async fn begin(&mut self, size: u64) -> Result<()>;
	async fn write(&mut self, bytes: &[u8]) -> Result<()>;
	async fn finish(&mut self, digest: &str) -> Result<()>;
}

/// The original document, read in parts from wherever it is stored.
#[async_trait]
pub trait OriginalSource: Send {
	/// The bytes from `offset`, at most 4 MiB; empty only at the end.
	async fn read_part(&mut self, offset: u64) -> Result<Vec<u8>>;
}

/// The original a one-shot operation stages under `/references/original`.
#[derive(Debug, Clone)]
pub struct Original {
	pub size: u64,
	/// Lowercase hexadecimal SHA-256 of the bytes.
	pub digest: String,
}

/// How a one-shot operation reaches the Runner.
pub struct OneShot<'a> {
	pub transport: &'a dyn RunnerTransport,
	/// The Tenant the Runner charges the operation to.
	pub tenant: &'a str,
	/// The Runner's own operation limit, from its verified health.
	pub maximum_seconds: u64,
}

/// What a finished extraction found. Its text, if any, went to the sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Extracted {
	pub summary: Summary,
	/// Whether the sink received the text.
	pub text: bool,
}

/// Copy a declared output of a terminal operation, part by part.
pub async fn fetch_output(
	transfer: &mut dyn OutputTransfer,
	operation: Uuid,
	file: &OutputFile,
) -> Result<()> {
	transfer.begin(file.size).await?;
	let mut offset = 0_u64;
	while offset < file.size {
		let part = transfer
			.request(
				"GET",
				&format!(
					"/v1/operations/{operation}/files/{}?offset={offset}",
					file.object_id
				),
				None,
			)
			.await?;
		let bytes = STANDARD
			.decode(part["data"].as_str().ok_or(Error::Forbidden)?)
			.map_err(|_| Error::Invalid("EXTRACTION_RESULT".into()))?;
		let end = offset + bytes.len() as u64;
		if bytes.is_empty() || end > file.size {
			return Err(Error::Conflict("EXTRACTION_OUTPUT_CHANGED".into()));
		}
		transfer.write(&bytes).await?;
		offset = end;
	}
	transfer.finish(&file.digest).await
}

/// Read a completed extraction: its summary, and its text. `None`
/// when the operation printed no whole summary or named an output it did not
/// write, which the caller records as a failed extraction.
pub async fn settle_extraction(
	transfer: &mut dyn OutputTransfer,
	operation: Uuid,
	observed: &Value,
) -> Result<Option<Extracted>> {
	let Some(summary) = rules::summary::<Summary>(observed) else {
		return Ok(None);
	};
	if !rules::state_supported(&summary.state) {
		return Ok(None);
	}
	let Some(name) = summary.output.as_deref() else {
		return Ok(Some(Extracted {
			summary,
			text: false,
		}));
	};
	let Some(file) = rules::output_file(observed, name) else {
		return Ok(None);
	};
	fetch_output(transfer, operation, &file).await?;
	Ok(Some(Extracted {
		summary,
		text: true,
	}))
}

/// A one-shot operation's Runner requests, charged to its Tenant, and its sink.
struct Transport<'a> {
	transport: &'a dyn RunnerTransport,
	tenant: &'a str,
	sink: &'a mut dyn OutputSink,
}

/// A Runner request charged to `tenant`.
async fn send(
	transport: &dyn RunnerTransport,
	tenant: &str,
	method: &str,
	path: &str,
	body: Option<Value>,
) -> Result<Value> {
	let mut body = body;
	if method == "POST"
		&& path == "/v1/operations"
		&& let Some(input) = &mut body
	{
		input["usage_tenant"] = json!(tenant);
	}
	transport.request(method, path, body.as_ref()).await
}

#[async_trait]
impl OutputTransfer for Transport<'_> {
	async fn request(&mut self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
		send(self.transport, self.tenant, method, path, body).await
	}
	async fn begin(&mut self, size: u64) -> Result<()> {
		self.sink.begin(size).await
	}
	async fn write(&mut self, bytes: &[u8]) -> Result<()> {
		self.sink.write(bytes).await
	}
	async fn finish(&mut self, digest: &str) -> Result<()> {
		self.sink.finish(digest).await
	}
}

fn terminal(observed: &Value) -> bool {
	matches!(
		observed["status"].as_str(),
		Some("completed" | "failed" | "cancelled" | "uncertain")
	) && observed["termination_confirmed"] == true
}

/// Run one operation to its end and return what the Runner observed. The
/// caller fetches outputs before [`acknowledge`] releases them.
async fn run(
	requests: &mut Transport<'_>,
	source: &mut dyn OriginalSource,
	original: &Original,
	request: &OperationRequest<'_>,
) -> Result<Value> {
	let path = format!("/v1/operations/{}", request.operation);
	let mut observed = requests
		.request("POST", "/v1/operations", Some(request.body()))
		.await?;
	if observed["status"] == "awaiting_files" {
		let mut offset = 0_u64;
		while offset < original.size {
			let bytes = source.read_part(offset).await?;
			if bytes.is_empty() {
				return Err(Error::Conflict("OBJECT_INTEGRITY".into()));
			}
			requests
				.request(
					"POST",
					&format!("{path}/inputs/{}?offset={offset}", request.file),
					Some(json!({"data":STANDARD.encode(&bytes)})),
				)
				.await?;
			offset += bytes.len() as u64;
		}
		observed = requests
			.request("POST", &format!("{path}/start"), None)
			.await?;
	}
	// The Runner stops the operation at its own limit; past that and a margin
	// for collecting output, an operation still not settled is not waited on.
	let deadline = tokio::time::Instant::now()
		+ std::time::Duration::from_secs(request.seconds + rules::BUDGET_MARGIN_SECONDS * 4);
	let mut pause = std::time::Duration::from_millis(250);
	while !terminal(&observed) {
		if observed["status"] == "absent" {
			return Err(Error::Conflict(
				"RUNTIME_UNAVAILABLE: the Runner lost the operation".into(),
			));
		}
		if tokio::time::Instant::now() >= deadline {
			let _ = requests
				.request("POST", &format!("{path}/cancel"), None)
				.await;
			return Err(Error::Conflict(
				"RUNTIME_UNAVAILABLE: the Runner did not settle the operation after its time"
					.into(),
			));
		}
		tokio::time::sleep(pause).await;
		pause = (pause * 2).min(std::time::Duration::from_secs(2));
		observed = requests.request("GET", &path, None).await?;
	}
	Ok(observed)
}

/// Release a terminal operation's record and files on the Runner.
async fn acknowledge(requests: &mut Transport<'_>, operation: Uuid, digest: &str) {
	if let Err(error) = requests
		.request(
			"POST",
			&format!("/v1/operations/{operation}/ack"),
			Some(json!({"digest":digest})),
		)
		.await
	{
		tracing::warn!(%operation, %error, "a one-shot Runner operation stays unacknowledged");
	}
}

/// A fresh operation, area and staged file identity for each attempt.
fn one_shot_request<'a>(
	original: &'a Original,
	code: &'a str,
	seconds: u64,
	output: &'a str,
	digest: &'a str,
) -> OperationRequest<'a> {
	OperationRequest {
		operation: Uuid::new_v4(),
		area: Uuid::new_v4(),
		digest,
		code,
		seconds,
		file: Uuid::new_v4(),
		size: original.size,
		file_digest: &original.digest,
		output,
	}
}

/// Extract `original` on the Runner now and stream its text into `sink`. Used
/// by Drive indexing and Reference Documents (#1168 decision 7).
pub async fn extract_once(
	shot: &OneShot<'_>,
	source: &mut dyn OriginalSource,
	original: &Original,
	sink: &mut dyn OutputSink,
) -> Result<Extracted> {
	let (code, seconds) = rules::extraction_command(shot.maximum_seconds);
	let digest = aidash_domain::registry::rules::digest(&json!([
		"extract/once",
		shot.tenant,
		original.digest
	]));
	let request = one_shot_request(original, &code, seconds, rules::EXTRACTION_OUTPUT, &digest);
	let mut requests = Transport {
		transport: shot.transport,
		tenant: shot.tenant,
		sink,
	};
	let observed = run(&mut requests, source, original, &request).await?;
	let result = if observed["status"] == "completed" {
		settle_extraction(&mut requests, request.operation, &observed).await
	} else {
		Ok(None)
	};
	acknowledge(&mut requests, request.operation, &digest).await;
	result?.ok_or_else(|| Error::Conflict("EXTRACTION_FAILED".into()))
}

/// Draw `page` of the PDF `original` on the Runner at 150 dpi and stream the
/// PNG into `sink` (#1168 decision 8). A page outside the document, a file
/// that is not a PDF or a page over its time is refused with its reason.
pub async fn render_once(
	shot: &OneShot<'_>,
	source: &mut dyn OriginalSource,
	original: &Original,
	page: u32,
	sink: &mut dyn OutputSink,
) -> Result<RenderSummary> {
	if page == 0 {
		return Err(Error::Invalid(
			"PAGE_OUT_OF_RANGE: pages are counted from 1".into(),
		));
	}
	let code = rules::render_command(page);
	let digest = aidash_domain::registry::rules::digest(&json!([
		"render/once",
		shot.tenant,
		original.digest,
		page
	]));
	let request = one_shot_request(
		original,
		&code,
		shot.maximum_seconds.max(1),
		rules::PAGE_IMAGE_OUTPUT,
		&digest,
	);
	let mut requests = Transport {
		transport: shot.transport,
		tenant: shot.tenant,
		sink,
	};
	let observed = run(&mut requests, source, original, &request).await?;
	let result = async {
		let summary = (observed["status"] == "completed")
			.then(|| rules::summary::<RenderSummary>(&observed))
			.flatten()
			.ok_or_else(|| Error::Conflict("PAGE_IMAGE_FAILED".into()))?;
		match summary.state.as_str() {
			"ready" => {}
			"page_out_of_range" => {
				return Err(Error::Invalid(format!(
					"PAGE_OUT_OF_RANGE: the document has {} pages",
					summary.page_count.unwrap_or(0)
				)));
			}
			"unsupported" => {
				return Err(Error::Invalid(
					"PAGE_IMAGE_UNSUPPORTED: page images are drawn from PDF files".into(),
				));
			}
			"page_timeout" => {
				return Err(Error::Invalid(
					"PAGE_TIMEOUT: the page took longer than 30 s to draw".into(),
				));
			}
			_ => return Err(Error::Conflict("PAGE_IMAGE_FAILED".into())),
		}
		let file = rules::output_file(&observed, rules::PAGE_IMAGE_OUTPUT)
			.ok_or_else(|| Error::Conflict("PAGE_IMAGE_FAILED".into()))?;
		fetch_output(&mut requests, request.operation, &file).await?;
		Ok(summary)
	}
	.await;
	acknowledge(&mut requests, request.operation, &digest).await;
	result
}

/// An [`OutputSink`] that keeps the bytes in memory, for output the caller
/// uses at once, such as a page image or a Drive file's text being embedded.
#[derive(Debug, Default)]
pub struct Collected {
	pub bytes: Vec<u8>,
	pub digest: Option<String>,
	/// The most the caller holds in memory; a larger output is refused by
	/// name before any of it is fetched.
	pub limit: Option<u64>,
}

#[async_trait]
impl OutputSink for Collected {
	async fn begin(&mut self, size: u64) -> Result<()> {
		if self.limit.is_some_and(|limit| size > limit) {
			return Err(Error::Invalid(format!(
				"OUTPUT_OVER_MEMORY_BOUND: {size} bytes, more than the {} this caller holds",
				self.limit.unwrap_or_default()
			)));
		}
		self.bytes = Vec::with_capacity(usize::try_from(size).unwrap_or(0).min(64 << 20));
		Ok(())
	}
	async fn write(&mut self, bytes: &[u8]) -> Result<()> {
		self.bytes.extend_from_slice(bytes);
		Ok(())
	}
	async fn finish(&mut self, digest: &str) -> Result<()> {
		use sha2::Digest as _;
		if format!("{:x}", sha2::Sha256::digest(&self.bytes)) != digest {
			return Err(Error::Conflict("EXTRACTION_OUTPUT_CHANGED".into()));
		}
		self.digest = Some(digest.to_owned());
		Ok(())
	}
}

#[cfg(test)]
mod tests;
