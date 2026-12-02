//! Federation File preview retention (ADR 0095): a Home message that cites a
//! File version of a Run another Node executes asks that hosting Node to hold
//! it for its configured number of days, and deleting the Home's Thread asks it
//! to let go.
use super::*;

/// Give the hosting Node a preview domain and its File Retention Rule, and pin
/// the Home's dashboard origin in its Node Registration, as `[preview]` and a
/// registration that names its dashboard would.
async fn host_previews(p: &Pair, hold_days: i64) -> Federation {
	let mut b = p.b.clone();
	b.config.preview = Some(
		aidash_server::apps::execution::serializers::preview::PreviewConfig {
			domain: "localhost".into(),
			listen: "127.0.0.1:8960".parse().unwrap(),
			in_process: false,
			public_port: None,
			pod_port: 3000,
			federation_hold_days: hold_days,
		},
	);
	b.store.preview_domain = Some("localhost".into());
	p.ba.context.set_singleton(b.clone());
	sqlx::query(
		"UPDATE node_registrations SET source_dashboard_origin = $1 WHERE source_node = $2",
	)
	.bind(&p.a.config.dashboard_origin)
	.bind(node_of(&p.a))
	.execute(p.b.store.pool.fixture_driver())
	.await
	.unwrap();
	b
}

/// Publish one HTML File version in the hosting Node's receiving Working Area,
/// as the Run's own patch would leave it.
async fn publish_on_host(p: &Pair, area: Uuid, file: Uuid) {
	let pool = p.b.store.pool.fixture_driver();
	let revision: i64 = sqlx::query_scalar("SELECT revision FROM core_areas WHERE id = $1")
		.bind(area)
		.fetch_one(pool)
		.await
		.unwrap();
	let digest = seed_fixture_blob(&p.b, file).await;
	let mut tx = pool.begin().await.unwrap();
	sqlx::query(
		"INSERT INTO core_objects (id, tenant, area_id, kind, digest, size)
		 VALUES ($1, 'acme', $2, 'working', $3, 4)",
	)
	.bind(file)
	.bind(area)
	.bind(&digest)
	.execute(&mut *tx)
	.await
	.unwrap();
	let manifest = json!([{
		"file_id": file, "path": "report.html",
		"digest": digest, "size": 4, "media_type": "text/html", "scope": "working",
		"provenance": {"kind": "working", "area_id": area},
	}]);
	sqlx::query(
		"INSERT INTO core_manifest_revisions (tenant, area_id, revision, manifest)
		 VALUES ('acme', $1, $2, $3)",
	)
	.bind(area)
	.bind(revision + 1)
	.bind(&manifest)
	.execute(&mut *tx)
	.await
	.unwrap();
	sqlx::query("UPDATE core_areas SET revision = $2 WHERE id = $1")
		.bind(area)
		.bind(revision + 1)
		.execute(&mut *tx)
		.await
		.unwrap();
	tx.commit().await.unwrap();
}

async fn host_holds(
	p: &Pair,
	area: Uuid,
) -> Vec<(
	String,
	String,
	Option<String>,
	chrono::DateTime<chrono::Utc>,
)> {
	sqlx::query_as(
		"SELECT holder_kind, holder_id, peer, expires_at FROM core_retention_holds
		 WHERE area_id = $1 ORDER BY created_at",
	)
	.bind(area)
	.fetch_all(p.b.store.pool.fixture_driver())
	.await
	.unwrap()
}

#[rstest::rstest]
#[tokio::test]
async fn a_cited_remote_file_version_is_held_on_its_node_until_the_home_thread_is_deleted(
	#[with(false, false, false, false, (false, false, 32), false, false, false, true, true)]
	#[future(awt)]
	scoped_pair: Pair,
) {
	let p = scoped_pair;
	p.step().await;
	p.step().await;
	let host = host_previews(&p, 30).await;
	let (status, inspection) = request(
		&p.aa,
		&p.token,
		"GET",
		&format!("/api/executions/{}/remote-preview", p.admission),
		json!(null),
	)
	.await;
	assert_eq!(status, 200, "{inspection}");
	assert_eq!(inspection["preview_available"], true, "{inspection}");
	let area: Uuid = serde_json::from_value(inspection["area_id"].clone()).unwrap();
	let file = Uuid::new_v4();
	publish_on_host(&p, area, file).await;
	let thread =
		p.a.store
			.task(&TEST_FIXTURE, p.task)
			.await
			.unwrap()
			.thread_id;
	let cite = async |area: Uuid, file: Uuid| {
		request(
			&p.aa,
			&p.token,
			"POST",
			&format!("/api/threads/{thread}/channel-messages"),
			json!({
				"content": "See the report",
				"idempotency_key": Uuid::new_v4(),
				"file_versions": [{"area_id": area, "file_id": file, "run_id": p.admission}],
			}),
		)
		.await
	};

	// A citation naming another Working Area than the Run's is refused there.
	let (status, body) = cite(Uuid::new_v4(), file).await;
	assert_eq!(status, 403, "{body}");
	assert!(host_holds(&p, area).await.is_empty());
	// A version the Working Area never had is unavailable, and nothing is held.
	let (status, body) = cite(area, Uuid::new_v4()).await;
	assert_eq!(status, 404, "{body}");
	assert_eq!(body["error"], "remote preview resource unavailable");
	assert!(host_holds(&p, area).await.is_empty());

	// The cited version is held on H for its File Retention Rule.
	let before = chrono::Utc::now();
	let (status, message) = cite(area, file).await;
	assert_eq!(status, 200, "{message}");
	let holds = host_holds(&p, area).await;
	assert_eq!(holds.len(), 1, "{holds:?}");
	let (kind, reference, peer, expires_at) = &holds[0];
	assert_eq!(kind, "federation");
	assert_eq!(peer.as_deref(), Some(node_of(&p.a).as_str()));
	assert!(
		reference.ends_with(&format!(":{file}")) && reference.starts_with(&node_of(&p.a)),
		"{reference}"
	);
	let hours = (*expires_at - before).num_hours();
	assert!(
		(30 * 24 - 1..=30 * 24 + 1).contains(&hours),
		"held for 30 days: {expires_at}"
	);

	// Publish a new revision at the same path. The Home's citation must
	// still resolve the held manifest and return the bytes of its old version.
	// The fixture blobs contain the first four UUID bytes.
	let mut replacement = *file.as_bytes();
	replacement[0] ^= 1;
	publish_on_host(&p, area, Uuid::from_bytes(replacement)).await;
	open_on_host(&p, host, area, file).await;

	// Deleting the Home's Thread notifies H, which releases the hold.
	let (status, body) = request(
		&p.aa,
		&p.token,
		"POST",
		&format!("/api/threads/{thread}/delete"),
		json!({"idempotency_key": Uuid::new_v4(), "files": []}),
	)
	.await;
	assert_eq!(status, 200, "{body}");
	assert!(
		host_holds(&p, area).await.is_empty(),
		"the release notification removes H's hold"
	);
	p.close().await;
}

