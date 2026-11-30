use super::*;
use rstest::rstest;

#[rstest]
#[case::top("report.pdf", "shared/drive/report.pdf")]
#[case::nested("books/strategy/part-1.pdf", "shared/drive/books/strategy/part-1.pdf")]
fn copies_land_under_the_shared_drive_directory(#[case] path: &str, #[case] expected: &str) {
	assert_eq!(destination(path).unwrap(), expected);
}

#[rstest]
#[case::parent("../escape.txt")]
#[case::empty("")]
fn a_path_outside_the_drive_is_refused(#[case] path: &str) {
	assert!(destination(path).is_err());
}

#[test]
fn the_input_names_a_key_and_one_drive_file() {
	let input: Copy = serde_json::from_value(json!({
		"idempotency_key": Uuid::nil(),
		"drive": {"node": "team", "path": "books/a.pdf", "version": 3}
	}))
	.unwrap();
	assert_eq!(input.drive.path, "books/a.pdf");
	assert!(
		serde_json::from_value::<Copy>(json!({
			"idempotency_key": Uuid::nil(),
			"drive": {"node": "team", "path": "a"},
			"destination": "elsewhere"
		}))
		.is_err()
	);
}
