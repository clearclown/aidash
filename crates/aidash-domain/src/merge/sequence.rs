use super::ConflictKind;
use similar::{Algorithm, DiffTag, capture_diff_slices};
use std::hash::Hash;

/// Apply disjoint edits in ancestor coordinates; retain identical edits once.
pub(super) fn merge<T: Eq + Ord + Hash + Clone>(
	base: &[T],
	ours: &[T],
	theirs: &[T],
	keyed: bool,
) -> Result<Vec<T>, ConflictKind> {
	let mut edits = Vec::new();
	for side in [ours, theirs] {
		for op in capture_diff_slices(Algorithm::Myers, base, side) {
			let (tag, old, new) = op.as_tag_tuple();
			if tag != DiffTag::Equal {
				edits.push((old.start, old.end, &side[new]));
			}
		}
	}
	edits.sort_by_key(|&(start, end, _)| (start, end));
	edits.dedup();
	let mut cursor = 0;
	let mut insertion = None;
	let mut result = Vec::new();
	for (start, end, replacement) in edits {
		if start < cursor || (!keyed && start == end && insertion == Some(start)) {
			return Err(ConflictKind::BothModified);
		}
		result.extend_from_slice(&base[cursor..start]);
		result.extend_from_slice(replacement);
		insertion = (start == end).then_some(start);
		cursor = end;
	}
	result.extend_from_slice(&base[cursor..]);
	Ok(result)
}
