//! Exercise conducted admission before targetless HTTP admission is enabled.
use crate::{
	channel_fixtures::request,
	endpoint::{EndpointFixture, endpoint, replace_policy, subject_credential, tenant_token},
};
use aidash_server::authorization::{Authorization, identity::Actor, thread::Threads};
use serde_json::{Value, json};

async fn service(app: &EndpointFixture, token: &str) -> Threads {
	let store = app.runtime.store.clone();
	let Actor::Subject(identity) = (Authorization {
		pool: store.pool.clone(),
	})
	.authenticate(token)
	.await
	.unwrap() else {
		panic!("expected subject")
	};
	Threads { store, identity }
}

#[rstest::rstest]
#[tokio::test]
async fn ended_card_accepts_one_reopen_decision_and_preserves_the_root(
	#[future] endpoint: EndpointFixture,
) {
	let app = endpoint.await;
	let token = tenant_token(&app.runtime.store, "acme").await;
	let threads = service(&app, &token).await;
	let (thread, root) = threads
		.open_conducted(
			"Trip",
			"Plan the trip",
			None,
			&app.runtime.config.scratch_policy,
		)
		.await
		.unwrap();
	let path = format!("/api/nodes/{}/kanban", thread.node);
	let board = request(&app, &token, "GET", &path, Value::Null).await;
	assert_eq!(board.0, 200, "{}", board.1);
	assert_eq!(
		board.1["planning"]["cards"][0]["thread_id"],
		json!(thread.id)
	);
	assert!(
		threads
			.create_task(
				thread.id,
				&serde_json::from_value(
					json!({"title":"Second","description":"Second","requirements":{},"dependencies":[]})
				)
				.unwrap(),
				None
			)
			.await
			.is_err()
	);
	let scope = aidash_application::tenancy::TenancyScope::tenant("acme").unwrap();
	let store = &app.runtime.store;
	let tenant = aidash_domain::tenancy::TenantName::new("acme").unwrap();
	let agent = aidash_server::registry::Registry::new(store.pool.clone(), &store.deployment)
		.unwrap()
		.get(&tenant, "research", "1.0.0")
		.await
		.unwrap();
	let node = aidash_domain::nodes::NodeAddress {
		deployment: store.deployment.clone(),
		node: thread.node.clone(),
	};
	let owner = aidash_server::domain::qualified_agent(&node, &agent.id, &agent.version);
	let claimed = store
		.claim(&scope, root.id, root.revision, &owner, &agent)
		.await
		.unwrap();
	store
		.transition(
			&scope,
			root.id,
			claimed.revision,
			&owner,
			aidash_domain::TaskStatus::Running,
		)
		.await
		.unwrap();
	let completion = aidash_domain::deliverable::Completion::new(
		root.id,
		"trip",
		"Book the ferry.".into(),
		None,
	);
	store
		.complete(&scope, root.id, &owner, "trip", &completion)
		.await
		.unwrap();
	let (_, board) = request(&app, &token, "GET", &path, Value::Null).await;
	let ended = &board["ended"]["cards"][0];
	assert_eq!(ended["ending"], "completed");
	let (followup, _) = threads
		.open_conducted(
			"Follow up",
			&format!("Read @T-{}", ended["number"]),
			None,
			&app.runtime.config.scratch_policy,
		)
		.await
		.unwrap();
	assert_eq!(
		threads.request_references(followup.id).await.unwrap()[0]
			.final_answer
			.as_deref(),
		Some("Book the ferry.")
	);
	for (reason, text) in [
		(Some("Open a new Thread"), "Other work"),
		(None, "Continue the trip"),
	] {
		let (status, posted) = request(
			&app,
			&token,
			"POST",
			&format!("/api/threads/{}/channel-messages", thread.id),
			json!({"content":text,"idempotency_key":uuid::Uuid::new_v4()}),
		)
		.await;
		assert_eq!(status, 200, "{posted}");
		let message = serde_json::from_value(posted["message"]["id"].clone()).unwrap();
		threads
			.decide_reopen(thread.id, message, reason)
			.await
			.unwrap();
		assert!(
			threads
				.decide_reopen(thread.id, message, reason)
				.await
				.is_err()
		);
	}
	let seen = app.runtime.store.task(&scope, root.id).await.unwrap();
	assert_eq!(seen.status, aidash_domain::TaskStatus::Open);
	assert_eq!(seen.created_by, root.created_by);
	let (_, board) = request(&app, &token, "GET", &path, Value::Null).await;
	assert!(
		board["planning"]["cards"]
			.as_array()
			.unwrap()
			.iter()
			.any(|card| card["thread_id"] == json!(thread.id))
	);
	assert!(
		store
			.snapshot(&scope, thread.id)
			.await
			.unwrap()
			.messages
			.iter()
			.any(|message| message.completion.is_some() && message.content == "Book the ferry.")
	);
}

