use super::*;
use aidash_domain::capabilities::extraction::{Bookmark as Outline, Summary};
use rstest::rstest;

fn document() -> ReferenceDocument {
	serde_json::from_value(json!({"name": "book.pdf", "media_type": PDF})).unwrap()
}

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
	// Arrange
	let mut book = document();
	// Act
	settle(&mut book, extracted("ready", true), "one\x0ctwo".into()).unwrap();
	// Assert: the table of contents reads pages and bookmarks from here.
	assert_eq!(book.text, "one\x0ctwo");
	assert_eq!(book.pages, Some(3));
	assert_eq!(book.pages_without_text, [2]);
	assert_eq!(book.skipped_pages, [3]);
	assert_eq!(
		book.bookmarks,
		[Bookmark {
			title: "Part 1".into(),
			page: 1,
			level: 0
		}]
	);
}

#[test]
fn a_scan_without_a_text_layer_is_kept_for_page_images() {
	let mut scan = document();
	settle(&mut scan, extracted("non_extractable", false), Vec::new()).unwrap();
	assert_eq!(scan.text, "");
	assert_eq!(scan.pages, Some(3));
}

#[rstest]
#[case::encrypted("encrypted")]
#[case::malformed("malformed")]
#[case::unsupported("unsupported")]
fn a_document_the_runner_cannot_open_is_refused_with_its_reason(#[case] state: &str) {
	let mut book = document();
	let refused = settle(&mut book, extracted(state, false), Vec::new()).unwrap_err();
	assert!(
		matches!(&refused, Error::Invalid(message)
			if message == &format!("REFERENCE_DOCUMENT_UNREADABLE: book.pdf: {state}")),
		"{refused:?}"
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
