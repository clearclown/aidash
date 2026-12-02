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

type Files = BTreeMap<String, Digest>;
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

async fn load_base(store: &Store, tenant: &str, digest: &str, size: u64) -> Result<Files> {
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

async fn blob(store: &Store, tenant: &str, digest: Digest, limit: u64) -> Result<Vec<u8>> {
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

struct Loaded(BTreeMap<String, Vec<u8>>);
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
			Some(Entry::Opaque | Entry::Deleted | Entry::File { .. })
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
	let mut current = load_base(store, tenant, &prior.digest, prior.manifest_bytes as u64).await?;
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
	bases::replace(
		store,
		tx,
		tenant,
		binding.scratch_space_id,
		Some(prior),
		&manifest,
	)
	.await?;
	Ok(())
}

pub(crate) async fn complete(
	store: &Store,
	tx: &mut Transaction,
	task: &Task,
	report: &mut String,
) -> Result<()> {
	if task.parent_id.is_some() {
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
