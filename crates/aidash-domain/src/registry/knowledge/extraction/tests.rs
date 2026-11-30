use super::*;

#[test]
fn only_the_document_itself_fails_its_extraction() {
	let details = ExtractionDetails {
		pages: Some(3),
		skipped_pages: vec![2],
		..Default::default()
	};
	assert_eq!(
		settle(Attempt::Extracted {
			text: "one\0\x0ctwo".into(),
			details: details.clone(),
		}),
		Settlement::Ready {
			text: "one\x0ctwo".into(),
			details,
		}
	);
	assert_eq!(
		settle(Attempt::Unreadable("encrypted".into())),
		Settlement::Failed("encrypted".into())
	);
	assert_eq!(
		settle(Attempt::Unavailable("runner_disk_full".into())),
		Settlement::Retry("runner_disk_full".into())
	);
}

#[test]
fn states_round_trip_their_stored_names() {
	for state in [
		ExtractionState::Extracting,
		ExtractionState::Ready,
		ExtractionState::Failed,
	] {
		assert_eq!(ExtractionState::parse(state.as_str()), Some(state));
	}
	assert_eq!(ExtractionState::parse("pending"), None);
}
