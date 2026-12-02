//! Return eligible upper entries to the current Space Base at Task completion.
use super::{
	snapshot::{Entry, Snapshot},
	*,
};
use crate::database::native::Transaction;
use aidash_domain::scratch::fold::FoldIgnores;
use aidash_domain::{
	Task,
	capabilities::Digest,
	merge::{self, ContentLoader, Resolution},
};
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, io::Cursor};
use tokio::io::AsyncReadExt as _;

pub(super) type Files = BTreeMap<String, Digest>;
use aidash_domain::scratch::fold::{
	FoldScope, MAX_BYTES, exceeds_limit, file_directory_conflict, regenerable,
};

pub(super) async fn load_base(
	store: &Store,
	tenant: &str,
	digest: &str,
	size: u64,
) -> Result<Files> {
	let blobs = store.capabilities.blob_store().await?;
	let manifest = aidash_application::scratch::space_base::read_manifest(
		blobs.as_ref(),
		tenant,
		digest
			.parse()
			.map_err(|_| Error::Invalid("invalid Space Base digest".into()))?,
		size,
	)
	.await?;
	Ok(manifest.files().map(|(p, d)| (p.to_owned(), d)).collect())
}

pub(super) async fn blob(
	store: &Store,
	tenant: &str,
	digest: Digest,
	limit: u64,
) -> Result<Vec<u8>> {
	let store = store.capabilities.blob_store().await?;
	let mut bytes = Vec::new();
	store
		.get(tenant, digest, None)
		.await?
		.ok_or_else(|| Error::NotFound("missing Fold content".into()))?
		.take(limit + 1)
		.read_to_end(&mut bytes)
		.await?;
	if bytes.len() as u64 > limit {
		return Err(Error::Invalid("Fold input exceeds its size limit".into()));
	}
	if Digest::from_bytes(Sha256::digest(&bytes).into()) != digest {
		return Err(Error::Conflict("Task Layer content digest mismatch".into()));
	}
	Ok(bytes)
}

pub(super) struct Loaded(pub(super) BTreeMap<String, Vec<u8>>);
impl ContentLoader for Loaded {
	type Error = Error;
	fn load(&self, digest: &str) -> Result<&[u8]> {
		self.0
			.get(digest)
			.map(Vec::as_slice)
			.ok_or_else(|| Error::NotFound("missing Fold merge input".into()))
	}
}

fn work_path(path: &str) -> Option<&str> {
	if path == "work" {
		Some("")
	} else {
		path.strip_prefix("work/")
	}
}

fn hidden(entries: &BTreeMap<String, Entry>, path: &str) -> bool {
	if matches!(
		entries.get(""),
		Some(Entry::Opaque | Entry::Deleted | Entry::Unsupported | Entry::File { .. })
	) {
		return true;
	}
	path.match_indices('/').any(|(i, _)| {
		matches!(
			entries.get(&path[..i]),
			Some(Entry::Opaque | Entry::Deleted | Entry::Unsupported | Entry::File { .. })
		)
	})
}

async fn ignore_rules(
	store: &Store,
	tenant: &str,
	snapshot: &Snapshot,
	ancestor: &Files,
	entries: &BTreeMap<String, Entry>,
	thread: &str,
) -> Result<FoldIgnores> {
	let mut rules = FoldIgnores::default();
	let names: std::collections::BTreeSet<_> = ancestor
		.keys()
		.chain(entries.keys())
		.filter(|p| p.starts_with(thread) && p.ends_with("/.gitignore") && !regenerable(p))
		.collect();
	for path in names {
		let bytes = match entries.get(path) {
			Some(Entry::File { offset, size }) if *size <= 1 << 20 => {
				let (_, mut f) = snapshot.file(*offset, *size).await?;
				let mut bytes = Vec::new();
				f.read_to_end(&mut bytes).await?;
				bytes
			}
			Some(Entry::File { .. }) => {
				return Err(Error::Invalid("Task .gitignore exceeds 1 MiB".into()));
			}
			None if !hidden(entries, path) => blob(store, tenant, ancestor[path], 1 << 20).await?,
			_ => continue,
		};
		let (dir, _) = path.rsplit_once('/').unwrap();
		rules
			.add(dir, &bytes)
			.map_err(|e| Error::Invalid(e.to_string()))?;
	}
	Ok(rules)
}

