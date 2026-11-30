//! Document extraction and page images run on the Runner (#1168 decisions 6–8).
//!
//! The sandboxed scripts write their result to a file under `/work` and print a
//! small summary. The server reads the summary from the operation's standard
//! output, then fetches the file in parts, so neither side holds a whole book's
//! text. Reference files, Drive indexing and Reference Documents share this.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// The file `extract.py` writes its text to; pages are separated by `\f`.
pub const EXTRACTION_OUTPUT: &str = "extracted.txt";
/// The file `render.py` draws a page image into.
pub const PAGE_IMAGE_OUTPUT: &str = "page.png";
/// The media type of a page image.
pub const PAGE_IMAGE_MEDIA_TYPE: &str = "image/png";
/// The resolution a page image is drawn at (#1168 decision 8).
pub const PAGE_IMAGE_DPI: u32 = 150;
/// Time kept back from the Runner's operation limit for the extractor to write
/// its summary after its own budget ends, so pages it had no time for are named
/// as skipped rather than lost with the operation.
pub const BUDGET_MARGIN_SECONDS: u64 = 30;
/// The bytes the Runner returns per output read.
pub const OUTPUT_PART_BYTES: u64 = 4 << 20;

/// What one extraction found, as `extract.py` prints it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
	pub state: String,
	/// The output file, when the extraction wrote text.
	#[serde(default)]
	pub output: Option<String>,
	#[serde(default)]
	pub bytes: u64,
	#[serde(default)]
	pub page_count: Option<u32>,
	/// Pages, counted from 1, whose text an Agent cannot read.
	#[serde(default)]
	pub pages_without_text: Vec<u32>,
	/// Pages, counted from 1, that took longer than their time and were skipped.
	#[serde(default)]
	pub skipped_pages: Vec<u32>,
}

/// What one page render found, as `render.py` prints it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderSummary {
	pub state: String,
	#[serde(default)]
	pub output: Option<String>,
	#[serde(default)]
	pub bytes: u64,
	#[serde(default)]
	pub page_count: Option<u32>,
}

/// A page image a `file_read` drew and stored by its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenderedPage {
	/// SHA-256 of the PNG.
	pub digest: String,
	pub size: u64,
	pub page_count: Option<u32>,
}

/// One file a terminal Runner operation offers for fetching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputFile {
	pub path: String,
	pub size: u64,
	pub object_id: String,
	pub digest: String,
}

/// The extraction states a Reference file can settle in.
pub fn state_supported(state: &str) -> bool {
	matches!(
		state,
		"ready"
			| "non_extractable"
			| "unsupported"
			| "malformed"
			| "encrypted"
			| "expanded_size_limit"
	)
}

/// The command and the operation time for an extraction. The Runner's own
/// maximum bounds the operation; the extractor stops `BUDGET_MARGIN_SECONDS`
/// before it and names the pages it had no time for (#1168 decision 6).
pub fn extraction_command(maximum_seconds: u64) -> (String, u64) {
	let seconds = maximum_seconds.max(1);
	let budget = seconds.saturating_sub(BUDGET_MARGIN_SECONDS).max(1);
	(
		format!("python -I /opt/aidash/extract.py {budget}"),
		seconds,
	)
}

/// The command that draws `page`, counted from 1.
pub fn render_command(page: u32) -> String {
	format!("python -I /opt/aidash/render.py {page}")
}

/// The Runner/1 request of a one-file shell operation that writes `output`.
pub struct OperationRequest<'a> {
	pub operation: Uuid,
	pub area: Uuid,
	pub digest: &'a str,
	pub code: &'a str,
	pub seconds: u64,
	pub file: Uuid,
	pub size: u64,
	pub file_digest: &'a str,
	pub output: &'a str,
}

impl OperationRequest<'_> {
	pub fn body(&self) -> Value {
		json!({"operation_id":self.operation,"area_id":self.area,"epoch":1,"digest":self.digest,
			"kind":"shell","code":self.code,"seconds":self.seconds,"outputs":[self.output],
			"files":[{"file_id":self.file,"path":"original","scope":"references","size":self.size,"digest":self.file_digest}]})
	}
}

/// The summary a terminal operation printed, if it printed one whole.
pub fn summary<T: serde::de::DeserializeOwned>(observed: &Value) -> Option<T> {
	use base64::Engine as _;
	if observed["truncated"] == true {
		return None;
	}
	let bytes = base64::engine::general_purpose::STANDARD
		.decode(observed["stdout"].as_str()?)
		.ok()?;
	serde_json::from_slice(&bytes).ok()
}

/// The declared output `name` of a terminal operation, if it wrote one.
pub fn output_file(observed: &Value, name: &str) -> Option<OutputFile> {
	observed["files"]
		.as_array()?
		.iter()
		.filter_map(|file| serde_json::from_value::<OutputFile>(file.clone()).ok())
		.find(|file| file.path == name)
}

#[cfg(test)]
mod tests;
