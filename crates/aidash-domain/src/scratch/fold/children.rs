//! Child edits and the conflicting versions a parent keeps when its final Fold ends.
use super::file_directory_conflict;
use crate::capabilities::Digest;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

type Files = BTreeMap<String, Digest>;

pub struct ChildConflict {
	pub child: Uuid,
	pub path: String,
	pub kind: String,
	pub parent_content: Option<Digest>,
	pub child_content: Option<Digest>,
}

pub fn diff(a: &Files, b: &Files) -> BTreeMap<String, Option<Digest>> {
	a.keys()
		.chain(b.keys())
		.filter(|p| a.get(*p) != b.get(*p))
		.map(|p| (p.clone(), b.get(p).copied()))
		.collect()
}

#[derive(Default)]
pub struct FinalChildren {
	pub edits: BTreeMap<String, Option<Digest>>,
	pub prior: Files,
	// The parent version and each conflicting child's version (including removals)
	// remain rooted in this parent's private manifest even after a child is cleared.
	parents: BTreeMap<String, Option<Digest>>,
	children: BTreeMap<Uuid, BTreeMap<String, ChildConflict>>,
}

impl FinalChildren {
	pub fn from_views(before: Files, after: &Files, conflicts: Vec<ChildConflict>) -> Self {
		let mut value = Self {
			edits: diff(&before, after),
			prior: before,
			..Default::default()
		};
		for conflict in conflicts {
			let path = &conflict.path;
			value.parents.insert(path.clone(), after.get(path).copied());
			value
				.children
				.entry(conflict.child)
				.or_default()
				.insert(path.clone(), conflict);
		}
		value
	}

	pub fn blocked(&self, path: &str) -> bool {
		self.parents.contains_key(path) || file_directory_conflict(&self.parents, path)
	}

	pub fn leftovers(self, accepted: &BTreeSet<String>) -> Option<(Files, serde_json::Value)> {
		let mut edits = self.edits;
		edits.retain(|path, _| !accepted.contains(path));
		if edits.is_empty() && self.children.is_empty() {
			return None;
		}
		let mut manifest = Files::new();
		let mut reference = |d: Option<Digest>| {
			d.map(|d| {
				manifest.insert(format!("files/{d}"), d);
				d.to_string()
			})
		};
		let edits: BTreeMap<_, _> = edits.into_iter().map(|(p, d)| (p, reference(d))).collect();
		let parents: BTreeMap<_, _> = self
			.parents
			.into_iter()
			.map(|(p, d)| (p, reference(d)))
			.collect();
		let children: BTreeMap<_, BTreeMap<_, _>> = self
			.children
			.into_iter()
			.map(|(child, paths)| {
				(
					child,
					paths
						.into_iter()
						.map(|(p, conflict)| {
							(
								p,
								serde_json::json!({
									"kind":conflict.kind,
									"child":reference(conflict.child_content),
									"parent":reference(conflict.parent_content),
								}),
							)
						})
						.collect(),
				)
			})
			.collect();
		Some((
			manifest,
			serde_json::json!({"edits":edits,"parent":parents,"children":children}),
		))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn conflicting_versions_are_retained_even_after_later_children_edit_the_path() {
		let older = Digest::from_bytes([1; 32]);
		let incoming = Digest::from_bytes([2; 32]);
		let later = Digest::from_bytes([3; 32]);
		let child = Uuid::new_v4();
		let deleted = Uuid::new_v4();
		let before = Files::from([("dir/file".into(), older), ("removed".into(), older)]);
		let after = Files::from([
			("dir/file".into(), later),
			("shared/saved".into(), incoming),
		]);
		let conflicts = vec![
			ChildConflict {
				child,
				path: "dir/file".into(),
				kind: "both_modified".into(),
				parent_content: Some(older),
				child_content: Some(incoming),
			},
			ChildConflict {
				child: deleted,
				path: "dir/file".into(),
				kind: "modify_delete".into(),
				parent_content: Some(later),
				child_content: None,
			},
		];
		let merged = FinalChildren::from_views(before, &after, conflicts);
		for path in ["dir", "dir/file", "dir/file/nested"] {
			assert!(merged.blocked(path));
		}
		assert!(!merged.blocked("dir/file2"));
		assert!(!merged.blocked("dir/other"));
		let (pins, index) = merged
			.leftovers(&BTreeSet::from(["shared/saved".into()]))
			.unwrap();
		assert_eq!(
			index["edits"],
			json!({"dir/file":later.to_string(), "removed":null})
		);
		assert_eq!(index["parent"], json!({"dir/file":later.to_string()}));
		assert_eq!(
			index["children"][child.to_string()]["dir/file"],
			json!({"kind":"both_modified","parent":older.to_string(),"child":incoming.to_string()})
		);
		assert_eq!(
			index["children"][deleted.to_string()]["dir/file"],
			json!({"kind":"modify_delete","parent":later.to_string(),"child":null})
		);
		assert_eq!(pins.len(), 3);
		for digest in [older, incoming, later] {
			assert_eq!(pins[&format!("files/{digest}")], digest);
		}
	}

	#[test]
	fn fully_published_child_changes_leave_no_private_manifest() {
		let old = Digest::from_bytes([1; 32]);
		let next = Digest::from_bytes([2; 32]);
		let before = Files::from([("shared/a".into(), old), ("shared/b".into(), old)]);
		let after = Files::from([("shared/a".into(), next), ("shared/c".into(), next)]);
		let merged = FinalChildren::from_views(before, &after, vec![]);
		assert_eq!(merged.edits["shared/b"], None);
		assert_eq!(merged.edits["shared/c"], Some(next));
		let published = merged.edits.keys().cloned().collect();
		assert!(merged.leftovers(&published).is_none());
	}
}