fn changes(
	scope: &FoldScope,
	ancestor: &Files,
	entries: &BTreeMap<String, Entry>,
	rules: &FoldIgnores,
) -> BTreeMap<String, Entry> {
	let mut changes = BTreeMap::new();
	for path in ancestor.keys().filter(|p| {
		scope.includes(p)
			&& hidden(entries, p)
			&& !p
				.match_indices('/')
				.any(|(i, _)| matches!(entries.get(&p[..i]), Some(Entry::Unsupported)))
	}) {
		changes.insert(path.clone(), Entry::Deleted);
	}
	for (p, e) in entries.iter().filter(|(p, _)| scope.includes(p)) {
		match e {
			Entry::Directory | Entry::Opaque if !ancestor.contains_key(p) => {
				changes.remove(p);
			}
			Entry::Directory | Entry::Opaque => {
				changes.insert(p.clone(), Entry::Deleted);
			}
			_ => {
				changes.insert(p.clone(), *e);
			}
		}
	}
	changes.retain(|p, _| !rules.ignored(p));
	changes
}

async fn apply(
	store: &Store,
	tx: &mut Transaction,
	task: &Task,
	tenant: &str,
	snapshot: &Snapshot,
	report: &mut String,
) -> Result<()> {
	let binding = &snapshot.binding;
	let members: BTreeMap<_, _> = snapshot
		.members()
		.await?
		.into_iter()
		.filter_map(|(path, member)| work_path(&path).map(|p| (p.to_owned(), member)))
		.collect();
	let entries: BTreeMap<_, _> = members.iter().map(|(p, m)| (p.clone(), m.entry)).collect();
	let ancestor = load_base(
		store,
		tenant,
		&binding.base_manifest,
		binding.manifest_bytes,
	)
	.await?;
	use reinhardt::query::{
		Expr, ExprTrait as _, PostgresQueryBuilder, Query, QueryStatementBuilder as _,
	};
	let agents = crate::database::native::query_scalar::<String>(
		&Query::select()
			.distinct()
			.column("agent_id")
			.from("task_executions")
			.and_where(Expr::col("task_id").eq(Expr::value(task.id)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_all(&mut **tx)
	.await?;
	let scope = FoldScope::new(
		task.thread_id,
		task.started_by_duty,
		agents.iter().map(String::as_str),
	);
	let rules = match ignore_rules(
		store,
		tenant,
		snapshot,
		&ancestor,
		&entries,
		&scope.thread_directory,
	)
	.await
	{
		Ok(rules) => rules,
		Err(Error::Invalid(reason)) => {
			lock_generation(&mut **tx, tenant, binding.fence).await?;
			report.push_str(&format!(
				"\nTask Layer retained: .gitignore could not be evaluated ({reason})."
			));
			return Ok(());
		}
		Err(error) => return Err(error),
	};
	let changes = changes(&scope, &ancestor, &entries, &rules);
	let bytes = changes.values().fold(0u64, |n, e| match e {
		Entry::File { size, .. } => n.saturating_add(*size),
		_ => n,
	});
	lock_space(&mut **tx, tenant, binding.scratch_space_id).await?;
	lock_generation(&mut **tx, tenant, binding.fence).await?;
	if exceeds_limit(bytes, changes.len()) {
		report.push_str("\n\nTask Layer Fold exceeded 2 GiB or 50,000 files. Publish to the Drive or use the Shared Directory instead.");
		return Ok(());
	}
	let prior = base(store, tx, tenant, binding.scratch_space_id).await?;
	let mut current = if task.parent_id.is_some() {
		ancestor.clone()
	} else {
		load_base(store, tenant, &prior.digest, prior.manifest_bytes as u64).await?
	};
	let mut accepted = BTreeMap::new();
	// Apply deletions before file/directory replacements.
	let mut changes: Vec<_> = changes.into_iter().collect();
	changes.sort_by_key(|(_, e)| !matches!(e, Entry::Deleted));
	for (p, entry) in changes {
		if aidash_domain::registry::rules::validate_path(&p).is_err() {
			report.push_str(&format!("\nFold conflict: {p:?} (invalid_path)"));
			continue;
		}
		let base = ancestor.get(&p).copied();
		let theirs = current.get(&p).copied();
		let mut input = None;
		let ours = match entry {
			Entry::File { offset, size } => {
				if file_directory_conflict(&current, &p) {
					report.push_str(&format!("\nFold conflict: {p} (file_directory)"));
					continue;
				}
				if scope.plugin_data(&p)
					&& size > aidash_domain::agent_plugin::stdio_session::MAX_PACKED_DATA_BYTES
				{
					report.push_str(&format!("\nFold conflict: {p} (plugin_data_too_large)"));
					continue;
				}
				let (d, mut f) = snapshot.file(offset, size).await?;
				if scope.plugin_data(&p) {
					let mut bytes = Vec::new();
					f.read_to_end(&mut bytes).await?;
					if aidash_domain::agent_plugin::stdio_session::unpack_data(&bytes).is_none() {
						report.push_str(&format!("\nFold conflict: {p} (invalid_plugin_data)"));
						continue;
					}
					use tokio::io::AsyncSeekExt as _;
					f.rewind().await?;
				}
				input = Some((size, f));
				Some(d)
			}
			Entry::Deleted => None,
			_ => {
				report.push_str(&format!("\nFold conflict: {p} (unsupported_file_type)"));
				continue;
			}
		};
		let mut loaded = Loaded(BTreeMap::new());
		let last_writer = p.starts_with("shared/") || scope.plugin_data(&p);
		if !last_writer
			&& base != ours
			&& theirs != base
			&& ours != theirs
			&& let (Some(b), Some(o), Some(t)) = (base, ours, theirs)
		{
			for d in [b, t] {
				loaded
					.0
					.insert(d.to_string(), blob(store, tenant, d, MAX_BYTES).await?);
			}
			let (_, file) = input.as_mut().unwrap();
			let mut bytes = Vec::new();
			file.read_to_end(&mut bytes).await?;
			loaded.0.insert(o.to_string(), bytes);
		}
		let result = if last_writer {
			Resolution::TakeOurs
		} else {
			merge::merge_path(
				&p,
				base.map(|d| d.to_string()).as_deref(),
				ours.map(|d| d.to_string()).as_deref(),
				theirs.map(|d| d.to_string()).as_deref(),
				None,
				&loaded,
			)?
		};
		if !matches!(result, Resolution::Conflict(_)) {
			accepted.insert(
				p.clone(),
				serde_json::json!({
					"digest":ours.map(|d|d.to_string()),
					"ctime_ns":members.get(&p).and_then(|m|m.metadata["ctime_ns"].as_i64()),
				}),
			);
		}
		match result {
			Resolution::TakeOurs => {
				if let (Some(d), Some((size, file))) = (ours, input) {
					bases::store_content(store, tx, tenant, d, size, Box::pin(file)).await?;
					current.insert(p, d);
				} else {
					current.remove(&p);
				}
			}
			Resolution::Merged(bytes) => {
				let d = Digest::from_bytes(Sha256::digest(&bytes).into());
				bases::store_content(
					store,
					tx,
					tenant,
					d,
					bytes.len() as u64,
					Box::pin(Cursor::new(bytes)),
				)
				.await?;
				current.insert(p, d);
			}
			Resolution::Conflict(c) => {
				report.push_str(&format!(
					"\nFold conflict: {p} ({})",
					serde_json::to_value(c.kind)?.as_str().unwrap()
				));
			}
			_ => {}
		}
	}
	let manifest = SpaceBaseManifest::new(current)?;
	let mut layer = TaskLayer::objects()
		.filter(TaskLayer::field_id().eq(binding.layer_id))
		.select_for_update()
		.all_with_executor(&mut **tx)
		.await
		.map_err(DbError::from)?
		.pop()
		.ok_or(Error::Forbidden)?;
	if task.parent_id.is_some() {
		let version = bases::version(
			store,
			tx,
			tenant,
			binding.scratch_space_id,
			&manifest,
			false,
		)
		.await?;
		layer.result_version_id = Some(version.id);
		layer.last_active_at = Utc::now();
	} else {
		bases::replace(
			store,
			tx,
			tenant,
			binding.scratch_space_id,
			Some(prior),
			&manifest,
		)
		.await?;
	}
	layer.cleanup_receipt = Some(reinhardt::db::orm::Json(serde_json::to_value(accepted)?));
	TaskLayer::objects()
		.save_with_executor(&mut **tx, &layer)
		.await
		.map_err(DbError::from)?;
	Ok(())
}

pub(crate) async fn complete(
	store: &Store,
	tx: &mut Transaction,
	task: &Task,
	report: &mut String,
) -> Result<()> {
	if remote(store, tx, task.id).await? {
		return Ok(());
	}
	let Some(pod) = TaskPod::objects()
		.filter(TaskPod::field_task_id().eq(Some(task.id)))
		.all_with_executor(&mut **tx)
		.await
		.map_err(DbError::from)?
		.pop()
	else {
		return Ok(());
	};
	let binding = pinned_placement(&mut **tx, &pod).await?;
	let snapshot = Snapshot {
		runner: crate::bootstrap::operation_runner(store)?,
		binding,
		id: Uuid::new_v4(),
	};
	let result = apply(store, tx, task, &pod.tenant, &snapshot, report).await;
	let release = snapshot.release().await;
	result.and(release)
}

/// Build the private work manifest over the parent's pinned ancestor. New Tasks
/// reference this detached version and never promote it to current for the Space.
pub(super) async fn child_base(
	store: &Store,
	tx: &mut Transaction,
	tenant: &str,
	space: Uuid,
	task: Uuid,
	base: SpaceBaseVersion,
) -> Result<(Uuid, SpaceBaseVersion, Option<SpaceBaseVersion>)> {
	use reinhardt::query::{
		Expr, ExprTrait as _, PostgresQueryBuilder, Query, QueryStatementBuilder as _,
	};
	let parent = crate::database::native::query_scalar::<Option<Uuid>>(
		&Query::select()
			.column("parent_id")
			.from("tasks")
			.and_where(Expr::col("id").eq(Expr::value(task)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **tx)
	.await?
	.flatten();
	let Some(parent) = parent else {
		return Ok((base.id, base, None));
	};
	if remote(store, tx, task).await? {
		return Ok((base.id, base, None));
	}
	let Some(pod) = TaskPod::objects()
		.filter(TaskPod::field_scratch_space_id().eq(space))
		.filter(TaskPod::field_task_id().eq(Some(parent)))
		.all_with_executor(&mut **tx)
		.await
		.map_err(DbError::from)?
		.pop()
	else {
		return Ok((base.id, base, None));
	};
	let parent_layer = TaskLayer::objects()
		.filter(TaskLayer::field_id().eq(pod.layer_id.ok_or(Error::Forbidden)?))
		.all_with_executor(&mut **tx)
		.await
		.map_err(DbError::from)?
		.pop()
		.ok_or(Error::Forbidden)?;
	let space_ancestor = parent_layer
		.space_ancestor_id
		.unwrap_or(parent_layer.base_version_id);
	let binding = pinned_placement(&mut **tx, &pod).await?;
	let snapshot = Snapshot {
		runner: crate::bootstrap::operation_runner(store)?,
		binding,
		id: Uuid::new_v4(),
	};
	let result = capture_parent(store, tx, tenant, &snapshot).await;
	let release = snapshot.release().await;
	let (work, inherited) = result?;
	release?;
	lock_generation(&mut **tx, tenant, snapshot.binding.fence).await?;
	Ok((
		space_ancestor,
		bases::version(
			store,
			tx,
			tenant,
			space,
			&SpaceBaseManifest::new(work)?,
			false,
		)
		.await?,
		Some(inherited),
	))
}

async fn capture_parent(
	store: &Store,
	tx: &mut Transaction,
	tenant: &str,
	snapshot: &Snapshot,
) -> Result<(Files, SpaceBaseVersion)> {
	use serde_json::Value;
	let b = &snapshot.binding;
	let mut work = load_base(store, tenant, &b.base_manifest, b.manifest_bytes).await?;
	let mut layout: BTreeMap<String, Value> = BTreeMap::new();
	if let Some(inherited) = &b.inherited {
		let members = load_base(store, tenant, &inherited.digest, inherited.manifest_bytes).await?;
		let id = members
			.get("layout.json")
			.ok_or_else(|| Error::Invalid("missing child snapshot layout".into()))?;
		layout = serde_json::from_slice(&blob(store, tenant, *id, MAX_BYTES).await?)?;
	}
	let members = snapshot.members().await?;
	let entries: BTreeMap<_, _> = members.iter().map(|(p, m)| (p.clone(), m.entry)).collect();
	layout.retain(|p, _| !hidden(&entries, p) && !entries.contains_key(p));
	work.retain(|p, _| {
		let key = format!("work/{p}");
		!hidden(&entries, &key) && !entries.contains_key(&key)
	});
	for (p, member) in members {
		aidash_domain::registry::rules::validate_path(&p)?;
		let mut meta = member.metadata;
		let kind = match member.entry {
			Entry::File { offset, size } => {
				let (d, f) = snapshot.file(offset, size).await?;
				bases::store_content(store, tx, tenant, d, size, Box::pin(f)).await?;
				meta["digest"] = serde_json::json!(d.to_string());
				if let Some(path) = p.strip_prefix("work/") {
					work.insert(path.to_string(), d);
				}
				"file"
			}
			Entry::Directory => "directory",
			Entry::Opaque => "opaque",
			Entry::Deleted => "deleted",
			Entry::Unsupported if meta["symlink"].is_string() => "symlink",
			Entry::Unsupported if meta["fifo"] == true => "fifo",
			Entry::Unsupported => {
				return Err(Error::Conflict(format!(
					"Child snapshot cannot represent {p}"
				)));
			}
		};
		meta["kind"] = serde_json::json!(kind);
		layout.insert(p, meta);
	}
	let mut objects = Files::new();
	for member in layout.values() {
		if let Some(d) = member["digest"].as_str() {
			objects.insert(
				format!("files/{d}"),
				d.parse()
					.map_err(|_| Error::Invalid("invalid inherited blob digest".into()))?,
			);
		}
	}
	let bytes = serde_json::to_vec(&layout)?;
	let d = Digest::from_bytes(Sha256::digest(&bytes).into());
	bases::store_content(
		store,
		tx,
		tenant,
		d,
		bytes.len() as u64,
		Box::pin(Cursor::new(bytes)),
	)
	.await?;
	objects.insert("layout.json".into(), d);
	let inherited = bases::version(
		store,
		tx,
		tenant,
		b.scratch_space_id,
		&SpaceBaseManifest::new(objects)?,
		false,
	)
	.await?;
	Ok((work, inherited))
}

pub(super) async fn effective_work(
	store: &Store,
	tx: &mut Transaction,
	tenant: &str,
	snapshot: &Snapshot,
) -> Result<(Files, std::collections::BTreeSet<String>)> {
	let binding = &snapshot.binding;
	let mut files = load_base(
		store,
		tenant,
		&binding.base_manifest,
		binding.manifest_bytes,
	)
	.await?;
	let entries: BTreeMap<_, _> = snapshot
		.entries()
		.await?
		.into_iter()
		.filter_map(|(p, e)| work_path(&p).map(|p| (p.to_owned(), e)))
		.collect();
	let mut special = std::collections::BTreeSet::new();
	if let Some(inherited) = &binding.inherited {
		let manifest =
			load_base(store, tenant, &inherited.digest, inherited.manifest_bytes).await?;
		let layout = manifest
			.get("layout.json")
			.ok_or_else(|| Error::Invalid("missing child snapshot layout".into()))?;
		let meta: BTreeMap<String, serde_json::Value> =
			serde_json::from_slice(&blob(store, tenant, *layout, MAX_BYTES).await?)?;
		for (path, item) in meta {
			if let Some(p) = work_path(&path)
				&& !entries.contains_key(p)
				&& !hidden(&entries, p)
				&& matches!(
					item["kind"].as_str(),
					Some("opaque" | "symlink" | "fifo" | "deleted")
				) {
				special.insert(p.to_owned());
			}
		}
	}
	special.extend(
		entries
			.iter()
			.filter(|(_, e)| matches!(e, Entry::Unsupported | Entry::Opaque | Entry::Deleted))
			.map(|(p, _)| p.clone()),
	);
	files.retain(|p, _| !hidden(&entries, p) && !entries.contains_key(p));
	for (p, entry) in entries {
		if let Entry::File { offset, size } = entry {
			aidash_domain::registry::rules::validate_path(&p)?;
			let (digest, input) = snapshot.file(offset, size).await?;
			bases::store_content(store, tx, tenant, digest, size, Box::pin(input)).await?;
			files.insert(p, digest);
		}
	}
	Ok((files, special))
}

async fn remote(store: &Store, tx: &mut Transaction, task: Uuid) -> Result<bool> {
	use reinhardt::query::{
		Expr, ExprTrait as _, JoinType, PostgresQueryBuilder, Query, QueryStatementBuilder as _,
	};
	let Some(node) =
		crate::apps::federation::remote::models::Delegation::node_for_task(&mut **tx, task).await?
	else {
		return Ok(false);
	};
	let thread_node = crate::database::native::query_scalar::<String>(
		&Query::select()
			.column(("threads", "node"))
			.from("tasks")
			.join(
				JoinType::InnerJoin,
				"threads",
				Expr::col(("threads", "id")).equals(("tasks", "thread_id")),
			)
			.and_where(Expr::col(("tasks", "id")).eq(Expr::value(task)))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(&mut **tx)
	.await?;
	Ok(!aidash_domain::nodes::is_home(
		&node,
		store.deployment.as_str(),
		&thread_node,
	))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn nested_ignores_and_whiteouts_only_remove_owned_files() {
		let thread = Uuid::new_v4();
		let scope = FoldScope::new(thread, None, std::iter::empty());
		let dir = format!("threads/{thread}");
		let old = Digest::from_bytes([1; 32]);
		let ancestor = Files::from([
			(format!("{dir}/removed/file"), old),
			(format!("{dir}/link/prior"), old),
			("shared/prior".into(), old),
		]);
		let file = Entry::File {
			offset: 0,
			size: 10,
		};
		let entries = BTreeMap::from([
			(format!("{dir}/removed"), Entry::Deleted),
			(format!("{dir}/link"), Entry::Unsupported),
			(format!("{dir}/ignored.log"), file),
			(format!("{dir}/sub/accepted.log"), file),
			(format!("{dir}/sub/ignored.log"), file),
			("shared/prior".into(), Entry::Deleted),
			("shared/target/item".into(), file),
			("etc/service".into(), file),
		]);
		let mut rules = FoldIgnores::default();
		rules.add(&dir, b"*.log").unwrap();
		rules.add(&format!("{dir}/sub"), b"!accepted.log").unwrap();
		let selected = changes(&scope, &ancestor, &entries, &rules);
		assert!(matches!(
			selected.get(&format!("{dir}/removed/file")),
			Some(Entry::Deleted)
		));
		assert!(matches!(selected.get("shared/prior"), Some(Entry::Deleted)));
		assert!(selected.contains_key(&format!("{dir}/sub/accepted.log")));
		for excluded in [
			format!("{dir}/link/prior"),
			format!("{dir}/ignored.log"),
			format!("{dir}/sub/ignored.log"),
			"shared/target/item".into(),
			"etc/service".into(),
		] {
			assert!(!selected.contains_key(&excluded), "{excluded}");
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn opaque_work_root_folds_only_owned_missing_paths_as_deletions() {
		let thread = Uuid::new_v4();
		let scope = FoldScope::new(thread, None, std::iter::empty());
		let owned = format!("threads/{thread}/removed");
		let digest = Digest::from_bytes([1; 32]);
		let ancestor = Files::from([(owned.clone(), digest), ("unrelated/config".into(), digest)]);
		let entries = BTreeMap::from([(work_path("work").unwrap().to_owned(), Entry::Opaque)]);
		let changed = changes(&scope, &ancestor, &entries, &FoldIgnores::default());
		assert_eq!(changed.len(), 1);
		assert!(matches!(changed.get(&owned), Some(Entry::Deleted)));
		assert!(work_path("work-old/entry").is_none());
	}
}
