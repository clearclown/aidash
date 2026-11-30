//! Resumable uploads (tus 1.0, ADR 0168) over Tenant blobs.
//!
//! Each PATCH body is stored as its own Tenant blob and named by a part row,
//! so an upload resumes on any API replica and its received bytes count
//! against Tenant storage until it is removed. When the last byte arrives the
//! parts are copied, block by block, into one object whose SHA-256 must match
//! the digest the upload was created with; the parts are then dropped. A
//! consumer takes the assembled upload by naming it, under its own authority.
use super::repository::{self as db, PARTS, Row, UPLOADS, col};
use crate::{Error, Result, authorization::access::Access, store::Store};
use aidash_application::{
	capabilities::multipart::{self, AppendRefusal, Metadata, SNIFF_BYTES, Span},
	ports::{blob_store::BlobStore, uploads::UploadedFile},
};
use chrono::{DateTime, Duration, Utc};
use reinhardt::query::{Expr, ExprTrait};
use serde_json::Value;
use tokio::io::AsyncReadExt;
use uuid::Uuid;

/// The bytes copied at once while assembling. It bounds assembly memory,
/// whatever the size of the file.
const COPY_BYTES: usize = 1024 * 1024;

/// What the protocol reports about an upload.
#[derive(Clone, Debug)]
pub(crate) struct Upload {
	pub id: Uuid,
	pub length: u64,
	pub received: u64,
	pub expires_at: DateTime<Utc>,
	/// Whether the bytes are assembled and verified.
	pub assembled: bool,
}

impl From<&Row> for Upload {
	fn from(row: &Row) -> Self {
		Self {
			id: row.id,
			length: row.length as u64,
			received: row.received as u64,
			expires_at: row.expires_at,
			// A taken upload no longer names its blob, but it was assembled.
			assembled: row.digest.is_some() || row.claim.is_some(),
		}
	}
}

/// When an upload untouched from now on is removed. A setting too large for
/// a timestamp keeps it for as long as one can say.
fn expiry(seconds: u64) -> DateTime<Utc> {
	i64::try_from(seconds)
		.ok()
		.and_then(Duration::try_seconds)
		.and_then(|kept| Utc::now().checked_add_signed(kept))
		.unwrap_or(DateTime::<Utc>::MAX_UTC)
}

fn unavailable() -> Error {
	Error::NotFound("upload unavailable".into())
}

/// The person's upload. One that expired is as gone as one that never
/// existed: the maintenance sweep removes it shortly.
async fn load(access: &mut Access, id: Uuid) -> Result<Row> {
	let tenant = access.identity.tenant.clone();
	let owner = access.identity.subject.clone();
	let row = db::locked(access.tx.as_mut(), &tenant, &owner, id)
		.await?
		.ok_or_else(unavailable)?;
	if row.expires_at <= Utc::now() {
		return Err(unavailable());
	}
	Ok(row)
}

/// Starts an upload of `length` bytes. Tenant storage is checked for each part
/// as it arrives, where identical content already stored counts once; a check
/// of the declared length here could not know that.
pub(crate) async fn create(
	access: &mut Access,
	length: u64,
	metadata: Metadata,
	expiry_seconds: u64,
) -> Result<Upload> {
	let tenant = access.identity.tenant.clone();
	let id = Uuid::new_v4();
	let now = Utc::now();
	let expires_at = expiry(expiry_seconds);
	db::insert(
		access.tx.as_mut(),
		UPLOADS,
		[
			"id",
			"tenant",
			"owner",
			"length",
			"received",
			"filename",
			"media_type",
			"sha256",
			"created_at",
			"expires_at",
		],
		[
			id.into(),
			tenant.into(),
			access.identity.subject.clone().into(),
			(length as i64).into(),
			0_i64.into(),
			metadata.filename.into(),
			metadata.media_type.into(),
			metadata.sha256.into(),
			now.into(),
			expires_at.into(),
		],
	)
	.await?;
	Ok(Upload {
		id,
		length,
		received: 0,
		expires_at,
		assembled: false,
	})
}

