//! A finished resumable upload (tus 1.0, ADR 0168) as its consumers see it.
use serde_json::Value;
use uuid::Uuid;

/// An upload whose bytes are assembled and verified against its digest.
#[derive(Clone, Debug)]
pub struct UploadedFile {
	pub id: Uuid,
	pub filename: String,
	pub media_type: String,
	pub size: u64,
	/// The verified SHA-256 of the assembled bytes.
	pub digest: String,
	/// The first [`crate::capabilities::multipart::SNIFF_BYTES`] bytes, for
	/// recognising the file's type without reading it whole.
	pub prefix: Vec<u8>,
	/// What a consumer recorded when it took this upload, if one did. A
	/// consumer that finds its own record answers a replay with it.
	pub claim: Option<Value>,
}
