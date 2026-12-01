use super::*;
use aidash_application::capabilities::extraction::Extracted;
use aidash_domain::capabilities::extraction::{Bookmark as Outline, Summary};
use rstest::rstest;

fn extracted(state: &str, text: bool) -> Extracted {
	Extracted {
		summary: Summary {
			state: state.into(),
			output: None,
			bytes: 0,
			page_count: Some(3),
			pages_without_text: vec![2],
			outline: None,
			skipped_pages: vec![3],
		},
		text,
		bookmarks: vec![
			Outline {
				title: "Part 1".into(),
				page: Some(1),
			},
			Outline {
				title: "Nowhere".into(),
				page: None,
			},
			Outline {
				title: "Past the end".into(),
				page: Some(9),
			},
		],
		bookmarks_omitted: None,
	}
}

#[test]
fn an_extracted_book_records_its_pages_and_the_bookmarks_that_open_a_page() {
	// Act
	let attempt = attempt(extracted("ready", true), "one\x0ctwo".into());
	// Assert: the table of contents reads pages and bookmarks from here.
	let Attempt::Extracted { text, details } = attempt else {
		panic!("{attempt:?}")
	};
	assert_eq!(text, "one\x0ctwo");
	assert_eq!(details.pages, Some(3));
	assert_eq!(details.pages_without_text, [2]);
	assert_eq!(details.skipped_pages, [3]);
	assert_eq!(
		details.bookmarks,
		[Bookmark {
			title: "Part 1".into(),
			page: 1,
			level: 0
		}]
	);
}

#[test]
fn a_scan_without_a_text_layer_is_kept_for_page_images() {
	let attempt = attempt(extracted("non_extractable", false), Vec::new());
	let Attempt::Extracted { text, details } = attempt else {
		panic!("{attempt:?}")
	};
	assert_eq!(text, "");
	assert_eq!(details.pages, Some(3));
}

#[rstest]
#[case::encrypted("encrypted")]
#[case::malformed("malformed")]
#[case::unsupported("unsupported")]
fn a_document_the_runner_cannot_open_is_unreadable_with_its_reason(#[case] state: &str) {
	assert_eq!(
		attempt(extracted(state, false), Vec::new()),
		Attempt::Unreadable(state.into())
	);
}

#[test]
fn only_a_reference_document_claim_names_an_original() {
	let original = DocumentOriginal {
		digest: "a".repeat(64),
		size: 7,
	};
	assert_eq!(claimed(&json!({ CLAIM: original })), Some(original));
	assert_eq!(
		claimed(&json!({"reference_id": Uuid::nil(), "reused": false})),
		None
	);
}
