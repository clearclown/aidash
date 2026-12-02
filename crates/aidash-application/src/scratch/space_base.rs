//! Store a Space Base as tenant-scoped, immutable blobs.
use crate::{Error, Result, ports::blob_store::BlobStore};
use aidash_domain::{capabilities::Digest, scratch::space_base::SpaceBaseManifest};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncReadExt as _;

pub async fn put_manifest(
	store: &dyn BlobStore,
	tenant: &str,
	manifest: &SpaceBaseManifest,
) -> Result<(Digest, u64)> {
	let bytes = manifest.canonical_bytes();
	let size = bytes.len() as u64;
	let digest = Digest::from_bytes(Sha256::digest(&bytes).into());
	store
		.put_if_absent(tenant, digest, size, Box::pin(std::io::Cursor::new(bytes)))
		.await?;
	Ok((digest, size))
}

pub async fn read_manifest(
	store: &dyn BlobStore,
	tenant: &str,
	digest: Digest,
	size: u64,
) -> Result<SpaceBaseManifest> {
	let reader = store
		.get(tenant, digest, None)
		.await?
		.ok_or_else(|| Error::NotFound("Space Base manifest".into()))?;
	let mut bytes = Vec::new();
	reader
		.take(size.saturating_add(1))
		.read_to_end(&mut bytes)
		.await
		.map_err(|e| Error::External(e.to_string()))?;
	if bytes.len() as u64 != size {
		return Err(Error::Invalid("Space Base manifest size mismatch".into()));
	}
	Ok(SpaceBaseManifest::read(&bytes, digest)?)
}
