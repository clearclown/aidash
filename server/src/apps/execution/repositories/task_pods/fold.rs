//! Return eligible upper entries to the current Space Base at Task completion.
use super::{
	snapshot::{Entry, Snapshot},
	*,
};
use crate::database::native::Transaction;
use aidash_domain::{
	Task,
	capabilities::Digest,
	merge::{self, ContentLoader, Resolution},
};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use sha2::{Digest as _, Sha256};
use std::{collections::BTreeMap, io::Cursor};
use tokio::io::AsyncReadExt as _;

pub(super) type Files = BTreeMap<String, Digest>;
const MAX_BYTES: u64 = 2 << 30;
const MAX_FILES: usize = 50_000;

fn regenerable(path: &str) -> bool {
	path.split('/').any(|p| {
		matches!(
			p,
			"node_modules" | "target" | ".venv" | "__pycache__" | "dist" | "build" | ".cache"
		)
	})
}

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

fn hidden(entries: &BTreeMap<String, Entry>, path: &str) -> bool {
	path.match_indices('/').any(|(i, _)| {
		matches!(
			entries.get(&path[..i]),
			Some(Entry::Opaque | Entry::Deleted | Entry::Unsupported | Entry::File { .. })
		)
	})
}

fn ignored(rules: &BTreeMap<String, Gitignore>, path: &str) -> bool {
	let parts: Vec<_> = path.split('/').collect();
	for end in 1..=parts.len() {
		let mut ignored = false;
		for start in 0..end {
			if let Some(matcher) = rules.get(&parts[..start].join("/")) {
				let matched = matcher.matched(parts[start..end].join("/"), end < parts.len());
				if !matched.is_none() {
					ignored = matched.is_ignore();
				}
			}
		}
		if ignored {
			return true;
		}
	}
	false
}

async fn ignore_rules(
	store: &Store,
	tenant: &str,
	snapshot: &Snapshot,
	ancestor: &Files,
	entries: &BTreeMap<String, Entry>,
	thread: &str,
) -> Result<BTreeMap<String, Gitignore>> {
	let mut rules = BTreeMap::new();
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
		let mut builder = GitignoreBuilder::new("");
		for line in String::from_utf8_lossy(&bytes).lines() {
			builder
				.add_line(None, line)
				.map_err(|e| Error::Invalid(e.to_string()))?;
		}
		let (dir, _) = path.rsplit_once('/').unwrap();
		rules.insert(
			dir.to_owned(),
			builder.build().map_err(|e| Error::Invalid(e.to_string()))?,
		);
	}
	Ok(rules)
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
	let entries: BTreeMap<_, _> = snapshot
		.entries()
		.await?
		.into_iter()
		.filter_map(|(p, e)| p.strip_prefix("work/").map(|p| (p.to_owned(), e)))
		.collect();
	let ancestor = load_base(
		store,
		tenant,
		&binding.base_manifest,
		binding.manifest_bytes,
	)
	.await?;
	let thread = format!("threads/{}/", task.thread_id);
	let duty = task.started_by_duty.map(|id| format!("duties/{id}/"));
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
	let plugin_dirs: std::collections::BTreeSet<_> = agents
		.iter()
		.map(|a| aidash_domain::agent_plugin::stdio_session::saved_data_directory(a))
		.collect();
	let plugin_path = |p: &str| {
		p.rsplit_once('/').is_some_and(|(dir, file)| {
			plugin_dirs.contains(dir)
				&& aidash_domain::agent_plugin::PluginName::try_from(file.to_owned()).is_ok()
		})
	};
	let eligible = |p: &str| {
		(p.starts_with(&thread)
			|| p.starts_with("shared/")
			|| plugin_path(p)
			|| duty.as_ref().is_some_and(|prefix| p.starts_with(prefix)))
			&& !regenerable(p)
	};
	let rules = ignore_rules(store, tenant, snapshot, &ancestor, &entries, &thread).await?;
	let mut changes = BTreeMap::new();
	for path in ancestor
		.keys()
		.filter(|p| eligible(p) && hidden(&entries, p))
	{
		changes.insert(path.clone(), Entry::Deleted);
	}
	for (p, e) in entries.iter().filter(|(p, _)| eligible(p)) {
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
	changes.retain(|p, _| !ignored(&rules, p));
	let bytes = changes.values().fold(0u64, |n, e| match e {
		Entry::File { size, .. } => n.saturating_add(*size),
		_ => n,
	});
	lock_space(&mut **tx, tenant, binding.scratch_space_id).await?;
	lock_generation(&mut **tx, tenant, binding.fence).await?;
	if bytes > MAX_BYTES || changes.len() > MAX_FILES {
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
		aidash_domain::registry::rules::validate_path(&p)?;
		let base = ancestor.get(&p).copied();
		let theirs = current.get(&p).copied();
		let mut input = None;
		let ours = match entry {
			Entry::File { offset, size } => {
				if p.match_indices('/')
					.any(|(i, _)| current.contains_key(&p[..i]))
					|| current
						.range(format!("{p}/")..)
						.next()
						.is_some_and(|(k, _)| k.starts_with(&format!("{p}/")))
				{
					report.push_str(&format!("\nFold conflict: {p} (file_directory)"));
					continue;
				}
				if plugin_path(&p)
					&& size > aidash_domain::agent_plugin::stdio_session::MAX_PACKED_DATA_BYTES
				{
					report.push_str(&format!("\nFold conflict: {p} (plugin_data_too_large)"));
					continue;
				}
				let (d, mut f) = snapshot.file(offset, size).await?;
				if plugin_path(&p) {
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
		let last_writer = p.starts_with("shared/") || plugin_path(&p);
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
			accepted.insert(p.clone(), ours.map(|d| d.to_string()));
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
) -> Result<Files> {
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
		.filter_map(|(p, e)| p.strip_prefix("work/").map(|p| (p.to_owned(), e)))
		.collect();
	files.retain(|p, _| !hidden(&entries, p) && !entries.contains_key(p));
	for (p, entry) in entries {
		if let Entry::File { offset, size } = entry {
			aidash_domain::registry::rules::validate_path(&p)?;
			let (digest, input) = snapshot.file(offset, size).await?;
			bases::store_content(store, tx, tenant, digest, size, Box::pin(input)).await?;
			files.insert(p, digest);
		}
	}
	Ok(files)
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
