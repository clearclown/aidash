#![allow(clippy::disallowed_methods)] // Fixtures reach the database outside a tenancy scope.
use common::upstream_fixtures;
use futures_util::FutureExt;
#[path = "../../execution/tests/support/fixtures.rs"]
mod common;

use aidash_server::{federation::Federation, registry::Registry};
use common::{bootstrap, request};
use reinhardt_test::msw::{MockResponse, MockServiceWorker, rest};
use serde_json::{Value, json};

use std::sync::{Arc, Mutex};

struct Node {
	f: Federation,
	app: common::TestApplication,
	url: String,
	schema: String,
	_server: upstream_fixtures::FixedServerGuard,
}
impl Node {
	async fn close(self) {
		common::cleanup(self.f, &self.url, &self.schema).await;
	}
}
#[rstest::fixture]
fn graph_runtime(
	#[default("a")] suffix: &str,
	#[from(upstream_fixtures::fixed_listener)] listener: upstream_fixtures::ListenerFuture,
	#[from(common::runtime)] runtime: common::RuntimeFuture,
) -> common::RuntimeFuture {
	let suffix = suffix.to_owned();
	async move {
		let mut owner = runtime.await;
		let f = &mut owner.federation;
		f.config.deployment =
			aidash_domain::nodes::DeploymentId::parse(&format!("aidash://graph-{suffix}")).unwrap();
		f.store.deployment = f.config.deployment.clone();
		f.config.endpoint = format!("http://{}", listener.await.local_addr().unwrap());
		f.config.api_token = format!("peer-graph-{suffix}");
		f.registry = Registry::new(f.store.pool.clone(), &f.config.deployment)
			.unwrap()
			.with_keyless_origins(f.store.keyless.clone());
		owner
	}
	.boxed()
	.shared()
}
#[rstest::fixture]
fn graph_router(
	#[from(common::native_application)] application: common::ApplicationFuture,
) -> upstream_fixtures::RouterFuture {
	async move { application.await.application.native_router() }
		.boxed()
		.shared()
}
#[rstest::fixture]
async fn graph_node(
	#[default("a")] _suffix: &str,
	#[from(upstream_fixtures::fixed_listener)] _listener: upstream_fixtures::ListenerFuture,
	#[from(graph_runtime)]
	#[with(_suffix,_listener.clone())]
	_runtime: common::RuntimeFuture,
	#[from(common::native_application)]
	#[with(Default::default(),aidash_server::sse::Service::new(Default::default()),Arc::new(|r|r),_runtime.clone())]
	_application: common::ApplicationFuture,
	#[from(graph_router)]
	#[with(_application.clone())]
	_router: upstream_fixtures::RouterFuture,
	#[future(awt)]
	#[from(upstream_fixtures::fixed_upstream)]
	#[with(None,_listener.clone(),_router.clone())]
	server: upstream_fixtures::FixedServerGuard,
) -> Node {
	let application = _application.await;
	let (f, url, schema) = application.runtime.parts();
	Node {
		f,
		url,
		schema,
		app: application.application,
		_server: server,
	}
}

/// `local` accepts and addresses `remote`'s default Node.
async fn connect(local: &Node, remote: &Node) {
	common::register_default_node((&local.f, &local.app, "acme"), (&remote.f, "acme")).await;
}

async fn expand(
	node: &Node,
	target: &str,
	token: &str,
	cursor: Option<&str>,
	kinds: &[&str],
) -> (u16, Value) {
	request(
		&node.app,
		token,
		"POST",
		"/api/federation/graph",
		json!({
			"node_id":target,"scope_thread":null,"mode":"mesh",
			"kinds":kinds,"relations":["contains","tool","model"],
			"hours":0,"limit":2,"cursor":cursor,
		}),
	)
	.await
}