pub(crate) async fn status(access: &mut Access, id: Uuid) -> Result<Upload> {
	Ok(Upload::from(&load(access, id).await?))
}

/// Appends `body` at `offset`. The part is committed before assembly starts,
/// so a failed assembly never loses received bytes: it runs again when the
/// upload is taken.
pub(crate) async fn append(
	store: &Store,
	mut access: Access,
	id: Uuid,
	offset: u64,
	body: &[u8],
	expiry_seconds: u64,
) -> Result<Upload> {
	if body.len() > multipart::PATCH_BYTES {
		return Err(Error::Invalid("UPLOAD_PART_LIMIT".into()));
	}
	let mut sealed = None;
	let result = async {
		let row = load(&mut access, id).await?;
		let end = multipart::append(row.received as u64, row.length as u64, offset, body.len())
			.map_err(|refusal| match refusal {
				AppendRefusal::OffsetMismatch { expected } => {
					Error::Conflict(format!("UPLOAD_OFFSET_MISMATCH: expected {expected}"))
				}
				AppendRefusal::PastLength { length } => {
					Error::Invalid(format!("UPLOAD_PAST_LENGTH: the upload is {length} bytes"))
				}
			})?;
		let tenant = access.identity.tenant.clone();
		let expires_at = expiry(expiry_seconds);
		if !body.is_empty() {
			let mut pending = store
				.capabilities
				.begin_object_for(
					access.tx.native_mut(),
					&tenant,
					None,
					"upload_part",
					body.len() as u64,
					false,
				)
				.await?;
			pending.write_block(body).await?;
			let object = sealed.insert(pending.seal(None).await?);
			db::insert(
				access.tx.as_mut(),
				PARTS,
				["id", "tenant", "upload_id", "offset", "size", "digest"],
				[
					Uuid::new_v4().into(),
					tenant.clone().into(),
					id.into(),
					(offset as i64).into(),
					(body.len() as i64).into(),
					object.digest().to_owned().into(),
				],
			)
			.await?;
			db::update(
				access.tx.as_mut(),
				&tenant,
				id,
				[
					("received", Expr::value(end as i64).into()),
					("expires_at", Expr::value(expires_at).into()),
				],
			)
			.await?;
		}
		let mut upload = Upload::from(&row);
		upload.received = end;
		if !body.is_empty() {
			upload.expires_at = expires_at;
		}
		Ok(upload)
	}
	.await;
	// Keep the part's reservation until the row naming its blob commits.
	let result = access.finish(result).await;
	drop(sealed);
	result
}

/// Removes an upload and its parts (tus termination). Their blobs are
/// collected once nothing else names them.
pub(crate) async fn terminate(access: &mut Access, id: Uuid) -> Result<()> {
	load(access, id).await?;
	let tenant = access.identity.tenant.clone();
	db::delete(
		access.tx.as_mut(),
		UPLOADS,
		&tenant,
		col("id").eq(Expr::value(id)).into(),
	)
	.await
}

struct PartCopy<'a> {
	blobs: &'a dyn BlobStore,
	tenant: &'a str,
	pending: &'a mut crate::apps::execution::repositories::capability_objects::PendingObject,
}

#[async_trait::async_trait]
impl multipart::Assembly for PartCopy<'_> {
	type Part = String;

	async fn copy(&mut self, digest: String) -> aidash_application::Result<u64> {
		let unavailable = || aidash_application::Error::Conflict("UPLOAD_PART_UNAVAILABLE".into());
		let digest = digest.parse().map_err(|_| unavailable())?;
		let mut reader = self
			.blobs
			.get(self.tenant, digest, None)
			.await?
			.ok_or_else(unavailable)?;
		let mut buffer = vec![0; COPY_BYTES];
		let mut copied = 0_u64;
		loop {
			let read = reader
				.read(&mut buffer)
				.await
				.map_err(|error| aidash_application::Error::External(error.to_string()))?;
			if read == 0 {
				return Ok(copied);
			}
			self.pending.write_block(&buffer[..read]).await?;
			copied += read as u64;
		}
	}
}

