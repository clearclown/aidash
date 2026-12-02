//! `scoped/tools/discover` (ADR 0139): a peer sees the receiver's Allowance minus its Block, and
//! a blocked tool looks exactly like one the Allowance never named.
use super::*;

fn registration_path(peer: &Federation) -> String {
	let node = aidash_domain::nodes::NodeName::derived("acme");
	let peer = node_of(peer).replace(':', "%3A").replace('/', "%2F");
	format!("/api/tenants/acme/nodes/{node}/registrations/{peer}")
}

/// The receiver `f` replaces its lists for `peer` at `revision`, which moves to the next one.
async fn set_lists(
	f: &Federation,
	peer: &Federation,
	revision: &mut i64,
	allowance: &[&str],
	block: &[&str],
) {
	let administrator = common::BrowserMapping::new(f, "acme", "alice").await;
	let (status, body) = administrator
		.send(
			"PUT",
			&format!("{}/tool-lists", registration_path(peer)),
			json!({"revision":*revision,"request":{"tools":[],"hosts":[]},"allowance":allowance,"block":block}),
		)
		.await;
	assert_eq!(status, 200, "{body}");
	*revision = body["revision"].as_i64().unwrap_or(*revision + 1);
}

/// What the Home's administrator reads of the receiver's offer, through Federation.
async fn offered(home: &Federation, receiver: &Federation) -> Value {
	let administrator = common::BrowserMapping::new(home, "acme", "alice").await;
	let (status, body) = administrator
		.send(
			"GET",
			&format!("{}/tools", registration_path(receiver)),
			Value::Null,
		)
		.await;
	assert_eq!(status, 200, "{body}");
	body
}

fn keys(discovery: &Value) -> Vec<String> {
	discovery["tools"]
		.as_array()
		.unwrap()
		.iter()
		.map(|tool| tool["key"].as_str().unwrap().to_owned())
		.collect()
}

#[rstest::rstest]
#[tokio::test]
async fn receiver_block_removes_a_tool_from_the_peer_agent_card_until_restored(
	#[future(awt)] scoped_pair: Pair,
) {
	let p = scoped_pair;
	let receiver = node_of(&p.b).parse().unwrap();
	let discover = async || {
		let (status, body) = common::peer_request(
			&p.ba,
			(&p.a, "acme"),
			&receiver,
			"alice",
			"/federation/v0.1/scoped/discover",
			json!({"search":{}}),
		)
		.await;
		assert_eq!(status, 200, "{body}");
		body.as_array()
			.unwrap()
			.iter()
			.find(|entry| entry["id"] == "research")
			.unwrap_or_else(|| panic!("research Agent is missing: {body}"))
			.clone()
	};
	let mut revision = 1;
	let original = discover().await;
	let mut filtered = original.clone();
	let bindings = filtered["config"]["bindings"].as_array_mut().unwrap();
	let original_count = bindings.len();
	bindings.retain(|binding| binding["kind"] != "tool" || binding["target"]["id"] != "http");
	assert_eq!(bindings.len() + 1, original_count);

	set_lists(
		&p.b,
		&p.a,
		&mut revision,
		&["registry:http/*"],
		&["registry:http/invoke"],
	)
	.await;
	assert_eq!(discover().await, filtered);
	set_lists(&p.b, &p.a, &mut revision, &["registry:http/*"], &[]).await;
	assert_eq!(discover().await, original);
	p.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_peer_discovers_the_allowance_minus_the_block_and_cannot_tell_blocked_from_unlisted(
	#[future(awt)] scoped_pair: Pair,
) {
	let p = scoped_pair;
	// Arrange: the receiver allows three tools and blocks one of them.
	let mut revision = 1;
	set_lists(
		&p.b,
		&p.a,
		&mut revision,
		&["task_create", "thread_search", "shell"],
		&["shell"],
	)
	.await;
	// Act
	let blocked = offered(&p.a, &p.b).await;
	let receiver: aidash_domain::nodes::NodeAddress = node_of(&p.b).parse().unwrap();
	let discover = |subject: &'static str| {
		common::peer_request(
			&p.ba,
			(&p.a, "acme"),
			&receiver,
			subject,
			"/federation/v0.1/scoped/tools/discover",
			json!({}),
		)
	};
	let anonymous = discover("").await;
	let direct = discover("alice").await;
	set_lists(
		&p.b,
		&p.a,
		&mut revision,
		&["task_create", "thread_search"],
		&[],
	)
	.await;
	let unlisted = offered(&p.a, &p.b).await;
	set_lists(&p.b, &p.a, &mut revision, &["task_*"], &["task_delegate"]).await;
	let pattern = offered(&p.a, &p.b).await;
	// Assert
	let listed = keys(&blocked);
	assert!(listed.contains(&"task_create".to_owned()), "{blocked}");
	assert!(listed.contains(&"thread_search".to_owned()), "{blocked}");
	assert!(
		!listed.contains(&"shell".to_owned()),
		"the Block wins: {blocked}"
	);
	assert!(
		!listed.contains(&"python".to_owned()),
		"a tool the Allowance never names is not offered: {blocked}"
	);
	assert_eq!(
		anonymous.0, 403,
		"a request that names no person of the peer sees nothing: {}",
		anonymous.1
	);
	assert_eq!(direct.0, 200, "{}", direct.1);
	assert_eq!(
		direct.1, blocked,
		"the Home reads exactly the receiver's answer"
	);
	assert_eq!(
		blocked, unlisted,
		"a blocked tool and an unlisted tool give the same answer"
	);
	let matched = keys(&pattern);
	assert!(matched.contains(&"task_create".to_owned()), "{pattern}");
	assert!(
		!matched.contains(&"task_delegate".to_owned()),
		"a blocked name inside an allowed pattern stays hidden: {pattern}"
	);
	assert!(
		matched.iter().all(|key| key.starts_with("task_")),
		"{pattern}"
	);
	p.close().await;
}
