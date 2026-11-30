//! The extraction of a Reference Document sent as an upload (#1168 decisions
//! 6, 7 and 16). The pinned document record names only the original; what the
//! extraction learns is kept beside it, so an Agent version's identity never
//! changes while its documents are extracted.
use crate::registry::Bookmark;
use serde::{Deserialize, Serialize};

/// Where an extraction stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractionState {
	/// Waiting for, or running on, the Runner. Runs of the version wait.
	Extracting,
	/// Its text, possibly empty for a scan, is stored.
	Ready,
	/// The document itself cannot be read; the reason says why.
	Failed,
}

impl ExtractionState {
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Extracting => "extracting",
			Self::Ready => "ready",
			Self::Failed => "failed",
		}
	}

	pub fn parse(value: &str) -> Option<Self> {
		match value {
			"extracting" => Some(Self::Extracting),
			"ready" => Some(Self::Ready),
			"failed" => Some(Self::Failed),
			_ => None,
		}
	}
}

/// What an extraction found besides the text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractionDetails {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub pages: Option<u32>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub pages_without_text: Vec<u32>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub skipped_pages: Vec<u32>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub bookmarks: Vec<Bookmark>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub bookmarks_omitted: Option<String>,
}

/// The extraction of one document, as stored beside its record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentExtraction {
	pub state: ExtractionState,
	/// Why it waits or failed.
	pub reason: Option<String>,
	pub details: ExtractionDetails,
	/// Bytes and digest of the stored text, once ready.
	pub text_size: Option<u64>,
	pub text_digest: Option<String>,
}

/// How one attempt at an extraction ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
	/// The text and what came with it.
	Extracted {
		text: String,
		details: ExtractionDetails,
	},
	/// The document itself cannot be read, such as an encrypted PDF.
	Unreadable(String),
	/// Something outside the document stopped it, such as a Runner that is
	/// down or full; the extraction waits and is tried again.
	Unavailable(String),
}

/// What an attempt does to the stored extraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Settlement {
	Ready {
		text: String,
		details: ExtractionDetails,
	},
	Failed(String),
	/// Stay `extracting`, showing why, and try again later.
	Retry(String),
}

/// Only what the document itself causes fails it (#1168): an extraction that
/// could not run waits and shows why.
pub fn settle(attempt: Attempt) -> Settlement {
	match attempt {
		Attempt::Extracted { text, details } => Settlement::Ready {
			// Stored text must carry no NUL, as text sent inline must not.
			text: if text.contains('\0') {
				text.replace('\0', "")
			} else {
				text
			},
			details,
		},
		Attempt::Unreadable(reason) => Settlement::Failed(reason),
		Attempt::Unavailable(reason) => Settlement::Retry(reason),
	}
}

#[cfg(test)]
mod tests;
