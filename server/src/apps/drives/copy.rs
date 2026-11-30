//! `drive_copy`: a Drive file into the Run's Scratch Space (#1168 decision
//! 21). The copy is refused when someone who can read the Scratch Space could
//! not read the Drive file, and it streams in parts, so neither side holds the
//! whole file.
use super::{repository as db, transfer};
use crate::{Error, Result, authorization::access::Access, store::Store};
use aidash_domain::{Run, nodes::NodeName};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

/// The Scratch Space directory Drive copies land in, below its root.
pub(crate) const DESTINATION: &str = "shared/drive";

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Copy {
	/// Repeating a call with the same key returns its first result.
	pub idempotency_key: Uuid,
	/// The Drive file to copy. It lands at `/work/shared/drive/<path>`.
	pub drive: aidash_domain::drive::FileLocation,
}

/// Where a Drive file is copied to, relative to the Scratch Space root.
pub(crate) fn destination(path: &str) -> Result<String> {
	let path = format!("{DESTINATION}/{}", aidash_domain::drive::path(path)?);
	aidash_domain::registry::rules::validate_path(&path)?;
	Ok(path)
}

pub(super) async fn copy(
	store: &Store,
	access: &mut Access,
	run: &Run,
	input: Copy,
) -> Result<Value> {
	use crate::apps::{
		execution::{
			capabilities::sessions,
			repositories::{operations::pods, subnodes},
		},
		workspaces::repositories::scratch,
	};
	use aidash_application::{capabilities::pod::files, scratch::copy_would_disclose};

	let metadata = run.metadata();
	if metadata.phase.is_terminal() || run.control != aidash_domain::RunControl::Active {
		return Err(Error::Conflict("RUN_NOT_ACTIVE".into()));
	}
	subnodes::require_writable(access.tx.native_mut(), run.thread_id).await?;
	let (drive, grant) = db::drive(access, &NodeName::parse(&input.drive.node)?, false).await?;
	let entry = db::file(
		access,
		&drive,
		&grant,
		&input.drive.path,
		input.drive.version,
	)
	.await?;
	let pod = pods::settle_file_context(store, access, &metadata)
		.await?
		.ok_or_else(|| Error::Conflict("RUNTIME_UNAVAILABLE: no Execution Pod".into()))?;
	let space_id = Uuid::parse_str(pod.scratch_space_id()).map_err(|_| Error::Forbidden)?;
	let tenant = access.identity.tenant.clone();
	let space = scratch::read(&mut **access.tx, &tenant, space_id)
		.await?
		.ok_or(Error::Forbidden)?;
	// Everyone who can read the Scratch Space must be able to read the file.
	let Some(readers) = scratch::copy_audience(access, &space).await? else {
		return Ok(copy_would_disclose());
	};
	for subject in readers {
		if !access
			.snapshot
			.bundle
			.subjects
			.get(&subject)
			.is_some_and(|value| value.enabled)
		{
			continue;
		}
		let audit = access.audit;
		let mut reader = access.scratch_reader_view(subject).await?;
		reader.audit = false;
		let visible = db::source_visible(&mut reader, entry.id).await;
		drop(reader);
		access.audit = audit;
		match visible {
			Ok(true) => {}
			Ok(false) | Err(Error::NotFound(_) | Error::Forbidden) => {
				return Ok(copy_would_disclose());
			}
			Err(error) => return Err(error),
		}
	}
	let path = destination(&entry.file.path)?;
	let digest = crate::registry::digest(&json!([
		"drive_copy",
		run.id,
		entry.id,
		path,
		entry.file.digest
	]));
	if let Some(cached) = sessions::cached(access, input.idempotency_key, &digest).await? {
		return Ok(cached);
	}
	// A copy is a read of the Drive file.
	db::record_reads(access, run, [entry.id]).await?;
	let size =
		u64::try_from(entry.file.size).map_err(|_| Error::Conflict("OBJECT_INTEGRITY".into()))?;
	let reader = transfer::open(store, &grant, &entry, None).await?;
	let written = files::write_stream(&pod, &run.id.to_string(), &path, reader, size, None).await?;
	let value = json!({
		"status": "completed",
		"location": "scratch",
		"path": path,
		"size": written,
		"digest": entry.file.digest,
		"media_type": entry.file.media_type,
		"source": {"drive": {"node": drive.node, "path": entry.file.path, "version": entry.file.added_in_version}},
	});
	sessions::cache(access, input.idempotency_key, &digest, &value).await?;
	Ok(value)
}

#[cfg(test)]
mod tests;
