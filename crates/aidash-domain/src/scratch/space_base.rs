//! A Space Base version addresses the canonical manifest and immutable file blobs.
use crate::{Error, Result, capabilities::Digest};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpaceBaseManifest(BTreeMap<String, Digest>);

impl SpaceBaseManifest {
	pub fn new(files: BTreeMap<String, Digest>) -> Result<Self> {
		for path in files.keys() {
			crate::registry::rules::validate_path(path)?;
			if path
				.match_indices('/')
				.any(|(index, _)| files.contains_key(&path[..index]))
			{
				return Err(Error::Invalid(
					"Space Base path descends through a file".into(),
				));
			}
		}
		Ok(Self(files))
	}

	pub fn files(&self) -> impl Iterator<Item = (&str, Digest)> {
		self.0.iter().map(|(path, digest)| (path.as_str(), *digest))
	}

	pub fn canonical_bytes(&self) -> Vec<u8> {
		let paths: BTreeMap<_, _> = self.files().map(|(p, d)| (p, d.to_string())).collect();
		serde_json::to_vec(&paths).expect("string paths and hex digests are JSON strings")
	}

	pub fn read(bytes: &[u8], expected: Digest) -> Result<Self> {
		if Digest::from_bytes(Sha256::digest(bytes).into()) != expected {
			return Err(Error::Invalid("Space Base manifest digest mismatch".into()));
		}
		let values: BTreeMap<String, String> = serde_json::from_slice(bytes)
			.map_err(|_| Error::Invalid("invalid Space Base manifest".into()))?;
		let files = values
			.into_iter()
			.map(|(p, d)| {
				Ok((
					p,
					d.parse()
						.map_err(|_| Error::Invalid("invalid Space Base file digest".into()))?,
				))
			})
			.collect::<Result<_>>()?;
		let result = Self::new(files)?;
		if result.canonical_bytes() != bytes {
			return Err(Error::Invalid("noncanonical Space Base manifest".into()));
		}
		Ok(result)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn rejects_ambiguous_trees_and_noncanonical_versions() {
		let digest = Digest::from_bytes([0; 32]);
		for invalid in ["../outside", "/outside", "x//z", "x/z"] {
			assert!(
				SpaceBaseManifest::new(BTreeMap::from([
					("x".into(), digest),
					(invalid.into(), digest)
				]))
				.is_err()
			);
		}
		let manifest = SpaceBaseManifest::new(BTreeMap::from([("a/b".into(), digest)])).unwrap();
		let bytes = manifest.canonical_bytes();
		let expected = Digest::from_bytes(Sha256::digest(&bytes).into());
		assert_eq!(SpaceBaseManifest::read(&bytes, expected).unwrap(), manifest);
		let repeated = format!(r#"{{"a/b":"{digest}","a/b":"{digest}"}}"#);
		let repeated_id = Digest::from_bytes(Sha256::digest(repeated.as_bytes()).into());
		assert!(SpaceBaseManifest::read(repeated.as_bytes(), repeated_id).is_err());
	}
}
