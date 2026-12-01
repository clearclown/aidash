use serde::{Deserialize, Serialize};
// Serializable contracts for registry.

use crate::registry::Entry;
use schemars::JsonSchema;

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonalAgent {
	pub entry: Entry,
	pub documents: Vec<ReferenceDocument>,
}

pub use aidash_domain::registry::ReferenceDocument;

/// `GET /api/agents/personal/{id}/{version}/documents`: where each Reference
/// Document of the version stands, for the person who registered it. Runs of
/// the version start once none is `extracting` or `cancelled` (#1168).
#[derive(Serialize, JsonSchema)]
pub struct PersonalDocuments {
	pub documents: Vec<PersonalDocumentState>,
	/// How many are still being extracted or wait to be tried again.
	pub extracting: usize,
	/// How many the person who registered the version cancelled.
	pub cancelled: usize,
}

#[derive(Serialize, JsonSchema)]
pub struct PersonalDocumentState {
	/// Its position in this list, which names it in
	/// `POST .../documents/{document}/cancel` and `.../retry`.
	pub id: usize,
	pub name: String,
	pub media_type: String,
	/// `extracting`, `ready`, `failed` or `cancelled`; a document sent with
	/// its text is `ready`.
	pub state: String,
	/// Why it waits, failed or was waiting when cancelled.
	pub reason: Option<String>,
	/// When a waiting extraction is tried again: 60 s after the first wait,
	/// doubling, at most an hour later.
	pub retry_at: Option<chrono::DateTime<chrono::Utc>>,
	/// Whether it can be cancelled now.
	pub cancellable: bool,
	/// Whether it can be tried again now.
	pub retriable: bool,
	pub pages: Option<u32>,
	pub pages_without_text: Vec<u32>,
	pub skipped_pages: Vec<u32>,
}
