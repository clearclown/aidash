//! Serializable publication and private knowledge values.
use super::{EntityRef, Entry};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClusterConfig {
	pub coordinator: EntityRef,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Package {
	pub entity: Entry,
	pub author: String,
	pub permissions: Vec<String>,
	#[serde(default)]
	pub dependencies: Vec<EntityRef>,
	/// The Tenant Secrets the package's tool names, which whoever installs it
	/// fills from their own Tenant (ADR 0051). Empty for most packages.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub secrets: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReferenceDocument {
	pub name: String,
	pub media_type: String,
	/// Text extracted locally for text-based documents; images keep no extracted text.
	#[serde(default)]
	pub text: String,
	/// Original image bytes, base64-encoded for the private registration API.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub data_base64: Option<String>,
	/// Immutable metadata used to verify an image without reading its bytes.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(skip)]
	pub image_digest: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(skip)]
	pub image_size: Option<usize>,
	/// Pages of the original, when it has pages, as its extractor counted them.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub pages: Option<u32>,
	/// The original's PDF bookmarks (its outline), in document order.
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub bookmarks: Vec<Bookmark>,
	/// Bytes of the extracted text, which is stored apart from this record
	/// so a request that sends only the table of contents never loads it (#624).
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(skip)]
	pub text_size: Option<u64>,
	/// Digest of the stored extracted text.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	#[schemars(skip)]
	pub text_digest: Option<String>,
}

/// One entry of a PDF outline. `level` 0 is a top-level entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
	pub title: String,
	/// One-based page the entry points at.
	pub page: u32,
	#[serde(default)]
	pub level: u32,
}