#[rstest::rstest]
#[tokio::test]
async fn three_databases_enforce_two_subjects_and_no_transitive_graph(
	#[future(awt)]
	#[from(graph_node)]
	#[with("a")]
	a: Node,
	#[future(awt)]
	#[from(graph_node)]
	#[with("b")]
	b: Node,
	#[future(awt)]
	#[from(graph_node)]
	#[with("c")]
	c: Node,
) {
	let (_, alice_a, _) = bootstrap(&a.f, &a.app, "http://localhost:1").await;
	let _ = bootstrap(&b.f, &b.app, "http://localhost:1").await;
	let _ = bootstrap(&c.f, &c.app, "http://localhost:1").await;
	connect(&a, &b).await;
	connect(&b, &a).await;
	connect(&b, &c).await;
	connect(&c, &b).await;
	let a_node = common::default_node(&a.f.store, "acme").await;
	let b_node = common::default_node(&b.f.store, "acme").await;
	let target = b_node.to_string();
	let (status, a_snapshot) =
		common::get(&a.app, &a.f.config.api_token, "/api/authorization/acme").await;
	assert_eq!(status, 200, "{a_snapshot}");
	let mut a_policy = a_snapshot["bundle"].clone();
	let (status, b_snapshot) =
		common::get(&b.app, &b.f.config.api_token, "/api/authorization/acme").await;
	assert_eq!(status, 200, "{b_snapshot}");
	let mut b_policy = b_snapshot["bundle"].clone();
	a_policy["subjects"]["bob"] = json!({"kind":"user"});
	a_policy["policies"].as_array_mut().unwrap().push(json!({
		"id":"source-registry-deny","effect":"deny","subjects":{"ids":["alice"]},
		"actions":["registry.read"],"resources":{"kinds":["*"]},
	}));
	assert_eq!(
		request(
			&a.app,
			&a.f.config.api_token,
			"POST",
			"/api/authorization/acme",
			json!({"expected_revision":a_snapshot["revision"],"bundle":a_policy})
		)
		.await
		.0,
		200
	);
	let bob_a = common::issued_credential(&a.f.store, "acme", "bob").await;
	let bob_a = bob_a["token"].as_str().unwrap().to_owned();

	b_policy["subjects"]["bob"] = json!({"kind":"user"});
	b_policy["policies"] = json!([
		{"id":"alice-full","effect":"allow","subjects":{"ids":["alice"]},"actions":["*"],"resources":{"kinds":["*"]}},
		{"id":"bob-graph","effect":"allow","subjects":{"ids":["bob"]},"actions":["federation.graph.read","thread.read","task.read"],"resources":{"kinds":["*"]}},
	]);
	assert_eq!(
		request(
			&b.app,
			&b.f.config.api_token,
			"POST",
			"/api/authorization/acme",
			json!({"expected_revision":b_snapshot["revision"],"bundle":b_policy})
		)
		.await
		.0,
		200
	);
	let alice_b = common::issued_credential(&b.f.store, "acme", "alice").await;
	let bob_b = common::issued_credential(&b.f.store, "acme", "bob").await;
	for (subject, credential) in [("alice", &alice_b), ("bob", &bob_b)] {
		let (status, mapping) = common::set_peer_mapping(
			&b.f,
			"acme",
			"alice",
			json!({
				"node":b_node.node,"source_node":a_node,"source_subject":subject,
				"credential_id":credential["credential"]["id"],"enabled":true,"expected_revision":0,
			}),
		)
		.await;
		assert_eq!(status, 200, "{mapping}");
	}
	let hidden = json!({"id":"hidden","version":"1.0.0","kind":"agent","name":{"en":"Hidden B Agent"},
		"description":{"en":"private"},"capabilities":[],"languages":["en"],"schema":{"type":"object"},
		"config":{"model":{"id":"model","version":"1.0.0"},"instructions":"private","bindings":[],"remove_default":[]}});
	b.f.registry
		.register(
			&aidash_domain::tenancy::TenantName::new("acme").unwrap(),
			serde_json::from_value(hidden).unwrap(),
		)
		.await
		.unwrap();

	let peers = request(
		&a.app,
		&alice_a,
		"GET",
		"/api/federation/graph/peers",
		Value::Null,
	)
	.await;
	assert_eq!(peers.0, 200);
	assert_eq!(peers.1, json!([{"node_id":target}]));
	let (status, alice_page) = expand(
		&a,
		&target,
		&alice_a,
		None,
		&["thread", "task", "agent", "tool", "model"],
	)
	.await;
	assert_eq!(status, 200, "{alice_page}");
	assert_eq!(alice_page["unconfirmed"], json!([]));
	assert!(!alice_page.to_string().contains("aidash://graph-c"));
	assert!(!alice_page.to_string().contains("Hidden B Agent"));
	let mut alice_nodes = alice_page["nodes"].as_array().unwrap().clone();
	let mut cursor = alice_page["next_cursor"].as_str().map(str::to_owned);
	let first_cursor = cursor.clone();
	while let Some(token) = cursor {
		let (status, page) = expand(
			&a,
			&target,
			&alice_a,
			Some(&token),
			&["thread", "task", "agent", "tool", "model"],
		)
		.await;
		assert_eq!(status, 200, "{page}");
		alice_nodes.extend(page["nodes"].as_array().unwrap().clone());
		cursor = page["next_cursor"].as_str().map(str::to_owned);
	}
	assert!(
		alice_nodes
			.iter()
			.any(|node| node["kind"] == "agent" && node["resource_id"] == "research")
	);
	assert!(
		alice_nodes
			.iter()
			.any(|node| node["kind"] == "thread" && node["name"]["en"] == "Approved task")
	);
	assert!(
		!alice_nodes
			.iter()
			.any(|node| node["resource_id"] == "hidden")
	);
	assert!(first_cursor.is_some());
	let stolen = first_cursor.as_deref().unwrap();
	assert_eq!(
		expand(
			&a,
			&target,
			&bob_a,
			Some(stolen),
			&["thread", "task", "agent", "tool", "model"]
		)
		.await
		.0,
		403
	);
	assert_eq!(
		expand(&a, &target, &alice_a, Some(stolen), &["agent"])
			.await
			.0,
		403
	);
	assert_eq!(
		expand(
			&a,
			&target,
			&alice_a,
			Some(stolen),
			&["thread", "task", "agent", "tool", "model"]
		)
		.await
		.0,
		200
	);
	let mut bob_nodes = Vec::new();
	let mut cursor = None;
	loop {
		let (status, page) = expand(
			&a,
			&target,
			&bob_a,
			cursor.as_deref(),
			&["thread", "task", "agent", "tool", "model"],
		)
		.await;
		assert_eq!(status, 200, "{page}");
		bob_nodes.extend(page["nodes"].as_array().unwrap().clone());
		cursor = page["next_cursor"].as_str().map(str::to_owned);
		if cursor.is_none() {
			break;
		}
	}
	assert!(bob_nodes.iter().any(|node| node["kind"] == "thread"));
	assert!(!bob_nodes.iter().any(|node| node["kind"] == "agent"));
	aidash_server::authorization::Authorization {
		pool: b.f.store.pool.clone(),
	}
	.set_catalog(
		"acme",
		&aidash_domain::nodes::NodeName::derived("acme"),
		&aidash_server::registry::EntityRef {
			id: "research".into(),
			version: "1.0.0".into(),
		},
		1,
		false,
		"deployment_administrator",
	)
	.await
	.unwrap();
	assert_eq!(
		expand(
			&a,
			&target,
			&alice_a,
			Some(stolen),
			&["thread", "task", "agent", "tool", "model"]
		)
		.await
		.0,
		409
	);
	let (status, denied) = common::set_peer_mapping(
		&b.f,
		"acme",
		"alice",
		json!({
			"node":b_node.node,"source_node":a_node,"source_subject":"alice",
			"credential_id":alice_b["credential"]["id"],"enabled":false,"expected_revision":1,
		}),
	)
	.await;
	assert_eq!(status, 200, "{denied}");
	assert_eq!(expand(&a, &target, &alice_a, None, &["agent"]).await.0, 403);
	let (status, _) = common::set_peer_mapping(
		&b.f,
		"acme",
		"alice",
		json!({
			"node":b_node.node,"source_node":a_node,"source_subject":"alice",
			"credential_id":alice_b["credential"]["id"],"enabled":true,"expected_revision":2,
		}),
	)
	.await;
	assert_eq!(status, 200);
	common::set_node_enabled((&a.f, &a.app, "acme"), (&b.f, "acme"), false, 1).await;
	assert_eq!(expand(&a, &target, &alice_a, None, &["agent"]).await.0, 403);
	common::set_node_enabled((&a.f, &a.app, "acme"), (&b.f, "acme"), true, 2).await;
	common::set_node_enabled((&b.f, &b.app, "acme"), (&a.f, "acme"), false, 1).await;
	assert_eq!(expand(&a, &target, &alice_a, None, &["agent"]).await.0, 403);
	common::set_node_enabled((&b.f, &b.app, "acme"), (&a.f, "acme"), true, 2).await;
	// Revoking a Tenant's credential is a member's act through a Mapping, or the
	// host's through the service; never an HTTP Deployment Administrator's (#484).
	aidash_server::authorization::Authorization {
		pool: b.f.store.pool.clone(),
	}
	.revoke_credential(
		"acme",
		alice_b["credential"]["id"]
			.as_str()
			.unwrap()
			.parse()
			.unwrap(),
	)
	.await
	.unwrap();
	assert_eq!(expand(&a, &target, &alice_a, None, &["agent"]).await.0, 403);

	// With Federation off, A refuses before any network call: B would answer
	// 403 for the revoked credential, but A answers 503 itself (#638).
	let mut disabled = a.f.clone();
	disabled.store.egress.enabled = false;
	a.app.context.set_singleton(disabled);
	let (status, body) = expand(&a, &target, &alice_a, None, &["agent"]).await;
	assert_eq!(status, 503, "{body}");
	assert_eq!(body["error"], "federation_disabled");

	a.close().await;
	b.close().await;
	c.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn graph_expansion_discards_a_peers_out_of_scope_projection_and_can_retry(
	#[future(awt)]
	#[from(graph_node)]
	#[with("a")]
	a: Node,
) {
	let (_, alice, _) = bootstrap(&a.f, &a.app, "http://localhost:1").await;
	let source = common::default_node(&a.f.store, "acme").await;
	let deployment = "aidash://graph-peer";
	let node = aidash_domain::nodes::NodeName::derived("acme");
	let target = format!("{deployment}/{node}");
	let key = common::peering::KeyFile::generate();
	let key_id = key.key_id();
	let worker = MockServiceWorker::new();
	worker.start().await;
	worker.handle(
		rest::get("/.well-known/aidash").respond(MockResponse::json(json!({
			"id": deployment, "endpoint": worker.url(),
			"protocol_version": aidash_server::config::PROTOCOL_VERSION,
			"key": {"id": key_id, "public_key_pem": key.public_key_pem()}
		}))),
	);
	common::peering::permit(&a.f, &worker.url());
	let (status, registered) = common::BrowserMapping::new(&a.f, "acme", "alice")
		.await
		.send(
			"POST",
			&common::peering::registration_path("acme", source.node.as_str()),
			common::peering::registration(&target, Some((&worker.url(), &key_id))),
		)
		.await;
	assert_eq!(status, 200, "{registered}");

	let thread = uuid::Uuid::new_v4();
	let id = json!(["resource", target, "thread", thread]).to_string();
	let task = uuid::Uuid::new_v4();
	let task_id = json!(["resource", target, "task", task]).to_string();
	let at = chrono::Utc::now();
	let good = json!({
		"node_id": target, "generation": format!("sha256:{}", "a".repeat(64)),
		"checked_at": at,
		"nodes": [{"id":id,"node_id":target,"kind":"thread","name":{"en":"Peer thread"},
			"resource_id":thread,"version":null,"thread_id":thread,"status":null,"at":at},
			{"id":task_id,"node_id":target,"kind":"task","name":{"en":"Peer task"},
			"resource_id":task,"version":null,"thread_id":thread,"status":"OPEN","at":at}],
		"edges":[{"source":id,"target":task_id,"relation":"contains","layer":"configuration"}],
		"activity":[{"kind":"task.created","at":at,"reference":task_id}],
		"activity_more":false,"activity_cursor":null,
		"unconfirmed":[{"node":target,"kind":"task","thread_id":thread,"count":1}],
		"next_cursor":null
	});
	let current = Arc::new(Mutex::new((200, good.clone())));
	let reply = current.clone();
	let path = "/federation/v0.1/scoped/graph";
	worker.handle(rest::post(path).respond_with(move |_| {
		let (status, page) = &*reply.lock().unwrap();
		MockResponse::json(page.clone()).with_status(*status)
	}));

	let kinds = ["thread", "task"];
	let (status, page) = expand(&a, &target, &alice, None, &kinds).await;
	assert_eq!(status, 200, "{page}");
	assert_eq!(page["nodes"], good["nodes"]);
	assert_eq!(page["edges"], good["edges"]);
	assert_eq!(page["activity"], good["activity"]);
	assert_eq!(page["unconfirmed"], good["unconfirmed"]);

	for (case, pointer, invalid) in [
		(
			"third Node in an outage marker",
			"/unconfirmed/0/node",
			json!("aidash://other"),
		),
		("zero unconfirmed count", "/unconfirmed/0/count", json!(0)),
		(
			"unbounded unconfirmed count",
			"/unconfirmed/0/count",
			json!(4097),
		),
		(
			"third Node in a graph node",
			"/nodes/0/node_id",
			json!("aidash://other"),
		),
		(
			"unrequested graph kind",
			"/nodes/0/kind",
			json!("conversation"),
		),
		("forged identity", "/nodes/0/id", json!("foreign-key")),
		(
			"duplicate identity",
			"/nodes",
			json!([good["nodes"][0], good["nodes"][0]]),
		),
		(
			"dangling activity",
			"/activity",
			json!([{"kind":"thread.updated","at":at,"reference":"absent"}]),
		),
		(
			"dangling edge",
			"/edges",
			json!([{"source":id,"target":"absent","relation":"contains","layer":"activity"}]),
		),
		(
			"unrequested edge",
			"/edges",
			json!([{"source":id,"target":id,"relation":"hosts","layer":"activity"}]),
		),
		(
			"invalid edge layer",
			"/edges",
			json!([{"source":id,"target":id,"relation":"contains","layer":"unknown"}]),
		),
		(
			"missing activity continuation",
			"/activity_more",
			json!(true),
		),
		("invalid generation", "/generation", json!("sha256:bad")),
	] {
		let mut page = good.clone();
		*page.pointer_mut(pointer).unwrap() = invalid;
		*current.lock().unwrap() = (200, page);
		let (status, body) = expand(&a, &target, &alice, None, &kinds).await;
		assert_eq!(status, 500, "{case}: {body}");
		assert_eq!(
			body,
			json!({"error":"operation failed; see server logs"}),
			"{case}"
		);
	}

	*current.lock().unwrap() = (503, Value::Null);
	let (status, outage) = expand(&a, &target, &alice, None, &kinds).await;
	assert_eq!(status, 500, "{outage}");
	*current.lock().unwrap() = (200, good.clone());
	let (status, retried) = expand(&a, &target, &alice, None, &kinds).await;
	assert_eq!(status, 200, "{retried}");
	assert_eq!(retried, page);
	worker.calls_to(path).assert_count(16);
	a.close().await;
}
