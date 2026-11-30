use serde::{Deserialize, Serialize};
// Serializable limits contracts.

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, reinhardt::Validate)]
#[serde(default, deny_unknown_fields)]
pub struct ContentLimits {
	pub command_bytes: usize,
	pub patch_bytes: usize,
	pub search_matches: usize,
	pub search_bytes: usize,
	pub search_seconds: u64,
	pub read_bytes: usize,
	// Accept legacy Deployment profiles without publishing or enforcing the removed limits.
	#[serde(rename = "skill_files", skip_serializing)]
	#[schemars(skip)]
	pub(crate) _legacy_skill_files: Option<usize>,
	#[serde(rename = "skill_bytes", skip_serializing)]
	#[schemars(skip)]
	pub(crate) _legacy_skill_bytes: Option<usize>,
	// Reference file caps were removed (#1168 decision 5); a Deployment profile
	// that still names them is accepted and the values are ignored.
	#[serde(rename = "reference_files", skip_serializing)]
	#[schemars(skip)]
	pub(crate) _legacy_reference_files: Option<u64>,
	#[serde(rename = "reference_bytes", skip_serializing)]
	#[schemars(skip)]
	pub(crate) _legacy_reference_bytes: Option<u64>,
	#[serde(rename = "reference_pages", skip_serializing)]
	#[schemars(skip)]
	pub(crate) _legacy_reference_pages: Option<u64>,
	#[serde(rename = "reference_text_bytes", skip_serializing)]
	#[schemars(skip)]
	pub(crate) _legacy_reference_text_bytes: Option<u64>,
	#[serde(rename = "reference_file_text_bytes", skip_serializing)]
	#[schemars(skip)]
	pub(crate) _legacy_reference_file_text_bytes: Option<u64>,
	pub share_files: usize,
	pub share_file_bytes: u64,
	pub share_bytes: u64,
}
