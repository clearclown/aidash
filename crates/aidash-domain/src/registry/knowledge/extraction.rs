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
	/// The person who registered the version stopped a waiting extraction.
	/// Runs of the version are refused until it is retried.
	Cancelled,
}

impl ExtractionState {
	pub fn as_str(self) -> &'static str {
		match self {
			Self::Extracting => "extracting",
			Self::Ready => "ready",
			Self::Failed => "failed",
			Self::Cancelled => "cancelled",
		}
	}

	pub fn parse(value: &str) -> Option<Self> {
		match value {
			"extracting" => Some(Self::Extracting),
			"ready" => Some(Self::Ready),
			"failed" => Some(Self::Failed),
			"cancelled" => Some(Self::Cancelled),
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
	/// How many times in a row it waited on something outside the document.
	pub waits: u32,
	/// When a waiting extraction is tried again.
	pub retry_at: Option<chrono::DateTime<chrono::Utc>>,
}

/// The first wait before an extraction that could not run is tried again.
pub const FIRST_RETRY_SECONDS: u64 = 60;
/// The longest wait: an extraction is never given up, so a Runner that comes
/// back is used within the hour (#1168).
pub const LONGEST_RETRY_SECONDS: u64 = 3600;

/// How long to wait after the `waits`-th wait in a row (counting from 0):
/// 60 s, doubling, at most an hour.
pub fn retry_delay_seconds(waits: u32) -> u64 {
	// 60 s × 2^6 passes the hour already, so a larger exponent cannot wrap.
	(FIRST_RETRY_SECONDS << waits.min(6)).min(LONGEST_RETRY_SECONDS)
}

/// Whether the person who registered a version may stop this extraction: only
/// one still `extracting`.
pub fn cancellable(state: ExtractionState) -> bool {
	state == ExtractionState::Extracting
}

/// Whether they may have it tried now: a waiting or cancelled extraction. A
/// failed one is the document's own fault and would fail again.
pub fn retriable(state: ExtractionState) -> bool {
	matches!(
		state,
		ExtractionState::Extracting | ExtractionState::Cancelled
	)
}

/// The documents of an Agent version that keep its Runs from starting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unsettled {
	/// Still being extracted, or waiting to be tried again.
	pub extracting: usize,
	/// Stopped by the person who registered the version.
	pub cancelled: usize,
}

impl Unsettled {
	/// Why a Run of the version cannot start now, if it cannot. A cancelled
	/// document is named first: waiting does not help it (#1168).
	pub fn refusal(self) -> Option<String> {
		if self.cancelled > 0 {
			return Some(format!(
				"REFERENCE_DOCUMENTS_CANCELLED: the extraction of {} Reference Documents of this Agent version was cancelled; retry it from the agent's documents before running it",
				self.cancelled
			));
		}
		(self.extracting > 0).then(|| {
			format!(
				"REFERENCE_DOCUMENTS_EXTRACTING: {} Reference Documents of this Agent version are still being extracted; try again once they are ready",
				self.extracting
			)
		})
	}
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