/// How an assembly ended.
enum Assembled {
	Verified(Row),
	/// The bytes do not have the digest the upload was created with. The
	/// upload is removed: sending the same parts again cannot fix it.
	DigestMismatch,
}

/// Assembles a fully received upload once; later calls find it assembled.
/// Each call opens its own authority, so assembly commits independently of
/// the request that triggered it.
pub(crate) async fn assemble(store: &Store, access: Access, id: Uuid) -> Result<Upload> {
	let mut access = access;
	let mut sealed = None;
	let result = async {
		let row = load(&mut access, id).await?;
		if row.digest.is_some() || row.claim.is_some() {
			return Ok(Assembled::Verified(row));
		}
		if row.received != row.length {
			return Err(Error::Conflict("UPLOAD_INCOMPLETE".into()));
		}
		let tenant = access.identity.tenant.clone();
		store
			.capabilities
			.serialize_assembly(access.tx.native_mut(), &tenant)
			.await?;
		let parts = db::parts(access.tx.as_mut(), &tenant, id).await?;
		let blobs = store.capabilities.blob_store().await?;
		// The parts already count against Tenant storage, and the whole
		// replaces them. Only the parts' blobs that nothing else names are
		// freed when they go, so only those are credited: a whole made of
		// repeated parts, or of copies of blobs the Tenant already holds,
		// still has to fit. A near-full Tenant is not refused for the bytes
		// it briefly holds twice while assembling, and a whole the Tenant
		// already stores (such as a one-part upload) adds nothing.
		let stored = db::blob_exists(access.tx.as_mut(), &tenant, &row.sha256).await?;
		let freed = db::freed_by_parts(access.tx.as_mut(), &tenant, id)
			.await?
			.into_iter()
			.map(|part| (part.digest, part.size as u64))
			.collect::<std::collections::BTreeMap<_, _>>()
			.values()
			.sum::<u64>();
		store
			.capabilities
			.check_capacity(
				&store.pool,
				&tenant,
				if stored {
					0
				} else {
					(row.length as u64).saturating_sub(freed)
				},
			)
			.await?;
		let mut pending = store
			.capabilities
			.begin_object_for(
				access.tx.native_mut(),
				&tenant,
				None,
				"upload",
				row.length as u64,
				true,
			)
			.await?;
		multipart::assemble(
			&mut PartCopy {
				blobs: blobs.as_ref(),
				tenant: &tenant,
				pending: &mut pending,
			},
			parts
				.into_iter()
				.map(|part| {
					(
						Span {
							offset: part.offset as u64,
							size: part.size as u64,
						},
						part.digest,
					)
				})
				.collect(),
		)
		.await?;
		let object = match pending.seal(Some(&row.sha256)).await {
			Ok(object) => sealed.insert(object),
			Err(Error::Conflict(code)) if code == "OBJECT_INTEGRITY" => {
				db::delete(
					access.tx.as_mut(),
					UPLOADS,
					&tenant,
					col("id").eq(Expr::value(id)).into(),
				)
				.await?;
				return Ok(Assembled::DigestMismatch);
			}
			Err(error) => return Err(error),
		};
		let digest = object.digest().to_owned();
		db::update(
			access.tx.as_mut(),
			&tenant,
			id,
			[("digest", Expr::value(digest.clone()).into())],
		)
		.await?;
		db::delete(
			access.tx.as_mut(),
			PARTS,
			&tenant,
			col("upload_id").eq(Expr::value(id)).into(),
		)
		.await?;
		Ok(Assembled::Verified(Row {
			digest: Some(digest),
			..row
		}))
	}
	.await;
	// Keep the whole's reservation until the row naming its blob commits.
	let result = access.finish(result).await;
	drop(sealed);
	match result? {
		Assembled::Verified(row) => Ok(Upload::from(&row)),
		Assembled::DigestMismatch => Err(Error::Unprocessable(
			"UPLOAD_DIGEST_MISMATCH: the received bytes do not have the sha256 the upload was \
			 created with; start the upload again"
				.into(),
		)),
	}
}

