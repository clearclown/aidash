//! Delivery validates admitted provenance independently of selected-root journaling.
use super::*;
use aidash_application::tenancy::TEST_FIXTURE;
use aidash_server::database::native;

async fn bank_id(store: &Store, bank: &Bank) -> Uuid {
	native::query_scalar(
		&Query::select()
			.column(Alias::new("id"))
			.from(Alias::new("memory_banks"))
			.and_where(Expr::col("participant_id").eq(Expr::value(bank.participant.unwrap())))
			.to_string(PostgresQueryBuilder),
	)
	.scalar_one(store.pool.in_scope(&TEST_FIXTURE))
	.await
	.unwrap()
}
pub(super) async fn candidate(store: &Store, bank: &Bank) -> Uuid {
	let id = Uuid::now_v7();
	let now = chrono::Utc::now();
	let mut tx = store.pool.begin(&TEST_FIXTURE).await.unwrap();
	native::query(
		&Query::insert()
			.into_table(Alias::new("memory_candidates"))
			.columns(
				[
					"id",
					"bank_id",
					"revision",
					"run",
					"text",
					"kind",
					"learning",
					"verification",
					"entities",
					"evidence",
					"links",
					"state",
					"created_at",
					"updated_at",
					"tenant",
				]
				.map(Alias::new),
			)
			.from_subquery(
				Query::select()
					.expr(Expr::value(id))
					.expr(Expr::value(bank_id(store, bank).await))
					.expr(Expr::value(1_i64))
					.expr(Expr::value(json!(Evidence::Run {
						id: Uuid::now_v7(),
						revision: 1,
						digest: "fixture".into()
					})))
					.expr(Expr::value("Candidate to review"))
					.expr(Expr::value("world"))
					.expr(Expr::value("fact"))
					.expr(Expr::value("unverified"))
					.expr(Expr::value(json!([])))
					.expr(Expr::value(json!([])))
					.expr(Expr::value(json!([])))
					.expr(Expr::value("pending"))
					.expr(Expr::value(now))
					.expr(Expr::value(now))
					.expr(Expr::value("acme"))
					.to_owned(),
			)
			.to_string(PostgresQueryBuilder),
	)
	.execute(&mut *tx)
	.await
	.unwrap();
	tx.commit().await.unwrap();
	id
}

#[rstest]
#[tokio::test]
async fn recall_validates_each_admitted_provenance_without_root_or_duplicate_charges(
	#[future] database: DatabaseFixture,
	mut bounds: Bounds,

	#[future(awt)]
	#[from(recall_validates_each_admitted_provenance_without_root_or_duplicate_charges_provider)]
	fixture: RecallValidatesEachAdmittedProvenanceWithoutRootOrDuplicateChargesProvider,
) {
	let _provider = fixture.server;

	bounds.max_graph_visits = 3;

	let endpoint = format!("{}/v1", _provider.url);
	let database = database.await;
	let (store, _, thread) = setup_endpoint(&database, bounds, &endpoint).await;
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
	let mut admitted = Vec::<Unit>::new();
	for _ in 0..3 {
		let mut body = content("Current transit facts");
		body.evidence = admitted.last().map(Unit::evidence).into_iter().collect();
		admitted.extend(
			memory::mutate(
				&store,
				&administrator(&store).await,
				mutation(
					&bank,
					Change::Add {
						id: Uuid::now_v7(),
						content: body,
					},
				),
			)
			.await
			.unwrap(),
		);
	}
	aidash_server::semantic::worker::sweep(&store)
		.await
		.unwrap();
	let recall = || memory::Operation {
		operation_id: Uuid::now_v7(),
		provider: builtin_memory(),
		bank: bank.clone(),
		action: memory::Action::Recall {
			query: RecallQuery {
				text: "transit facts".into(),
				time: None,
				kinds: vec![],
				max_tokens: 8192,
			},
		},
	};
	let memory::Outcome::Recall(Recall::Ready { units }) =
		memory::operate(&store, &administrator(&store).await, recall())
			.await
			.unwrap()
	else {
		panic!("bounded admitted provenance must be recallable")
	};
	assert_eq!(units.len(), 3);
	assert_eq!(
		units
			.iter()
			.map(|u| u.id)
			.collect::<std::collections::BTreeSet<_>>(),
		admitted.iter().map(|u| u.id).collect()
	);
	memory::mutate(
		&store,
		&administrator(&store).await,
		mutation(
			&bank,
			Change::Correct {
				id: admitted[0].id,
				expected_revision: 1,
				content: content("Corrected transit facts"),
			},
		),
	)
	.await
	.unwrap();
	aidash_server::semantic::worker::sweep(&store)
		.await
		.unwrap();
	let memory::Outcome::Recall(Recall::Ready { units }) =
		memory::operate(&store, &administrator(&store).await, recall())
			.await
			.unwrap()
	else {
		panic!("current root remains recallable")
	};
	assert_eq!(
		units.len(),
		1,
		"obsolete dependent provenance stays withheld"
	);
	assert_eq!((units[0].id, units[0].revision), (admitted[0].id, 2));
}

#[fixture]
fn recall_validates_each_admitted_provenance_without_root_or_duplicate_charges_router()
-> std::sync::Arc<Router> {
	std::sync::Arc::new(reinhardt::test::stub::StubRouter::new()
.route("/v1/embeddings", http::Method::POST, reply(|request: reinhardt::Request| {let input = request.json::<serde_json::Value>().unwrap();async move {
		reinhardt::Response::ok().with_json(&json!({"model":input["model"],"data":[{"index":0,"embedding":[1.,0.1,0.]}],"usage":{"prompt_tokens":1}})).unwrap()
	}})).into_server_router())
}
struct RecallValidatesEachAdmittedProvenanceWithoutRootOrDuplicateChargesProvider {
	server: reinhardt::test::fixtures::server::TestServerGuard,
}
#[fixture]
async fn recall_validates_each_admitted_provenance_without_root_or_duplicate_charges_provider(
	#[from(recall_validates_each_admitted_provenance_without_root_or_duplicate_charges_router)]
	_router: std::sync::Arc<Router>,
	#[future(awt)]
	#[from(upstream::upstream)]
	#[with(_router.clone())]
	server: reinhardt::test::fixtures::server::TestServerGuard,
) -> RecallValidatesEachAdmittedProvenanceWithoutRootOrDuplicateChargesProvider {
	RecallValidatesEachAdmittedProvenanceWithoutRootOrDuplicateChargesProvider { server }
}
