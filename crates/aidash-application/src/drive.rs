//! Planning rules shared by HTTP uploads and Scratch Space publications.
use aidash_domain::drive::{File, PublishBase};
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct PathState {
	pub last_change: i64,
	pub current: Option<File>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum Change {
	Put {
		path: String,
		digest: String,
		size: i64,
		media_type: String,
		index: bool,
	},
	Trash {
		path: String,
	},
}

impl Change {
	pub fn path(&self) -> &str {
		match self {
			Self::Put { path, .. } | Self::Trash { path } => path,
		}
	}

	pub fn digest(&self) -> Option<&str> {
		match self {
			Self::Put { digest, .. } => Some(digest),
			Self::Trash { .. } => None,
		}
	}
}

pub fn conflicts(
	head: i64,
	base: &PublishBase,
	current: &BTreeMap<String, PathState>,
	changes: &[Change],
) -> Vec<String> {
	changes
		.iter()
		.filter_map(|change| {
			let path = change.path();
			let state = current.get(path);
			let valid = base.for_path(path).is_some_and(|base| {
				!matches!(base, aidash_domain::drive::BaseVersion::Version(version) if version > head)
					&& base.matches(
						state.map(|state| state.last_change),
						state.is_some_and(|state| state.current.is_some()),
					)
			});
			(!valid).then(|| path.to_owned())
		})
		.collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct Passage<'a> {
	pub start_line: usize,
	pub end_line: usize,
	pub text: &'a str,
}

/// Split at UTF-8 character boundaries and report one-based source lines.
pub fn passages(text: &str) -> impl Iterator<Item = Passage<'_>> {
	let mut offsets = text
		.char_indices()
		.map(|(offset, _)| offset)
		.collect::<Vec<_>>();
	offsets.push(text.len());
	let length = offsets.len() - 1;
	let mut start = 0;
	let mut start_line = 1;
	std::iter::from_fn(move || {
		if start == length {
			return None;
		}
		let end = (start + 2_000).min(length);
		let body = &text[offsets[start]..offsets[end]];
		let end_line = start_line
			+ body
				.strip_suffix('\n')
				.unwrap_or(body)
				.bytes()
				.filter(|byte| *byte == b'\n')
				.count();
		let passage = Passage {
			start_line,
			end_line,
			text: body,
		};
		let next = if end == length { end } else { end - 200 };
		start_line += text[offsets[start]..offsets[next]]
			.bytes()
			.filter(|byte| *byte == b'\n')
			.count();
		start = next;
		Some(passage)
	})
}

/// One passage of a text read in parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnedPassage {
	pub start_line: usize,
	pub end_line: usize,
	pub text: String,
}

/// [`passages`] over a text that arrives in parts, such as an extracted book
/// fetched from the Runner (#1168): the same windows and line numbers, holding
/// only the current window and the part being read, never the whole text.
#[derive(Debug, Default)]
pub struct PassageStream {
	/// Decoded text not yet emitted, starting at `start_line`.
	buffer: String,
	/// Bytes of a UTF-8 character a part boundary cut.
	pending: Vec<u8>,
	start_line: usize,
}

const WINDOW: usize = 2_000;
const OVERLAP: usize = 200;

impl PassageStream {
	pub fn new() -> Self {
		Self {
			start_line: 1,
			..Self::default()
		}
	}

	/// Add the next part; returns the passages it completed.
	pub fn push(&mut self, part: &[u8]) -> Vec<OwnedPassage> {
		self.pending.extend_from_slice(part);
		let valid = match std::str::from_utf8(&self.pending) {
			Ok(text) => text.len(),
			Err(error) if error.error_len().is_none() => error.valid_up_to(),
			// Invalid bytes become replacement characters, as a lossy read would.
			Err(_) => {
				let text = String::from_utf8_lossy(&self.pending).into_owned();
				self.pending.clear();
				self.buffer.push_str(&text);
				return self.drain(false);
			}
		};
		let rest = self.pending.split_off(valid);
		let text = std::mem::replace(&mut self.pending, rest);
		self.buffer
			.push_str(std::str::from_utf8(&text).expect("validated prefix"));
		self.drain(false)
	}

	/// The passages left once every part was pushed.
	pub fn finish(mut self) -> Vec<OwnedPassage> {
		if !self.pending.is_empty() {
			let text = String::from_utf8_lossy(&self.pending).into_owned();
			self.buffer.push_str(&text);
		}
		self.drain(true)
	}

	fn drain(&mut self, last: bool) -> Vec<OwnedPassage> {
		let mut out = Vec::new();
		loop {
			// A window is complete only when text follows it, so a passage is
			// never cut where a later part would have extended it.
			let mut boundaries = self.buffer.char_indices().map(|(offset, _)| offset);
			let end = boundaries.nth(WINDOW);
			let Some(end) =
				end.or_else(|| (last && !self.buffer.is_empty()).then_some(self.buffer.len()))
			else {
				break;
			};
			let final_window = end == self.buffer.len();
			let body = &self.buffer[..end];
			let end_line = self.start_line
				+ body
					.strip_suffix('\n')
					.unwrap_or(body)
					.bytes()
					.filter(|byte| *byte == b'\n')
					.count();
			out.push(OwnedPassage {
				start_line: self.start_line,
				end_line,
				text: body.to_owned(),
			});
			if final_window {
				self.buffer.clear();
				break;
			}
			let next = self
				.buffer
				.char_indices()
				.nth(WINDOW - OVERLAP)
				.map(|(offset, _)| offset)
				.expect("a complete window");
			self.start_line += self.buffer[..next]
				.bytes()
				.filter(|byte| *byte == b'\n')
				.count();
			self.buffer.drain(..next);
		}
		out
	}
}

#[cfg(test)]
mod tests {
	use super::{PassageStream, passages};

	#[test]
	fn passages_read_in_parts_match_passages_of_the_whole_text() {
		let text = format!(
			"{}\n{}\n{}\n{}",
			"α".repeat(999),
			"β".repeat(2_500),
			"東京".repeat(700),
			"end"
		);
		let whole: Vec<_> = passages(&text)
			.map(|p| (p.start_line, p.end_line, p.text.to_owned()))
			.collect();
		for part in [1, 7, 4096] {
			let mut stream = PassageStream::new();
			let mut parts = Vec::new();
			for chunk in text.as_bytes().chunks(part) {
				parts.extend(stream.push(chunk));
			}
			parts.extend(stream.finish());
			let parts: Vec<_> = parts
				.into_iter()
				.map(|p| (p.start_line, p.end_line, p.text))
				.collect();
			assert_eq!(parts, whole, "part size {part}");
		}
	}

	#[test]
	fn overlapping_passages_preserve_unicode_and_original_line_numbers() {
		let text = format!(
			"{}\n{}\n{}",
			"α".repeat(999),
			"β".repeat(999),
			"γ".repeat(300)
		);
		let result: Vec<_> = passages(&text).collect();
		assert_eq!(result.len(), 2);
		assert_eq!((result[0].start_line, result[0].end_line), (1, 2));
		assert_eq!((result[1].start_line, result[1].end_line), (2, 3));
		assert_eq!(result[0].text.chars().count(), 2000);
		assert_eq!(
			result[0].text.chars().skip(1800).collect::<String>(),
			result[1].text.chars().take(200).collect::<String>()
		);
	}
}