/// V asks H for a File preview ticket and the viewer spends it at H's Preview
/// gateway (ADR 0068, ADR 0095): H pins V's registered dashboard as the only
/// origin that may frame it, and records the viewing session as the peer's.
async fn open_on_host(p: &Pair, host_node: Federation, area: Uuid, file: Uuid) {
	let tickets = format!("/api/executions/{}/preview-tickets", p.admission);
	let target = |area: Uuid| json!({"kind": "file", "area_id": area, "file_id": file});
	let (status, body) = request(&p.aa, &p.token, "POST", &tickets, target(Uuid::new_v4())).await;
	assert_eq!(status, 403, "only the Run's own Working Area: {body}");
	let (status, ticket) = request(&p.aa, &p.token, "POST", &tickets, target(area)).await;
	assert_eq!(status, 200, "{ticket}");
	assert_eq!(ticket["preview_domain"], "localhost");
	let url = reqwest::Url::parse(ticket["url"].as_str().unwrap()).unwrap();
	let host = url.host_str().unwrap().to_owned();
	assert!(host.ends_with(".localhost"), "{host}");
	let secret = url
		.query_pairs()
		.find(|(name, _)| name == "t")
		.unwrap()
		.1
		.into_owned();

	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let address = listener.local_addr().unwrap();
	let (stop, stopping) = tokio::sync::watch::channel(false);
	let gateway = tokio::spawn(aidash_integrations::preview::serve(
		listener,
		aidash_server::capabilities::federation_preview_gateway_for_test(host_node, "localhost"),
		stopping,
	));
	let client = reqwest::Client::builder()
		.no_proxy()
		.redirect(reqwest::redirect::Policy::none())
		.build()
		.unwrap();
	let get = |path: String, cookie: Option<String>| {
		let mut request = client
			.get(format!("http://{address}{path}"))
			.header("host", &host);
		if let Some(cookie) = cookie {
			request = request.header("cookie", cookie);
		}
		request.send()
	};
	let exchanged = get(format!("/__aidash/ticket?t={secret}"), None)
		.await
		.unwrap();
	assert_eq!(exchanged.status(), 303);
	let cookie = exchanged.headers()["set-cookie"]
		.to_str()
		.unwrap()
		.split(';')
		.next()
		.unwrap()
		.to_owned();
	let page = get("/".into(), Some(cookie)).await.unwrap();
	assert_eq!(page.status(), 200);
	assert_eq!(page.headers()["content-type"], "text/html; charset=utf-8");
	let policy = page.headers()["content-security-policy"]
		.to_str()
		.unwrap()
		.to_owned();
	let home = aidash_domain::preview::origin(&p.a.config.dashboard_origin).unwrap();
	assert!(
		policy.contains(&format!("frame-ancestors {home};")),
		"only the Home's dashboard frames it: {policy}"
	);
	assert_eq!(&page.bytes().await.unwrap()[..], &file.as_bytes()[..4]);
	let sessions: Vec<(String, Option<String>, Option<Uuid>)> =
		sqlx::query_as("SELECT origin, peer_sender, peer_run_id FROM core_preview_sessions")
			.fetch_all(p.b.store.pool.fixture_driver())
			.await
			.unwrap();
	assert_eq!(sessions.len(), 1, "{sessions:?}");
	assert_eq!(sessions[0].0, home);
	assert!(
		sessions[0].1.is_some(),
		"the session is the peer's: {sessions:?}"
	);
	assert_eq!(sessions[0].2, Some(p.admission));
	stop.send_replace(true);
	gateway.await.unwrap().unwrap();
}
