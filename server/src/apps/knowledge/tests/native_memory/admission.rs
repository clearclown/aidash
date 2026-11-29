//! Atomic admission preserves storage, provenance and derivation boundaries.
use super::*;

/// Built-in Memory evicts instead of refusing at its live cap (ADR 0126). A
/// batch that adds one Unit and deletes another in a full bank leaves the live
/// count where it was, so it evicts nothing, whatever the order of its changes.
#[rstest]
#[case(true)]
#[case(false)]
#[tokio::test]
async fn full_bank_replacement_uses_the_final_live_count(
	#[future] database: DatabaseFixture,
	bounds: Bounds,
	#[case] add_first: bool,
) {
	let capacity = super::review_lifecycle::builtin_policy().bounds.max_units;
	let database = database.await;
	let (store, _, thread) = setup(&database, bounds).await;
	let bank = memory::create_participant(
		&store,
		&administrator(&store).await,
		thread,
		memory::CreateParticipant {
			agent: reference("a"),
		},
	)
	.await
	.unwrap()
	.bank;
	let ids: Vec<_> = (0..capacity).map(|_| Uuid::now_v7()).collect();
	let mut original = Vec::new();
	for chunk in ids.chunks(32) {
		original.extend(
			memory::mutate(
				&store,
				&administrator(&store).await,
				Mutation {
					operation_id: Uuid::now_v7(),
					provider: builtin_memory(),
					bank: bank.clone(),
					changes: chunk
						.iter()
						.map(|id| Change::Add {
							id: *id,
							content: content("Original capacity fixture"),
						})
						.collect(),
				},
			)
			.await
			.unwrap(),
		);
	}
	assert_eq!(original.len(), capacity, "the bank is full");
	let target = Uuid::now_v7();
	let mut changes = vec![
		Change::Add {
			id: target,
			content: content("Atomic replacement"),
		},
		Change::Delete {
			id: original[0].id,
			expected_revision: 1,
		},
	];
	if !add_first {
		changes.reverse();
	}
	let input = Mutation {
		operation_id: Uuid::now_v7(),
		provider: builtin_memory(),
		bank: bank.clone(),
		changes,
	};
	let saved = memory::mutate(&store, &administrator(&store).await, input.clone())
		.await
		.unwrap();
	assert_eq!(
		memory::mutate(&store, &administrator(&store).await, input)
			.await
			.unwrap(),
		saved
	);
	let current = memory::list(
		&store,
		&administrator(&store).await,
		memory::ReadBank {
			provider: builtin_memory(),
			bank: bank.clone(),
		},
	)
	.await
	.unwrap();
	let mut kept: Vec<_> = current.iter().map(|unit| unit.id).collect();
	kept.sort();
	let mut expected: Vec<_> = original[1..]
		.iter()
		.map(|unit| unit.id)
		.chain([target])
		.collect();
	expected.sort();
	assert_eq!(
		kept, expected,
		"the replacement is admitted and no original Unit is evicted"
	);
}

#[rstest]
#[case(Kind::Observation, false)]
#[case(Kind::Observation, true)]
#[case(Kind::MentalModel, false)]
#[case(Kind::MentalModel, true)]
#[tokio::test]
async fn direct_writes_cannot_create_derived_memory_or_transition_a_base_kind(
	#[future] database: DatabaseFixture,
	bounds: Bounds,
	#[case] kind: Kind,
	#[case] correction: bool,
) {
	let database = database.await;
	let (store, _, thread) = setup(&database, bounds).await;
	let bank = memory::create_participant(
		&store,
		&administrator(&store).await,
		thread,
		memory::CreateParticipant {
			agent: reference("a"),
		},
	)
	.await
	.unwrap()
	.bank;
	let mut base = Vec::new();
	for _ in 0..2 {
		base.extend(
			memory::mutate(
				&store,
				&administrator(&store).await,
				mutation(
					&bank,
					Change::Add {
						id: Uuid::now_v7(),
						content: content("Base memory fixture"),
					},
				),
			)
			.await
			.unwrap(),
		);
	}
	let mut body = content("Forged derived conclusion");
	body.kind = kind;
	body.evidence = vec![base[0].evidence()];
	if kind == Kind::MentalModel {
		body.mental_model = Some(MentalModel {
			question: "Recurring question?".into(),
			automatic_refresh: false,
		});
	}
	let change = if correction {
		Change::Correct {
			id: base[1].id,
			expected_revision: 1,
			content: body,
		}
	} else {
		Change::Add {
			id: Uuid::now_v7(),
			content: body,
		}
	};
	// Even a Deployment Administrator must use the separately validated Derive operation.
	assert!(
		matches!(memory::mutate(&store, &administrator(&store).await, mutation(&bank, change)).await, Err(aidash_server::Error::Invalid(message)) if message.contains("derive operation"))
	);
	let mut current = memory::list(
		&store,
		&administrator(&store).await,
		memory::ReadBank {
			provider: builtin_memory(),
			bank,
		},
	)
	.await
	.unwrap();
	base.sort_by_key(|unit| unit.id);
	current.sort_by_key(|unit| unit.id);
	assert_eq!(current, base);
}
