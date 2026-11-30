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
/// the version start once none is `extracting` (#1168).
#[derive(Serialize, JsonSchema)]
pub struct PersonalDocuments {
	pub documents: Vec<PersonalDocumentState>,
	/// How many are still being extracted.
	pub extracting: usize,
}

#[derive(Serialize, JsonSchema)]
pub struct PersonalDocumentState {
	pub name: String,
	pub media_type: String,
	/// `extracting`, `ready` or `failed`; a document sent with its text is `ready`.
	pub state: String,
	/// Why it waits or failed.
	pub reason: Option<String>,
	pub pages: Option<u32>,
	pub pages_without_text: Vec<u32>,
	pub skipped_pages: Vec<u32>,
}