#[rstest::rstest]
#[tokio::test]
async fn private_card_is_absent_to_another_member_and_defaults_apply_at_creation(
	#[future] endpoint: EndpointFixture,
) {
	let app = endpoint.await;
	let token = tenant_token(&app.runtime.store, "acme").await;
	replace_policy(&app.runtime.store,"acme",json!({"tenant":"acme","subjects":{"alice":{"kind":"user"},"bob":{"kind":"user"},"outsider":{"kind":"user"}},"policies":[{"id":"all","effect":"allow","subjects":{"any":true},"actions":["*"],"resources":{"kinds":["*"]}},{"id":"no-node","effect":"deny","subjects":{"ids":["outsider"]},"actions":["node.use"],"resources":{"kinds":["node"]}}]})).await;
	let bob = subject_credential(&app.runtime.store, "acme", "bob").await;
	let alice = service(&app, &token).await;
	let threads = service(&app, &bob).await;
	let policy = &app.runtime.config.scratch_policy;
	let (private, _) = alice
		.open_conducted("Private", "Secret request", None, policy)
		.await
		.unwrap();
	let path = format!("/api/nodes/{}/kanban", private.node);
	let (_, own) = request(&app, &token, "GET", &path, Value::Null).await;
	let hidden = own["planning"]["cards"][0]["number"].as_i64().unwrap();
	for path in [
		"/api/threads",
		"/api/tasks",
		"/api/state",
		"/api/events?after=0",
		&path,
	] {
		let (status, body) = request(&app, &bob, "GET", path, Value::Null).await;
		assert_eq!(status, 200, "{body}");
		assert!(
			!body.to_string().contains(&private.id.to_string()),
			"{body}"
		);
	}
	let search = json!({"query":"Secret request","limit":10,"max_tokens":256});
	let hidden_search = request(
		&app,
		&bob,
		"POST",
		&format!("/api/threads/{}/semantic/search", private.id),
		search.clone(),
	)
	.await;
	let missing_search = request(
		&app,
		&bob,
		"POST",
		&format!("/api/threads/{}/semantic/search", uuid::Uuid::new_v4()),
		search,
	)
	.await;
	assert_eq!(hidden_search.0, missing_search.0);
	assert!(!hidden_search.1.to_string().contains("Secret request"));
	let snapshot = |id| format!("/api/threads/{id}");
	let hidden_snapshot = request(&app, &bob, "GET", &snapshot(private.id), Value::Null).await;
	let missing_snapshot = request(
		&app,
		&bob,
		"GET",
		&snapshot(uuid::Uuid::new_v4()),
		Value::Null,
	)
	.await;
	assert_eq!(hidden_snapshot.0, missing_snapshot.0);
	let unavailable = threads
		.open_conducted("ref", &format!("See @T-{hidden}"), None, policy)
		.await
		.unwrap_err();
	let absent = threads
		.open_conducted("ref", "See @T-999999", None, policy)
		.await
		.unwrap_err();
	assert_eq!(unavailable.to_string(), absent.to_string());
	let (status, body) = request(
		&app,
		&token,
		"PUT",
		&format!("/api/nodes/{}/thread-visibility", private.node),
		json!({"node_readable":true}),
	)
	.await;
	assert_eq!(status, 200, "{body}");
	let (public, _) = alice
		.open_conducted("Public", "Shared request", None, policy)
		.await
		.unwrap();
	let (_, board) = request(&app, &bob, "GET", &path, Value::Null).await;
	let cards = board["planning"]["cards"].as_array().unwrap();
	assert_eq!(cards.len(), 1);
	assert_eq!(cards[0]["thread_id"], json!(public.id));
	let outsider = subject_credential(&app.runtime.store, "acme", "outsider").await;
	let outsider_threads = service(&app, &outsider).await;
	assert!(outsider_threads.snapshot(public.id).await.is_err());

	threads
		.open_conducted(
			"ref",
			&format!("See @T-{}", cards[0]["number"]),
			None,
			policy,
		)
		.await
		.unwrap();
}

