//! Resumable upload rules (tus 1.0, ADR 0168) shared by every consumer: Reference
//! files, Reference Documents, Thread Attachments and direct Drive uploads.
//!
//! An upload is created with its final length and its metadata, receives its
//! bytes in PATCH requests at the offset the server reports, and is assembled
//! into one object whose SHA-256 must match the digest it was created with.
use crate::{Error, Result};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};

/// The tus protocol version this server speaks.
pub const TUS_VERSION: &str = "1.0.0";
/// The tus extensions this server implements.
pub const TUS_EXTENSIONS: &str = "creation,termination,expiration";

/// The most one PATCH request carries. It protects API memory, which holds a
/// request body whole: 128 concurrent requests × 16 MiB = the 2 GiB API memory
/// limit (#1117). A larger part is refused with 413; the client sends smaller ones.
pub const PATCH_BYTES: usize = 16 * 1024 * 1024;

/// How much of an assembled upload a consumer reads to recognise its type.
pub const SNIFF_BYTES: usize = 4096;

/// What an upload says about itself in `Upload-Metadata`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
	pub filename: String,
	pub media_type: String,
	/// The lowercase hex SHA-256 the assembled bytes must have.
	pub sha256: String,
}

/// Parses `Upload-Metadata`: comma-separated pairs of a key and its base64
/// value. `filename` and `sha256` are required; `filetype` defaults to
/// `application/octet-stream`. Values are UTF-8, so names in any script pass.
pub fn metadata(header: &str) -> Result<Metadata> {
	let invalid = |reason: &str| Error::Invalid(format!("UPLOAD_METADATA: {reason}"));
	let mut filename = None;
	let mut media_type = None;
	let mut sha256 = None;
	for pair in header
		.split(',')
		.map(str::trim)
		.filter(|pair| !pair.is_empty())
	{
		let (key, value) = pair.split_once(' ').unwrap_or((pair, ""));
		let value = STANDARD
			.decode(value.trim())
			.ok()
			.and_then(|bytes| String::from_utf8(bytes).ok())
			.ok_or_else(|| invalid("a value is not base64-encoded UTF-8"))?;
		let slot = match key {
			"filename" => &mut filename,
			"filetype" => &mut media_type,
			"sha256" => &mut sha256,
			// Clients may send their own keys; they carry no meaning here.
			_ => continue,
		};
		if slot.replace(value).is_some() {
			return Err(invalid("a key is repeated"));
		}
	}
	let filename = filename.ok_or_else(|| invalid("filename is required"))?;
	if !valid_filename(&filename) {
		return Err(invalid("filename is not a single file name"));
	}
	let media_type = media_type
		.filter(|value| !value.is_empty())
		.unwrap_or_else(|| "application/octet-stream".to_owned());
	if media_type.len() > 128
		|| !media_type.contains('/')
		|| !media_type
			.bytes()
			.all(|byte| byte.is_ascii_graphic() || byte == b' ')
	{
		return Err(invalid("filetype is not a media type"));
	}
	let sha256 = sha256.ok_or_else(|| invalid("sha256 is required"))?;
	if sha256.len() != 64
		|| !sha256
			.bytes()
			.all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
	{
		return Err(invalid("sha256 is not a lowercase hex SHA-256"));
	}
	Ok(Metadata {
		filename,
		media_type,
		sha256,
	})
}

fn valid_filename(name: &str) -> bool {
	!name.is_empty()
		&& name.len() <= 255
		&& !matches!(name, "." | "..")
		&& !name.contains(['/', '\\'])
		&& !name.chars().any(char::is_control)
}

/// Why a PATCH cannot be appended.
#[derive(Debug, PartialEq, Eq)]
pub enum AppendRefusal {
	/// The client's offset is not the server's: it must ask with HEAD (409).
	OffsetMismatch { expected: u64 },
	/// The body would pass the length the upload was created with (400).
	PastLength { length: u64 },
}

/// The offset after appending `body` bytes at `offset` to an upload that has
/// received `received` of `length` bytes.
pub fn append(
	received: u64,
	length: u64,
	offset: u64,
	body: usize,
) -> std::result::Result<u64, AppendRefusal> {
	if offset != received {
		return Err(AppendRefusal::OffsetMismatch { expected: received });
	}
	offset
		.checked_add(body as u64)
		.filter(|end| *end <= length)
		.ok_or(AppendRefusal::PastLength { length })
}

/// A received part: its offset and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
	pub offset: u64,
	pub size: u64,
}

/// Whether `parts`, in offset order, cover `0..length` exactly once.
pub fn contiguous(parts: &[Span], length: u64) -> bool {
	let mut end = 0_u64;
	for part in parts {
		if part.offset != end || part.size == 0 {
			return false;
		}
		let Some(next) = end.checked_add(part.size) else {
			return false;
		};
		end = next;
	}
	end == length
}

/// Copies one stored part into the assembled object, block by block, so
/// neither side holds a whole part or file in memory.
#[async_trait]
pub trait Assembly: Send {
	type Part: Send;
	/// Appends the part and returns how many bytes it held.
	async fn copy(&mut self, part: Self::Part) -> Result<u64>;
}

/// Assembles `parts` in order, refusing a part whose stored size changed.
pub async fn assemble<P: Send>(
	sink: &mut dyn Assembly<Part = P>,
	parts: Vec<(Span, P)>,
) -> Result<()> {
	let spans = parts.iter().map(|(span, _)| *span).collect::<Vec<_>>();
	let length = spans.last().map_or(0, |span| span.offset + span.size);
	if !contiguous(&spans, length) {
		return Err(Error::Conflict("UPLOAD_PART_UNAVAILABLE".into()));
	}
	for (span, part) in parts {
		if sink.copy(part).await? != span.size {
			return Err(Error::Conflict("UPLOAD_PART_UNAVAILABLE".into()));
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests;
