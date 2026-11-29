//! Accepted capacities preserve configuration, source mutation, and recovery.
use super::*;

async fn bank(store: &Store, thread: Uuid, participant: bool) -> Bank {
	if participant {
		memory::create_participant(
			store,
			&administrator(store).await,
			thread,
			memory::CreateParticipant {
				agent: reference("a"),
			},
		)
		.await
		.unwrap()
		.bank
	} else {
		let bank = Bank {
			home: aidash_domain::nodes::NodeAddress::derived(store.deployment.as_str(), "acme")
				.to_string(),
			tenant: "acme".into(),
			thread,
			participant: None,
		};
		memory::operate(
			store,
			&administrator(store).await,
			memory::Operation {
				operation_id: Uuid::now_v7(),
				provider: builtin_memory(),
				bank: bank.clone(),
				action: memory::Action::ConfigureBank {
					expected_revision: 0,
				},
			},
		)
		.await
		.unwrap();
		bank
	}
}
async fn add(store: &Store, bank: &Bank, evidence: Vec<Evidence>) -> Unit {
	let mut body = content("Current dependency");
	body.evidence = evidence;
	memory::mutate(
		store,
		&administrator(store).await,
		mutation(
			bank,
			Change::Add {
				id: Uuid::now_v7(),
				content: body,
			},
		),
	)
	.await
	.unwrap()
	.remove(0)
}

#[rstest]
#[tokio::test]
async fn batched_root_corrections_each_keep_their_bounded_impact(
	#[future] database: DatabaseFixture,
	mut bounds: Bounds,
) {
	bounds.max_graph_visits = 2;
	let database = database.await;
	let (store, _, thread) = setup(&database, bounds).await;
	let bank = bank(&store, thread, true).await;
	let a = add(&store, &bank, vec![]).await;
	let b = add(&store, &bank, vec![]).await;
	add(&store, &bank, vec![a.evidence()]).await;
	add(&store, &bank, vec![b.evidence()]).await;
	let changed = memory::mutate(
		&store,
		&administrator(&store).await,
		Mutation {
			operation_id: Uuid::now_v7(),
			provider: builtin_memory(),
			bank: bank.clone(),
			changes: [a.id, b.id]
				.into_iter()
				.map(|id| Change::Correct {
					id,
					expected_revision: 1,
					content: content("Batch corrected root"),
				})
				.collect(),
		},
	)
	.await
	.unwrap();
	assert_eq!(changed.len(), 2);
	let current = memory::list(
		&store,
		&administrator(&store).await,
		memory::ReadBank {
			provider: builtin_memory(),
			bank,
		},
	)
	.await
	.unwrap();
	assert_eq!(current.len(), 2);
	assert!(
		current
			.iter()
			.all(|unit| unit.content.text == "Batch corrected root")
	);
}
