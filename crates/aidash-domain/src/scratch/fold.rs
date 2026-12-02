//! Which Task Layer paths can be published to a Space Base.
use crate::agent_plugin::{PluginName, stdio_session::saved_data_directory};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

pub const MAX_BYTES: u64 = 2 << 30;
pub const MAX_FILES: usize = 50_000;

pub struct FoldScope {
	pub thread_directory: String,
	duty_directory: Option<String>,
	plugin_directories: BTreeSet<String>,
}

impl FoldScope {
	pub fn new<'a>(
		thread: Uuid,
		duty: Option<Uuid>,
		agents: impl Iterator<Item = &'a str>,
	) -> Self {
		Self {
			thread_directory: format!("threads/{thread}/"),
			duty_directory: duty.map(|d| format!("duties/{d}/")),
			plugin_directories: agents.map(saved_data_directory).collect(),
		}
	}

	pub fn plugin_data(&self, path: &str) -> bool {
		path.rsplit_once('/').is_some_and(|(dir, file)| {
			self.plugin_directories.contains(dir) && PluginName::try_from(file.to_owned()).is_ok()
		})
	}

	pub fn includes(&self, path: &str) -> bool {
		!regenerable(path)
			&& (path.starts_with(&self.thread_directory)
				|| self
					.duty_directory
					.as_ref()
					.is_some_and(|dir| path.starts_with(dir))
				|| path.starts_with("shared/")
				|| self.plugin_data(path))
	}
}

pub fn regenerable(path: &str) -> bool {
	path.split('/').any(|part| {
		matches!(
			part,
			"node_modules" | "target" | ".venv" | "__pycache__" | "dist" | "build" | ".cache"
		)
	})
}

pub fn exceeds_limit(bytes: u64, files: usize) -> bool {
	bytes > MAX_BYTES || files > MAX_FILES
}

pub fn file_directory_conflict<T>(files: &BTreeMap<String, T>, path: &str) -> bool {
	let prefix = format!("{path}/");
	path.match_indices('/')
		.any(|(i, _)| files.contains_key(&path[..i]))
		|| files
			.range(prefix.clone()..)
			.next()
			.is_some_and(|(k, _)| k.starts_with(&prefix))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn fold_uses_exact_directory_and_plugin_owners() {
		let thread = Uuid::new_v4();
		let duty = Uuid::new_v4();
		let scope = FoldScope::new(thread, Some(duty), ["one"].into_iter());
		for p in [
			format!("threads/{thread}/Cargo.toml"),
			format!("duties/{duty}/readme"),
			"shared/log".into(),
			format!("{}/demo", saved_data_directory("one")),
		] {
			assert!(scope.includes(&p), "{p}");
		}
		for p in [
			format!("threads/{duty}/readme"),
			format!("duties/{thread}/readme"),
			format!("{}/demo", saved_data_directory("other")),
			format!("threads/{thread}/src/target/file"),
			"shared-old/log".into(),
			"etc/config".into(),
		] {
			assert!(!scope.includes(&p), "{p}");
		}
		assert!(!exceeds_limit(MAX_BYTES, MAX_FILES));
		assert!(exceeds_limit(MAX_BYTES + 1, 0));
		assert!(exceeds_limit(0, MAX_FILES + 1));
	}

	#[test]
	fn component_boundaries_distinguish_files_and_directories() {
		let files = BTreeMap::from([("lib/item".into(), ()), ("library".into(), ())]);
		assert!(file_directory_conflict(&files, "lib"));
		assert!(file_directory_conflict(&files, "library/child"));
		assert!(!file_directory_conflict(&files, "lib/items"));
	}
}
