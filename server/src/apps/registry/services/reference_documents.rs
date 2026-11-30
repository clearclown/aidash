//! Reference Documents from finished uploads (#1168 decisions 7, 16, 17).
//!
//! A person sends each original through tus (ADR 0168) and registration
//! extracts it on the Runner, as Reference files and Drive indexing are, so
//! nothing is extracted in the browser. The original stays stored by its
//! digest so an Agent can draw its pages (decision 8).
//!
//! No database transaction is open while the Runner works: each upload is
//! looked up in a short transaction of its own, extraction runs with none,
//! and the uploads are taken in the registration's change transaction, so a
//! registration that fails leaves them to be sent again.
use crate::{
	Error, Result,
	apps::{execution::capabilities::services::extraction, uploads::service as uploads},
	authorization::{access::Access, identity::SubjectIdentity},
	store::Store,
};
use aidash_application::capabilities::extraction::{Extracted, OriginalSource};
use aidash_domain::{
	capabilities::references::lifecycle::{Readability, readability},
	registry::{Bookmark, DocumentOriginal, ReferenceDocument},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use uuid::Uuid;

/// The key of the claim a Reference Document records on the upload it takes.
const CLAIM: &str = "reference_document";

/// PostgreSQL holds at most 1 GiB in one field. A Reference Document's image
/// or text is stored whole in one row (`agent_knowledge_images`,
/// `agent_knowledge_texts`), so one past it could never be stored; it is
/// refused before it is read (ADR 0146: a fixed resource, not a setting).
const WHOLE_FIELD_BYTES: u64 = 1 << 30;

const PDF: &str = "application/pdf";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const TEXT: &str = "text/plain";

/// The uploads a set of documents came from, by document index.
#[derive(Debug, Default)]
pub(crate) struct Uploads(Vec<(usize, Uuid, DocumentOriginal)>);

impl Uploads {
	/// Where each uploaded original is stored, by document index.
	pub(crate) fn originals(&self) -> impl Iterator<Item = (usize, DocumentOriginal)> + '_ {
		self.0
			.iter()
			.map(|(index, _, original)| (*index, original.clone()))
	}

	/// Take every upload in the registration's change transaction: its bytes
	/// become a stored object the Agent version's original refers to. A
	/// replayed registration finds them already taken with the same original.
	pub(crate) async fn take(&self, store: &Store, access: &mut Access) -> Result<()> {
		for (_, upload, original) in &self.0 {
			let file = uploads::uploaded(store, access, *upload).await?;
			match &file.claim {
				Some(claim) if claimed(claim).as_ref() == Some(original) => {}
				Some(_) => return Err(Error::Conflict("UPLOAD_CLAIMED".into())),
				None => {
					uploads::adopt(
						store,
						access,
						*upload,
						"reference_document",
						&json!({ CLAIM: original }),
					)
					.await?;
				}
			}
		}
		Ok(())
	}
}

/// The original a Reference Document's claim names.
fn claimed(claim: &Value) -> Option<DocumentOriginal> {
	serde_json::from_value(claim.get(CLAIM)?.clone()).ok()
}

/// Fill in every document sent as an upload: its text, pages and bookmarks
/// from the Runner, or its bytes for an image. Documents sent with their text
/// are left as they are.
pub(crate) async fn resolve(
	store: &Store,
	identity: &SubjectIdentity,
	documents: &mut [ReferenceDocument],
) -> Result<Uploads> {
	let mut taken = Uploads::default();
	for (index, document) in documents.iter_mut().enumerate() {
		let Some(upload) = document.upload_id.take() else {
			continue;
		};
		if document.original.is_some()
			|| !document.text.is_empty()
			|| document.data_base64.is_some()
			|| document.pages.is_some()
			|| !document.bookmarks.is_empty()
		{
			return Err(Error::Invalid(
				"a Reference Document sent as an upload carries only its name and upload_id".into(),
			));
		}
		let mut access = Access::begin(store, identity).await?;
		let found = uploads::uploaded(store, &mut access, upload).await;
		let file = access.finish(found).await?;
		let original = match &file.claim {
			None => DocumentOriginal {
				digest: file.digest.clone(),
				size: file.size,
			},
			// A replay of a registration that took this upload reads the
			// original it kept.
			Some(claim) => {
				claimed(claim).ok_or_else(|| Error::Conflict("UPLOAD_CLAIMED".into()))?
			}
		};
		fill(store, &identity.tenant, document, &original).await?;
		taken.0.push((index, upload, original));
	}
	Ok(taken)
}

