use super::*;
use rstest::{fixture, rstest};

#[fixture]
fn upload() -> Upload {
	Upload {
		idempotency_key: Uuid::from_u128(1),
		name: "reference.txt".into(),
		media_type: "text/plain".into(),
		size: 7,
		digest: "a".repeat(64),
	}
}

#[rstest]
#[case::zero("size")]
#[case::path("path")]
#[case::control("control")]
#[case::uppercase_digest("digest")]
#[case::unsupported_media("media")]
fn invalid_originals_are_rejected_with_the_existing_upload_code(
	mut upload: Upload,
	#[case] changed: &str,
) {
	match changed {
		"size" => upload.size = 0,
		"path" => upload.name = "../reference.txt".into(),
		"control" => upload.name = "reference\n.txt".into(),
		"digest" => upload.digest = "A".repeat(64),
		"media" => upload.media_type = "application/octet-stream".into(),
		_ => panic!("unknown fixture"),
	}
	assert!(
		matches!(validate_upload(&upload),Err(Error::Invalid(message)) if message=="REFERENCE_UPLOAD_LIMIT")
	);
}

#[rstest]
fn upload_names_keep_their_bounds_and_size_has_no_ceiling(upload: Upload) {
	let mut input = upload;
	input.size = u64::MAX;
	assert!(validate_upload(&input).is_ok());
	input.name = "a".repeat(255);
	assert!(validate_upload(&input).is_ok());
	input.name.push('a');
	assert!(validate_upload(&input).is_err());
}

#[fixture]
fn record(upload: Upload) -> Record {
	Record {
		id: Uuid::from_u128(2),
		tenant: "tenant".into(),
		owner: "owner".into(),
		area_id: None,
		kind: "reference".into(),
		state: "extracting".into(),
		revision: 3,
		data: json!({"input":upload,"chunks":[],"uploaded_bytes":7,"original":null,"extraction":null}),
		expires_at: None,
	}
}

#[rstest]
fn parser_budget_is_immutable_after_the_dispatch_intent(mut record: Record) {
	assert_eq!(text_budget(&record, 1000, 2648), 100);
	assert_eq!(text_budget(&record, 1000, 2047), 0);
	record.data["text_budget"] = json!(47);
	assert_eq!(text_budget(&record, 1, 0), 47);
}

#[rstest]
#[case::ready("ready", true)]
#[case::text_limit("text_limit", true)]
#[case::encrypted("encrypted", true)]
#[case::expanded_limit("expanded_size_limit", true)]
#[case::running("running", false)]
#[case::unknown("unknown", false)]
fn only_the_existing_parser_result_states_can_be_published(
	#[case] state: &str,
	#[case] supported: bool,
) {
	assert_eq!(extraction_state_supported(state), supported);
}

#[rstest]
fn parser_completion_preserves_the_original_and_schedules_only_a_receipt(mut record: Record) {
	let original = json!({"binding":"immutable"});
	record.data["original"] = original.clone();
	finish_extraction(&mut record, "encrypted", "runner-digest");
	assert_eq!(record.state, "ready");
	assert!(record.expires_at.is_none());
	assert_eq!(record.data["original"], original);
	assert_eq!(record.data["receipt_pending"], true);
	assert_eq!(record.data["runner_digest"], "runner-digest");
	assert_eq!(record.data["extraction_state"], "encrypted");
	assert_eq!(record.revision, 3);
}

#[rstest]
fn receipt_pages_advance_over_failed_rows_and_wrap_at_the_end() {
	let page = vec![
		(Uuid::from_u128(1), json!({})),
		(Uuid::from_u128(2), json!({})),
	];
	assert_eq!(next_receipt_cursor(&page), Uuid::from_u128(2));
	assert_eq!(next_receipt_cursor(&[]), Uuid::nil());
}

#[rstest]
fn the_reference_view_keeps_original_and_extraction_metadata_nullable(record: Record) {
	let value = view(&record).unwrap();
	assert_eq!(value.reference_id, record.id);
	assert_eq!(value.revision, 3);
	assert_eq!(value.uploaded_bytes, 7);
	assert!(value.original.is_none());
	assert!(value.extraction.is_none());
	assert!(value.extraction_state.is_none());
}

#[test]
fn content_decides_how_a_file_is_read_whatever_its_declared_type() {
	assert_eq!(readability(b"# plan\n"), Readability::Text);
	assert_eq!(readability("東京の資料".as_bytes()), Readability::Text);
	assert_eq!(readability(b"%PDF-1.7"), Readability::Parser);
	assert_eq!(readability(b"PK\x03\x04"), Readability::Parser);
	assert_eq!(readability(b"PKCE flow notes"), Readability::Text);
	assert_eq!(
		readability(&[0x93, 0xfa, 0x96, 0x7b]),
		Readability::Unsupported
	);
	assert_eq!(readability(b"text\0with nul"), Readability::Unsupported);
	assert_eq!(sniffed_media_type(b"%PDF-1.7"), "application/pdf");
	// A prefix that cuts a character in two still reads as text, unless the
	// file really ends there.
	let cut = &"東京の資料".as_bytes()[..4];
	assert_eq!(readability_of_prefix(cut, false), Readability::Text);
	assert_eq!(readability_of_prefix(cut, true), Readability::Unsupported);
	assert_eq!(
		readability_of_prefix(&[0x93, 0xfa, 0x96, 0x7b], false),
		Readability::Unsupported
	);
	assert_eq!(sniffed_media_type(b"# plan"), "text/plain");
}

#[test]
fn a_text_file_counts_its_original_and_a_parsed_file_its_extraction() {
	let text = json!({"plain_text":true,"original":{"size":10},"extraction":null});
	let parsed = json!({"original":{"size":10},"extraction":{"size":3}});
	let unreadable = json!({"original":{"size":10},"extraction":null});
	assert_eq!(text_bytes(&text), 10);
	assert_eq!(text_bytes(&parsed), 3);
	assert_eq!(text_bytes(&unreadable), 0);
}