#[rstest::rstest]
#[tokio::test]
async fn archive_keeps_references_until_the_current_tenant_retention_expires(
	#[future] endpoint: EndpointFixture,
) {
	let app = endpoint.await;
	let store = &app.runtime.store;
	let token = tenant_token(store, "acme").await;
	let threads = service(&app, &token).await;
	let policy = &app.runtime.config.scratch_policy;
	let (a, b) = tokio::join!(
		threads.open_conducted("Older", "古い依頼", None, policy),
		threads.open_conducted("Still open", "Continue", None, policy)
	);
	let ((thread, root), (open, _)) = (a.unwrap(), b.unwrap());
	let path = format!("/api/nodes/{}/kanban", thread.node);
	let (_, board) = request(&app, &token, "GET", &path, Value::Null).await;
	let cards = board["planning"]["cards"].as_array().unwrap();
	assert_eq!(cards.len(), 2);
	assert_ne!(cards[0]["number"], cards[1]["number"]);
	let number = &cards
		.iter()
		.find(|c| c["thread_id"] == json!(thread.id))
		.unwrap()["number"];
	let scope = aidash_application::tenancy::TenancyScope::tenant("acme").unwrap();
	store
		.abandon_task(&scope, root.id, root.revision, "Done")
		.await
		.unwrap();
	let pool = store.pool.fixture_driver();
	let mut tx = pool.begin().await.unwrap();
	sqlx::query("SET LOCAL aidash.scope = 'deployment'")
		.execute(&mut *tx)
		.await
		.unwrap();
	sqlx::query("UPDATE threads SET closed_at = now() - interval '32 days' WHERE id = $1")
		.bind(thread.id)
		.execute(&mut *tx)
		.await
		.unwrap();
	tx.commit().await.unwrap();
	aidash_server::apps::workspaces::services::thread_retention::sweep(store)
		.await
		.unwrap();
	assert!(threads.message(thread.id, "Again").await.is_err());
	let (_, board) = request(&app, &token, "GET", &path, Value::Null).await;
	assert!(board["ended"]["cards"].as_array().unwrap().is_empty());
	assert_eq!(board["planning"]["cards"][0]["thread_id"], json!(open.id));
	let (with_ref, _) = threads
		.open_conducted("Followup", &format!("See @T-{number}"), None, policy)
		.await
		.unwrap();
	let mut tx = pool.begin().await.unwrap();
	sqlx::query("SET LOCAL aidash.scope = 'deployment'")
		.execute(&mut *tx)
		.await
		.unwrap();
	let snapshots = threads.request_references(with_ref.id).await.unwrap();
	assert_eq!(snapshots[0].request.as_deref(), Some("古い依頼"));
	assert_eq!(snapshots[0].title, "Older");
	assert!(snapshots[0].final_answer.is_none());
	sqlx::query("INSERT INTO tenant_execution_settings (tenant,lease_recovery_limit,archived_thread_retention_days,revision,updated_at,updated_by) VALUES ('acme',5,1,1,now(),'alice')").execute(&mut *tx).await.unwrap();
	tx.commit().await.unwrap();
	aidash_server::apps::workspaces::services::thread_retention::sweep(store)
		.await
		.unwrap();
	assert!(threads.snapshot(thread.id).await.is_err());
	assert!(threads.snapshot(open.id).await.is_ok());
	assert!(
		threads
			.open_conducted("Gone", &format!("See @T-{number}"), None, policy)
			.await
			.is_err()
	);
}