/// Read and extract one original into its document.
async fn fill(
	store: &Store,
	tenant: &str,
	document: &mut ReferenceDocument,
	original: &DocumentOriginal,
) -> Result<()> {
	let mut source =
		extraction::BlobSource::new(store, tenant, &original.digest, original.size).await?;
	let head = source.read_part(0).await?;
	let parsed = head.starts_with(b"%PDF-") || head.starts_with(b"PK\x03\x04");
	if !parsed && original.size > WHOLE_FIELD_BYTES {
		return Err(too_large(document));
	}
	if let Some(media_type) = aidash_domain::provider::detect_image(&head) {
		// An image is kept whole, as the image path stores it; the provider's
		// own limits apply when the set is validated.
		let bytes = read_all(&mut source, head, original.size).await?;
		document.media_type = media_type.to_owned();
		document.data_base64 = Some(STANDARD.encode(bytes));
		return Ok(());
	}
	if parsed {
		let (extracted, text) = extraction::extract_text(store, tenant, &mut source).await?;
		if text.bytes.len() as u64 > WHOLE_FIELD_BYTES {
			return Err(too_large(document));
		}
		document.media_type = if head.starts_with(b"%PDF-") {
			PDF
		} else {
			XLSX
		}
		.to_owned();
		return settle(document, extracted, text.bytes);
	}
	let bytes = read_all(&mut source, head, original.size).await?;
	if readability(&bytes) != Readability::Text {
		return Err(unreadable(document, "not UTF-8 text"));
	}
	document.media_type = TEXT.to_owned();
	document.text = String::from_utf8(bytes).map_err(|_| unreadable(document, "not UTF-8 text"))?;
	Ok(())
}

/// The rest of an original after `head`, read in parts. A text or image is
/// stored whole, so it is held whole here once.
async fn read_all(
	source: &mut extraction::BlobSource,
	head: Vec<u8>,
	size: u64,
) -> Result<Vec<u8>> {
	let mut bytes = head;
	while (bytes.len() as u64) < size {
		let part = source.read_part(bytes.len() as u64).await?;
		if part.is_empty() {
			return Err(Error::Conflict("OBJECT_INTEGRITY".into()));
		}
		bytes.extend_from_slice(&part);
	}
	Ok(bytes)
}

/// Record what the Runner extracted. A PDF without a text layer is kept: its
/// pages are read as images. A document the Runner cannot open is refused
/// with the reason.
fn settle(document: &mut ReferenceDocument, extracted: Extracted, text: Vec<u8>) -> Result<()> {
	let summary = extracted.summary;
	if !matches!(summary.state.as_str(), "ready" | "non_extractable") {
		return Err(unreadable(document, &summary.state));
	}
	document.text = if extracted.text {
		String::from_utf8(text).map_err(|_| unreadable(document, "text is not UTF-8"))?
	} else {
		String::new()
	};
	document.pages = summary.page_count;
	document.pages_without_text = summary.pages_without_text;
	document.skipped_pages = summary.skipped_pages;
	document.bookmarks = extracted
		.bookmarks
		.into_iter()
		.filter_map(|bookmark| {
			let page = bookmark.page.filter(|page| {
				*page >= 1 && summary.page_count.is_none_or(|pages| *page <= pages)
			})?;
			Some(Bookmark {
				title: bookmark.title.replace('\0', ""),
				page,
				level: 0,
			})
		})
		.collect();
	document.bookmarks_omitted = extracted.bookmarks_omitted;
	Ok(())
}

fn too_large(document: &ReferenceDocument) -> Error {
	Error::Invalid(format!(
		"REFERENCE_DOCUMENT_TOO_LARGE: {}: an image or text is stored whole in one PostgreSQL field, which holds at most 1 GiB; add it as a Reference file or a Drive file instead",
		document.name
	))
}

fn unreadable(document: &ReferenceDocument, reason: &str) -> Error {
	Error::Invalid(format!(
		"REFERENCE_DOCUMENT_UNREADABLE: {}: {reason}",
		document.name
	))
}

#[cfg(test)]
#[path = "reference_documents/tests.rs"]
mod tests;
