//! Closing Extraction selects citable evidence from the retained Journal.
use crate::context::{ContextEvent, HistoryEntry};
use std::ops::RangeInclusive;

use super::journal_coverage::Coverage;

/// Temporary native request capture. The serialized body retains the provider's
/// exact request rather than rebuilding it from a rendered projection.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct WireRequest {
	pub wire: crate::model::WireApi,
	pub body: String,
	pub session: Option<String>,
}

/// A bound on one temporarily retained request. A larger request uses the
/// Journal fallback.
pub const MAX_WIRE_REQUEST_BYTES: usize = 16 * 1024 * 1024;

/// The entries are in Journal order. Gaps, covered entries and ineligible
/// results interrupt a citable range even when both adjacent entries qualify.
pub fn eligible_ranges(entries: &[HistoryEntry], coverage: &Coverage) -> Vec<RangeInclusive<u64>> {
	let final_turn = entries
		.iter()
		.rfind(|entry| matches!(entry.event, ContextEvent::Assistant { .. }))
		.map(|entry| entry.seq);
	let mut ranges: Vec<RangeInclusive<u64>> = Vec::new();
	for entry in entries {
		if !eligible(entry, final_turn) || coverage.covers(entry.seq) {
			continue;
		}
		match ranges.last_mut() {
			Some(range) if range.end().checked_add(1) == Some(entry.seq) => {
				*range = *range.start()..=entry.seq;
			}
			_ => ranges.push(entry.seq..=entry.seq),
		}
	}
	ranges
}

fn eligible(entry: &HistoryEntry, final_turn: Option<u64>) -> bool {
	match &entry.event {
		ContextEvent::Tool { call, result } => {
			!call.name.starts_with("memory_")
				&& !call.name.starts_with("journal_")
				&& result.get("error").is_none_or(serde_json::Value::is_null)
				&& !ContextEvent::is_elided_result(result)
				&& !ContextEvent::is_withheld_result(result)
		}
		ContextEvent::Assistant { text, calls, .. } => {
			final_turn == Some(entry.seq) && !text.trim().is_empty() && calls.is_empty()
		}
		_ => false,
	}
}

pub fn contains(ranges: &[RangeInclusive<u64>], from: u64, through: u64) -> bool {
	from > 0
		&& from <= through
		&& ranges
			.iter()
			.any(|range| range.contains(&from) && range.contains(&through))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{memory::journal_coverage::CompletedPart, provider::ToolCall};
	use serde_json::json;

	fn tool(seq: u64, name: &str, result: serde_json::Value) -> HistoryEntry {
		HistoryEntry::new(
			seq,
			ContextEvent::tool(
				ToolCall {
					id: format!("call_{seq}"),
					name: name.into(),
					arguments: json!({}),
				},
				result,
			),
		)
	}

	#[test]
	fn closing_citations_cannot_span_covered_or_excluded_results() {
		let entries = [
			tool(1, "file_read", json!({"text": "an admitted result"})),
			tool(2, "memory_recall", json!({"text": "memory"})),
			tool(3, "file_read", json!({"error": "not found"})),
			tool(4, "journal_read", json!({"text": "already seen"})),
			tool(5, "file_read", json!({"text": "covered result"})),
			tool(6, "file_read", json!({"text": "a fact"})),
			HistoryEntry::new(
				7,
				ContextEvent::Assistant {
					provider_activity: vec![],
					epoch: 1,
					text: "the final answer".into(),
					calls: vec![],
					reasoning: None,
				},
			),
		];
		let coverage = Coverage::from_parts([CompletedPart {
			from: 5,
			through: 5,
			digest: "input",
			max_part_bytes: 256,
			part_count: 1,
			part: 0,
		}]);
		let ranges = eligible_ranges(&entries, &coverage);
		assert_eq!(ranges, [1..=1, 6..=7]);
		assert!(contains(&ranges, 6, 7));
		assert!(contains(&ranges, 7, 7));
		assert!(!contains(&ranges, 1, 6));
		assert!(!contains(&ranges, 3, 3));
	}
}
