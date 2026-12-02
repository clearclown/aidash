use super::*;
use rstest::rstest;

#[rstest]
#[case("fixture-embedding@1.0.0", "fixture-embedding", "1.0.0")]
#[case("org@team/model@2.1.0-beta.1", "org@team/model", "2.1.0-beta.1")]
fn reference_takes_the_version_after_the_last_at(
	#[case] value: &str,
	#[case] id: &str,
	#[case] version: &str,
) {
	// Act
	let parsed = reference(value).unwrap();

	// Assert
	assert_eq!(parsed.id, id);
	assert_eq!(parsed.version, version);
}

#[rstest]
#[case("fixture-embedding")]
#[case("@1.0.0")]
#[case("fixture-embedding@latest")]
#[case("fixture-embedding@")]
fn reference_refuses_a_missing_id_or_a_non_semantic_version(#[case] value: &str) {
	// Act
	let refused = reference(value);

	// Assert
	assert!(matches!(refused, Err(Error::Invalid(_))), "{value}");
}
