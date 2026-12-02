//! Three-way resolution of content-addressed manifests shared by Drive and Fold.
use std::collections::{BTreeMap, BTreeSet};

mod formats;
mod sequence;
#[cfg(test)]
mod tests;

pub type Manifest = BTreeMap<String, String>;

/// Adapters supply verified bytes for a digest. A missing object is an adapter
/// error, distinct from absence of a path in a manifest.
pub trait ContentLoader {
	type Error;
	fn load(&self, digest: &str) -> Result<&[u8], Self::Error>;
}

#[derive(
	Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ConflictKind {
	BothModified,
	ModifyDelete,
	AddAdd,
	Binary,
	Lockfile,
	FormatParseFailure,
	CsvHeaderChanged,
	CsvCellChanged,
	NotebookMissingCellIds,
	NotebookOutputsChanged,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Resolution {
	Unchanged,
	TakeOurs,
	TakeTheirs,
	Identical,
	Merged(Vec<u8>),
	Conflict(Conflict),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Conflict {
	pub kind: ConflictKind,
	pub base: Option<String>,
	pub ours: Option<String>,
	pub theirs: Option<String>,
}

pub fn merge<L: ContentLoader>(
	base: &Manifest,
	ours: &Manifest,
	theirs: &Manifest,
	csv_keys: &BTreeMap<String, String>,
	loader: &L,
) -> Result<BTreeMap<String, Resolution>, L::Error> {
	base.keys()
		.chain(ours.keys())
		.chain(theirs.keys())
		.collect::<BTreeSet<_>>()
		.into_iter()
		.map(|path| {
			let digest = |m: &Manifest| m.get(path).cloned();
			let (b, o, t) = (digest(base), digest(ours), digest(theirs));
			let result = merge_path(
				path,
				b.as_deref(),
				o.as_deref(),
				t.as_deref(),
				csv_keys.get(path).map(String::as_str),
				loader,
			)?;
			Ok((path.clone(), result))
		})
		.collect()
}

pub fn merge_path<L: ContentLoader>(
	path: &str,
	base: Option<&str>,
	ours: Option<&str>,
	theirs: Option<&str>,
	csv_key: Option<&str>,
	loader: &L,
) -> Result<Resolution, L::Error> {
	use Resolution::*;
	if base == ours && base == theirs {
		return Ok(Unchanged);
	}
	if base == ours {
		return Ok(TakeTheirs);
	}
	if base == theirs {
		return Ok(TakeOurs);
	}
	if ours == theirs {
		return Ok(Identical);
	}
	let result = match (base, ours, theirs) {
		_ if matches!(
			path.rsplit('/').next(),
			Some(
				"Cargo.lock"
					| "package-lock.json"
					| "pnpm-lock.yaml"
					| "yarn.lock" | "poetry.lock"
					| "uv.lock" | "Gemfile.lock"
					| "composer.lock"
					| "go.sum"
			)
		) =>
		{
			Err(ConflictKind::Lockfile)
		}
		(None, Some(_), Some(_)) => Err(ConflictKind::AddAdd),
		(Some(b), Some(o), Some(t)) => formats::merge(
			path,
			[loader.load(b)?, loader.load(o)?, loader.load(t)?],
			csv_key,
		),
		_ => Err(ConflictKind::ModifyDelete),
	};
	Ok(match result {
		Ok(bytes) => Merged(bytes),
		Err(kind) => Conflict(self::Conflict {
			kind,
			base: base.map(str::to_owned),
			ours: ours.map(str::to_owned),
			theirs: theirs.map(str::to_owned),
		}),
	})
}