/// The person's assembled upload, locked until the caller's transaction ends,
/// as a consumer takes it.
pub(crate) async fn uploaded(store: &Store, access: &mut Access, id: Uuid) -> Result<UploadedFile> {
	let row = load(access, id).await?;
	let claim = row
		.claim
		.as_deref()
		.map(serde_json::from_str::<Value>)
		.transpose()?;
	if claim.is_some() {
		// A taken upload answers a replay from its claim; its bytes now
		// belong to what took them.
		return Ok(UploadedFile {
			id: row.id,
			filename: row.filename,
			media_type: row.media_type,
			size: row.length as u64,
			digest: String::new(),
			prefix: Vec::new(),
			claim,
		});
	}
	let digest = row
		.digest
		.clone()
		.ok_or_else(|| Error::Conflict("UPLOAD_INCOMPLETE".into()))?;
	let length = row.length as u64;
	let end = length.min(SNIFF_BYTES as u64);
	let mut prefix = Vec::new();
	if end > 0 {
		let reader = store
			.capabilities
			.blob_store()
			.await?
			.get(
				&access.identity.tenant,
				digest
					.parse()
					.map_err(|_| Error::Conflict("OBJECT_INTEGRITY".into()))?,
				Some(0..end),
			)
			.await?
			.ok_or_else(unavailable)?;
		reader.take(end).read_to_end(&mut prefix).await?;
	}
	Ok(UploadedFile {
		id: row.id,
		filename: row.filename,
		media_type: row.media_type,
		size: length,
		digest,
		prefix,
		claim,
	})
}

/// Records that a consumer took the upload. A second consumer is refused.
/// The row stops naming its blob, so the blob lives exactly as long as what
/// took it does; the row stays until it expires to answer replays.
pub(crate) async fn claim(access: &mut Access, id: Uuid, claim: &Value) -> Result<()> {
	let row = load(access, id).await?;
	if row.digest.is_none() {
		return Err(Error::Conflict("UPLOAD_INCOMPLETE".into()));
	}
	if row.claim.is_some() {
		return Err(Error::Conflict("UPLOAD_CLAIMED".into()));
	}
	let tenant = access.identity.tenant.clone();
	db::update(
		access.tx.as_mut(),
		&tenant,
		id,
		[
			("claim", Expr::value(claim.to_string()).into()),
			("digest", Expr::value(Option::<String>::None).into()),
		],
	)
	.await
}

/// Takes the upload's bytes as a new object of `kind` and records the claim,
/// in the caller's transaction. Returns the object id and digest.
pub(crate) async fn adopt(
	store: &Store,
	access: &mut Access,
	id: Uuid,
	kind: &str,
	claim_value: &Value,
) -> Result<(Uuid, String)> {
	let row = load(access, id).await?;
	if row.claim.is_some() {
		return Err(Error::Conflict("UPLOAD_CLAIMED".into()));
	}
	let digest = row
		.digest
		.ok_or_else(|| Error::Conflict("UPLOAD_INCOMPLETE".into()))?;
	let tenant = access.identity.tenant.clone();
	// The object names the blob before the claim lets go of it.
	let object = store
		.capabilities
		.adopt_blob(
			access.tx.as_mut(),
			&tenant,
			kind,
			&digest,
			row.length as u64,
		)
		.await?;
	claim(access, id, claim_value).await?;
	Ok((object, digest))
}