#[rstest::rstest]
#[tokio::test]
async fn failed_conducted_root_stays_open_and_direct_card_follows_the_latest_root(
	#[future] endpoint: EndpointFixture,
) {
	let app = endpoint.await;
	let store = &app.runtime.store;
	let scope = aidash_application::tenancy::TenancyScope::tenant("acme").unwrap();
	let token = tenant_token(store, "acme").await;
	let threads = service(&app, &token).await;
	let policy = &app.runtime.config.scratch_policy;
	let direct = threads.create("Direct", None, None, policy).await.unwrap();
	let (conducted, root) = threads
		.open_conducted("Failed", "Try", None, policy)
		.await
		.unwrap();
	store
		.transition(
			&scope,
			root.id,
			root.revision,
			"alice",
			aidash_domain::TaskStatus::Failed,
		)
		.await
		.unwrap();
	let path = format!("/api/nodes/{}/kanban", direct.node);
	let (status, board) = request(&app, &token, "GET", &path, Value::Null).await;
	assert_eq!(status, 200, "{board}");
	assert!(board["doing"]["cards"].as_array().unwrap().is_empty());
	let failed = &board["stuck"]["cards"][0];
	assert_eq!(failed["thread_id"], json!(conducted.id));
	assert!(failed["closed_at"].is_null());
	let input = serde_json::from_value(json!({"title":"First","description":"Request"})).unwrap();
	let prior = threads.create_task(direct.id, &input, None).await.unwrap();
	store
		.abandon_task(&scope, prior.id, prior.revision, "Ended")
		.await
		.unwrap();
	let (_, board) = request(&app, &token, "GET", &path, Value::Null).await;
	assert_eq!(board["ended"]["cards"][0]["thread_id"], json!(direct.id));
	let next = threads.create_task(direct.id, &input, None).await.unwrap();
	assert_ne!(next.id, prior.id);
	let cursor = failed["number"].as_i64().unwrap();
	let (status, board) = request(
		&app,
		&token,
		"GET",
		&format!("{path}?stuck={cursor}"),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{board}");
	assert_eq!(board["doing"]["cards"][0]["thread_id"], json!(direct.id));
	assert!(board["ended"]["cards"].as_array().unwrap().is_empty());
	assert!(board["stuck"]["cards"].as_array().unwrap().is_empty());
}

// The signed peer fixture exercises the receiving Node's production graph projection.
#[path = "../../execution/tests/support/fixtures.rs"]
mod graph_fixture;

#[rstest::rstest]
#[tokio::test]
async fn peer_graph_hides_a_private_card_and_its_root_before_pagination(
	#[future(awt)]
	#[from(graph_fixture::native_application)]
	fixture: graph_fixture::ApplicationFixture,
) {
	let (runtime, url, schema) = fixture.runtime.parts();
	let app = fixture.application;
	let (_, token, visible_task) =
		graph_fixture::bootstrap(&runtime, &app, "http://localhost:1").await;
	let source = graph_fixture::register_source(&runtime, &app, "aidash://card-peer", "acme").await;
	replace_policy(&runtime.store, "acme", json!({"tenant":"acme","subjects":{"alice":{"kind":"user"},"bob":{"kind":"user"}},"policies":[{"id":"all","effect":"allow","subjects":{"any":true},"actions":["*"],"resources":{"kinds":["*"]}}]})).await;
	let Actor::Subject(identity) = (Authorization {
		pool: runtime.store.pool.clone(),
	})
	.authenticate(&token)
	.await
	.unwrap() else {
		panic!("expected subject");
	};
	let threads = Threads {
		store: runtime.store.clone(),
		identity,
	};
	let (private, root) = threads
		.open_conducted(
			"Private graph",
			"Hidden graph work",
			None,
			&runtime.config.scratch_policy,
		)
		.await
		.unwrap();
	let issued = crate::endpoint::issued_credential(&runtime.store, "acme", "bob").await;
	let (status, mapping) = graph_fixture::set_peer_mapping(
		&runtime,
		"acme",
		"alice",
		json!({
			"node":source.receiver.node, "source_node":source.address(), "source_subject":"viewer",
			"credential_id":issued["credential"]["id"], "enabled":true, "expected_revision":0
		}),
	)
	.await;
	assert_eq!(status, 200, "{mapping}");
	let (status, page) = graph_fixture::post_graph(
		&app,
		&source,
		"viewer",
		&json!({
			"subject":"viewer","scope_thread":null,"mode":"mesh","kinds":["thread","task"],
			"relations":["contains"],"hours":0,"limit":80,"cursor":null
		}),
	)
	.await;
	assert_eq!(status, 200, "{page}");
	let page = page.to_string();
	assert!(page.contains(&visible_task.to_string()), "{page}");
	assert!(!page.contains(&private.id.to_string()));
	assert!(!page.contains(&root.id.to_string()));
	graph_fixture::cleanup(runtime, &url, &schema).await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_node_target_opened_over_http_is_a_direct_card(#[future] endpoint: EndpointFixture) {
	let app = endpoint.await;
	let token = tenant_token(&app.runtime.store, "acme").await;
	let node = crate::endpoint::default_node(&app.runtime.store, "acme")
		.await
		.node;
	let (status, opened) = request(
		&app,
		&token,
		"POST",
		"/api/threads",
		json!({"title":"Node conversation","request":"Coordinate work","target_kind":"node",
            "target":{"id":node,"version":"1"}}),
	)
	.await;
	assert_eq!(status, 200, "{opened}");
	assert_eq!(opened["conversation"]["target_kind"], "node");
	assert!(opened["delegation"].is_null());
	let (status, board) = request(
		&app,
		&token,
		"GET",
		&format!("/api/nodes/{node}/kanban"),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{board}");
	let card = &board["doing"]["cards"][0];
	assert_eq!(card["thread_id"], opened["id"]);
	assert_eq!(card["conducted"], false);
}
