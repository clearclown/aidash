//! Runner extraction and page images for documents held in the Tenant's blob
//! store (#1168 decisions 6–8). Reference files, Drive files and Reference
//! Documents are all stored there by digest, so one adapter serves them all.
//! The caller authorizes the document before handing it here.
use crate::{Error, Result, store::Store};
use aidash_application::{
	capabilities::extraction::{
		self as use_cases, Collected, Extracted, OneShot, Original, OriginalSource,
	},
	ports::blob_store::BlobStore,
};
use aidash_domain::capabilities::extraction::{OUTPUT_PART_BYTES, RenderedPage};
use std::sync::Arc;
use tokio::io::AsyncReadExt;

/// One document in the Tenant's blob store, read in parts.
pub(crate) struct BlobSource {
	blobs: Arc<dyn BlobStore>,
	tenant: String,
	original: Original,
}

impl BlobSource {
	pub(crate) async fn new(store: &Store, tenant: &str, digest: &str, size: u64) -> Result<Self> {
		Ok(Self {
			blobs: store.capabilities.blob_store().await?,
			tenant: tenant.to_owned(),
			original: Original {
				size,
				digest: digest.to_owned(),
			},
		})
	}
}

#[async_trait::async_trait]
impl OriginalSource for BlobSource {
	async fn read_part(&mut self, offset: u64) -> aidash_application::Result<Vec<u8>> {
		let end = offset
			.saturating_add(OUTPUT_PART_BYTES)
			.min(self.original.size);
		if end <= offset {
			return Ok(Vec::new());
		}
		let digest = self
			.original
			.digest
			.parse()
			.map_err(|_| aidash_application::Error::Conflict("OBJECT_INTEGRITY".into()))?;
		let mut reader = self
			.blobs
			.get(&self.tenant, digest, Some(offset..end))
			.await?
			.ok_or_else(|| aidash_application::Error::NotFound("document unavailable".into()))?;
		let mut bytes = Vec::with_capacity((end - offset) as usize);
		reader
			.read_to_end(&mut bytes)
			.await
			.map_err(|error| aidash_application::Error::External(error.to_string()))?;
		if bytes.len() as u64 != end - offset {
			return Err(aidash_application::Error::Conflict(
				"OBJECT_INTEGRITY".into(),
			));
		}
		Ok(bytes)
	}
}

/// The Runner, verified against this Deployment's execution profile, and its
/// own operation limit.
async fn runner(store: &Store) -> Result<(aidash_integrations::runner::RunnerHttp, u64)> {
	// Like Reference extraction, nothing reaches the Runner while admission is off.
	if !store.capabilities.0.admission {
		return Err(Error::Conflict("CAPABILITIES_DISABLED".into()));
	}
	let health = super::operations::verified_health(store, false).await?;
	let maximum_seconds = health["maximum_seconds"].as_u64().ok_or_else(|| {
		Error::Conflict("RUNTIME_UNAVAILABLE: the Runner names no operation limit".into())
	})?;
	Ok((crate::bootstrap::operation_runner(store)?, maximum_seconds))
}

/// Whether an admitted Runner can take extraction now. Callers check this once
/// before a batch, so a Runner that is down defers the batch instead of
/// leaving its documents unindexed.
pub(crate) async fn ready(store: &Store) -> Result<()> {
	runner(store).await.map(|_| ())
}

/// Extract a document on the Runner and return its summary and its text. The
/// text of a book is a few megabytes, far less than the PDF; the document
/// itself is staged in parts and never held whole (#1168 decisions 6, 7).
pub(crate) async fn extract_text(
	store: &Store,
	tenant: &str,
	source: &mut BlobSource,
	limit: Option<u64>,
) -> Result<(Extracted, String)> {
	let (transport, maximum_seconds) = runner(store).await?;
	let shot = OneShot {
		transport: &transport,
		tenant,
		maximum_seconds,
	};
	let original = source.original.clone();
	let mut sink = Collected {
		limit,
		..Collected::default()
	};
	let extracted = use_cases::extract_once(&shot, source, &original, &mut sink).await?;
	let text = String::from_utf8(sink.bytes)
		.map_err(|_| Error::Conflict("EXTRACTION_OUTPUT_CHANGED".into()))?;
	Ok((extracted, text))
}

/// Draw one page on the Runner and keep the PNG in the Tenant's blob store by
/// its digest, where the next inference reads it (#1168 decision 8).
pub(crate) async fn render_page(
	store: &Store,
	tenant: &str,
	source: &mut BlobSource,
	page: u32,
) -> Result<RenderedPage> {
	let (transport, maximum_seconds) = runner(store).await?;
	let shot = OneShot {
		transport: &transport,
		tenant,
		maximum_seconds,
	};
	let original = source.original.clone();
	let mut sink = Collected::default();
	let summary = use_cases::render_once(&shot, source, &original, page, &mut sink).await?;
	let digest = sink
		.digest
		.clone()
		.ok_or_else(|| Error::Conflict("PAGE_IMAGE_FAILED".into()))?;
	let size = sink.bytes.len() as u64;
	let blobs = store.capabilities.blob_store().await?;
	blobs
		.put_if_absent(
			tenant,
			digest
				.parse()
				.map_err(|_| Error::Conflict("OBJECT_INTEGRITY".into()))?,
			size,
			Box::pin(std::io::Cursor::new(sink.bytes)),
		)
		.await?;
	Ok(RenderedPage {
		digest,
		size,
		page_count: summary.page_count,
	})
}

/// The PNG of a page a `file_read` drew, checked against its digest.
pub(crate) async fn page_image(store: &Store, tenant: &str, digest: &str) -> Result<Vec<u8>> {
	let blobs = store.capabilities.blob_store().await?;
	let mut reader = blobs
		.get(
			tenant,
			digest
				.parse()
				.map_err(|_| Error::Conflict("OBJECT_INTEGRITY".into()))?,
			None,
		)
		.await?
		.ok_or_else(|| Error::NotFound("page image unavailable; draw the page again".into()))?;
	let mut bytes = Vec::new();
	reader.read_to_end(&mut bytes).await?;
	use sha2::Digest as _;
	if format!("{:x}", sha2::Sha256::digest(&bytes)) != digest {
		return Err(Error::Conflict("OBJECT_INTEGRITY".into()));
	}
	Ok(bytes)
}
