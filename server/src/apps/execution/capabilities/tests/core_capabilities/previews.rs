//! Preview gateway: session lifetime, host folding and periodic expiry.
use super::*;
use aidash_domain::preview::{PreviewLabel, PreviewSecret, SESSION_SECONDS};
use aidash_server::capabilities::preview_gateway_for_test;
use chrono::{Duration, Utc};

#[rstest::rstest]
#[tokio::test]
async fn deployment_startup_refuses_preview_and_dashboard_domains_on_the_same_site(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: common::RuntimeFixture,
) {
	let (f, url, schema) = runtime.parts();
	let mut settings = common::settings_for(&url);
	settings.deployment.endpoint = "https://dashboard.example.com".into();
	settings.preview.domain = Some("example.com".into());
	let context = reinhardt::test::fixtures::injection_context::default();

	let result =
		aidash_server::bootstrap::initialize(&context, &settings, f.store.pool.connection()).await;
	let Err(error) = result else {
		panic!("startup must refuse the shared site");
	};
	assert_eq!(
		error.to_string(),
		"preview domain and dashboard origin share a registrable domain",
		"{error:?}"
	);
	common::cleanup(f, &url, &schema).await;
}

/// The fixture token's Tenant, subject and credential. The identity type is
/// private to the server crate, so read the credential id from its store.
async fn identity(c: &CoreFixture) -> (String, String, Uuid) {
	let credential: Uuid = sqlx::query_scalar(
		"SELECT id FROM authorization_credentials
		 WHERE tenant = 'acme' AND subject = 'alice' LIMIT 1",
	)
	.fetch_one(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	("acme".into(), "alice".into(), credential)
}

async fn area_and_file(c: &CoreFixture) -> (Uuid, Uuid) {
	let run = admit(c).await;
	let (status, created) = request(
		&c.app,
		&c.token,
		"POST",
		&path_for_patch(run.id),
		json!({"idempotency_key":Uuid::new_v4(),"expected_revision":1,"preconditions":{"index.html":null,"assets/app.js":null},"patch":"*** Begin Patch\n*** Add File: index.html\n+<html>preview</html>\n*** Add File: assets/app.js\n+app()\n*** End Patch"}),
	)
	.await;
	assert_eq!(status, 200, "{created}");
	let (status, area) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("/api/executions/{}/working-area", run.id),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{area}");
	let area_id: Uuid = serde_json::from_value(area["id"].clone()).unwrap();
	let file: Uuid = serde_json::from_value(
		area["manifest"]
			.as_array()
			.unwrap()
			.iter()
			.find(|file| file["path"] == "index.html")
			.unwrap()["file_id"]
			.clone(),
	)
	.unwrap();
	(area_id, file)
}

async fn insert_preview(
	c: &CoreFixture,
	preview: Uuid,
	tenant: &str,
	area: Uuid,
	file: Uuid,
	label: &str,
	subject: &str,
) {
	sqlx::query(
		"INSERT INTO core_previews (id, tenant, kind, area_id, file_id, label, created_by)
		 VALUES ($1, $2, 'file', $3, $4, $5, $6)",
	)
	.bind(preview)
	.bind(tenant)
	.bind(area)
	.bind(file)
	.bind(label)
	.bind(subject)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
}

async fn insert_session(
	c: &CoreFixture,
	preview: Uuid,
	tenant: &str,
	subject: &str,
	credential: Uuid,
	secret: &str,
	expires_at: chrono::DateTime<Utc>,
) {
	sqlx::query(
		"INSERT INTO core_preview_sessions
		 (id, tenant, preview_id, subject, credential_id, origin, digest, served_bytes, expires_at)
		 VALUES ($1, $2, $3, $4, $5, 'https://dashboard.example', $6, 0, $7)",
	)
	.bind(Uuid::new_v4())
	.bind(tenant)
	.bind(preview)
	.bind(subject)
	.bind(credential)
	.bind(PreviewSecret::parse(secret).unwrap().digest())
	.bind(expires_at)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
}

async fn insert_ticket(
	c: &CoreFixture,
	preview: Uuid,
	tenant: &str,
	subject: &str,
	credential: Uuid,
	secret: &str,
	expires_at: chrono::DateTime<Utc>,
) {
	sqlx::query(
		"INSERT INTO core_preview_tickets
		 (id, tenant, preview_id, subject, credential_id, origin, digest, expires_at)
		 VALUES ($1, $2, $3, $4, $5, 'https://dashboard.example', $6, $7)",
	)
	.bind(Uuid::new_v4())
	.bind(tenant)
	.bind(preview)
	.bind(subject)
	.bind(credential)
	.bind(PreviewSecret::parse(secret).unwrap().digest())
	.bind(expires_at)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
}

async fn count(c: &CoreFixture, table: &str) -> i64 {
	sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
		.fetch_one(c.f.store.pool.fixture_driver())
		.await
		.unwrap()
}

fn gateway(c: &CoreFixture) -> std::sync::Arc<dyn aidash_application::preview::Authority> {
	preview_gateway_for_test(c.f.store.clone(), "localhost")
}

#[rstest::rstest]
#[tokio::test]
async fn an_expired_session_is_refused_while_a_live_one_is_served(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let (area, file) = area_and_file(&c).await;
	let (tenant, subject, credential) = identity(&c).await;
	let preview = Uuid::new_v4();
	let label = PreviewLabel::generate().unwrap();
	insert_preview(&c, preview, &tenant, area, file, label.as_str(), &subject).await;
	let expired = "e".repeat(43);
	insert_session(
		&c,
		preview,
		&tenant,
		&subject,
		credential,
		&expired,
		Utc::now() - Duration::seconds(1),
	)
	.await;
	let error = gateway(&c)
		.view(
			&format!("{}.LOCALHOST", label.as_str().to_ascii_uppercase()),
			&expired,
			"/",
		)
		.await
		.unwrap_err();
	assert!(
		matches!(error, aidash_application::Error::Forbidden),
		"an expired cookie is refused: {error}"
	);

	let live = "l".repeat(43);
	insert_session(
		&c,
		preview,
		&tenant,
		&subject,
		credential,
		&live,
		Utc::now() + Duration::seconds(SESSION_SECONDS),
	)
	.await;
	let page = gateway(&c)
		.view(&format!("{}.LOCALHOST", label.as_str()), &live, "/")
		.await
		.unwrap();
	assert!(String::from_utf8(page.bytes).unwrap().contains("preview"));
	c.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_preview_ticket_is_single_use_and_expires(#[future] capability_fixture: CoreFixture) {
	let c = capability_fixture.await;
	let (area, file) = area_and_file(&c).await;
	let (tenant, subject, credential) = identity(&c).await;
	let preview = Uuid::new_v4();
	let label = PreviewLabel::generate().unwrap();
	insert_preview(&c, preview, &tenant, area, file, label.as_str(), &subject).await;
	let ticket = "t".repeat(43);
	insert_ticket(
		&c,
		preview,
		&tenant,
		&subject,
		credential,
		&ticket,
		Utc::now() + Duration::seconds(60),
	)
	.await;
	let host = format!("{}.localhost", label.as_str());
	gateway(&c).exchange(&host, &ticket).await.unwrap();
	assert!(
		matches!(
			gateway(&c).exchange(&host, &ticket).await.unwrap_err(),
			aidash_application::Error::Forbidden
		),
		"a consumed ticket cannot be exchanged twice"
	);
	let expired = "x".repeat(43);
	insert_ticket(
		&c,
		preview,
		&tenant,
		&subject,
		credential,
		&expired,
		Utc::now() - Duration::seconds(1),
	)
	.await;
	assert!(
		matches!(
			gateway(&c).exchange(&host, &expired).await.unwrap_err(),
			aidash_application::Error::Forbidden
		),
		"an expired ticket cannot be exchanged"
	);
	c.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn the_reclamation_sweep_removes_expired_tickets_and_sessions(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let (area, file) = area_and_file(&c).await;
	let (tenant, subject, credential) = identity(&c).await;
	let preview = Uuid::new_v4();
	let label = PreviewLabel::generate().unwrap();
	insert_preview(&c, preview, &tenant, area, file, label.as_str(), &subject).await;
	let expired = Utc::now() - Duration::seconds(1);
	insert_ticket(
		&c,
		preview,
		&tenant,
		&subject,
		credential,
		&"q".repeat(43),
		expired,
	)
	.await;
	insert_session(
		&c,
		preview,
		&tenant,
		&subject,
		credential,
		&"r".repeat(43),
		expired,
	)
	.await;
	insert_session(
		&c,
		preview,
		&tenant,
		&subject,
		credential,
		&"s".repeat(43),
		Utc::now() + Duration::seconds(SESSION_SECONDS),
	)
	.await;
	assert_eq!(count(&c, "core_preview_tickets").await, 1);
	assert_eq!(count(&c, "core_preview_sessions").await, 2);
	let WorkerControl { stop, receiver: rx } = worker_control();
	let worker = tokio::spawn(aidash_server::capabilities::reclamation::run(
		c.f.store.clone(),
		rx,
	));
	tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
	assert_eq!(
		count(&c, "core_preview_tickets").await,
		0,
		"the sweep removes an expired ticket"
	);
	assert_eq!(
		count(&c, "core_preview_sessions").await,
		1,
		"the sweep removes only the expired session"
	);
	let _ = stop.send(true);
	worker.await.unwrap().unwrap();
	c.close().await;
}

/// The dashboard origin a ticket is requested from; it becomes the only
/// origin that may frame the preview (ADR 0068, ADR 0069).
pub(super) const DASHBOARD: &str = "https://dashboard.example";

/// The Preview gateway listening on loopback over this fixture's store, as
/// `RuntimeTasks` starts it in-process. Requests name the preview's subdomain
/// in `Host` themselves, so no resolver needs to know `*.localhost`.
pub(super) struct PreviewGateway {
	pub address: std::net::SocketAddr,
	stop: tokio::sync::watch::Sender<bool>,
	serving: tokio::task::JoinHandle<aidash_integrations::Result<()>>,
	client: reqwest::Client,
}

impl PreviewGateway {
	pub async fn start(c: &CoreFixture, sizes: Option<(usize, usize, usize)>) -> Self {
		let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
		let address = listener.local_addr().unwrap();
		let (stop, stopping) = tokio::sync::watch::channel(false);
		let authority = gateway(c);
		let serving = match sizes {
			Some(sizes) => tokio::spawn(aidash_integrations::preview::serve_with_slot_sizes(
				listener, authority, sizes, stopping,
			)),
			None => tokio::spawn(aidash_integrations::preview::serve(
				listener, authority, stopping,
			)),
		};
		let client = reqwest::Client::builder()
			.no_proxy()
			.redirect(reqwest::redirect::Policy::none())
			// An idle pooled connection would hold one of the gateway's slots.
			.pool_max_idle_per_host(0)
			.timeout(std::time::Duration::from_secs(30))
			.build()
			.unwrap();
		Self {
			address,
			stop,
			serving,
			client,
		}
	}

	pub fn request(
		&self,
		method: reqwest::Method,
		host: &str,
		path: &str,
		cookie: Option<&str>,
	) -> reqwest::RequestBuilder {
		let mut request = self
			.client
			.request(method, format!("http://{}{path}", self.address))
			.header("host", host);
		if let Some(cookie) = cookie {
			request = request.header(
				"cookie",
				format!("{}={cookie}", aidash_domain::preview::COOKIE),
			);
		}
		request
	}

	pub async fn get(&self, host: &str, path: &str, cookie: Option<&str>) -> reqwest::Response {
		self.request(reqwest::Method::GET, host, path, cookie)
			.send()
			.await
			.unwrap()
	}

	/// Exchange `ticket` and return the session cookie's value. The cookie is
	/// `Secure`, so a client jar would not send it back over plain HTTP.
	pub async fn exchange(&self, host: &str, ticket: &str) -> String {
		let response = self
			.get(host, &format!("/__aidash/ticket?t={ticket}"), None)
			.await;
		assert_eq!(response.status(), 303, "the ticket is exchanged once");
		let cookie = response.headers()["set-cookie"].to_str().unwrap();
		cookie
			.split(';')
			.next()
			.unwrap()
			.strip_prefix(&format!("{}=", aidash_domain::preview::COOKIE))
			.unwrap()
			.to_owned()
	}

	pub async fn stop(self) {
		self.stop.send_replace(true);
		self.serving.await.unwrap().unwrap();
	}
}

/// Give the fixture's application a preview domain, as `[preview]` does.
pub(super) fn offer_previews(c: &CoreFixture) -> Federation {
	let mut f = c.f.clone();
	f.config.preview = Some(
		aidash_server::apps::execution::serializers::preview::PreviewConfig {
			domain: "localhost".into(),
			listen: "127.0.0.1:8960".parse().unwrap(),
			in_process: false,
			public_port: None,
			pod_port: 3000,
			federation_hold_days: 30,
		},
	);
	f.store.preview_domain = Some("localhost".into());
	c.app.context.set_singleton(f.clone());
	f
}

/// Ask the dashboard API for a ticket the way the dashboard does.
pub(super) async fn issue_ticket(c: &CoreFixture, path: &str, body: Value) -> (u16, Value) {
	let response = c
		.app
		.raw_http
		.post(c.app.url(path))
		.bearer_auth(&c.token)
		.header("origin", DASHBOARD)
		.json(&body)
		.send()
		.await
		.unwrap();
	let status = response.status().as_u16();
	(status, response.json().await.unwrap())
}

/// The preview's host and the ticket secret from an issued ticket URL.
pub(super) fn ticket_parts(issued: &Value) -> (String, String) {
	let url = reqwest::Url::parse(issued["url"].as_str().unwrap()).unwrap();
	assert_eq!(url.scheme(), "https");
	assert_eq!(url.path(), aidash_domain::preview::TICKET_PATH);
	let ticket = url
		.query_pairs()
		.find(|(name, _)| name == "t")
		.unwrap()
		.1
		.into_owned();
	(url.host_str().unwrap().to_owned(), ticket)
}

/// The headers ADR 0068 and ADR 0069 put on every Preview response.
pub(super) fn assert_confined(response: &reqwest::Response, frame_ancestor: Option<&str>) {
	let headers = response.headers();
	assert_eq!(headers["x-content-type-options"], "nosniff");
	assert_eq!(headers["referrer-policy"], "no-referrer");
	assert_eq!(headers["cache-control"], "no-store");
	assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
	assert_eq!(headers["cross-origin-opener-policy"], "same-origin");
	assert_eq!(headers["origin-agent-cluster"], "?1");
	if let Some(origin) = frame_ancestor {
		let policy = headers["content-security-policy"].to_str().unwrap();
		assert!(policy.contains("default-src 'self'"), "{policy}");
		assert!(policy.contains("connect-src 'self'"), "{policy}");
		assert!(
			policy.contains(&format!("frame-ancestors {origin};")),
			"only the requesting dashboard frames it: {policy}"
		);
	}
}

#[rstest::rstest]
#[tokio::test]
async fn a_file_preview_opens_once_per_ticket_through_the_gateway(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let (area, file) = area_and_file(&c).await;
	offer_previews(&c);
	let gateway = PreviewGateway::start(&c, None).await;
	let ticket = json!({"area_id": area, "file_id": file});

	let (status, issued) = issue_ticket(&c, "/api/previews/tickets", ticket.clone()).await;
	assert_eq!(status, 200, "{issued}");
	let (host, secret) = ticket_parts(&issued);
	assert!(host.ends_with(".localhost"), "{host}");
	let stored: String =
		sqlx::query_scalar("SELECT digest FROM core_preview_tickets WHERE used_at IS NULL")
			.fetch_one(c.f.store.pool.fixture_driver())
			.await
			.unwrap();
	assert_ne!(stored, secret, "only the ticket's digest is stored");

	// A valid ticket becomes a host-only cookie and a redirect to the root.
	let response = gateway
		.get(&host, &format!("/__aidash/ticket?t={secret}"), None)
		.await;
	assert_eq!(response.status(), 303);
	assert_eq!(response.headers()["location"], "/");
	assert_confined(&response, None);
	let set_cookie = response.headers()["set-cookie"]
		.to_str()
		.unwrap()
		.to_owned();
	assert!(
		set_cookie.starts_with("__Host-aidash-preview="),
		"{set_cookie}"
	);
	for attribute in [
		"Path=/",
		"Secure",
		"HttpOnly",
		"SameSite=None",
		"Max-Age=3600",
	] {
		assert!(set_cookie.contains(attribute), "{set_cookie}");
	}
	assert!(!set_cookie.contains("Domain="), "host-only: {set_cookie}");
	let cookie = set_cookie
		.split(';')
		.next()
		.unwrap()
		.split_once('=')
		.unwrap()
		.1
		.to_owned();

	// The same ticket again is refused, as is a request without the cookie.
	let replayed = gateway
		.get(&host, &format!("/__aidash/ticket?t={secret}"), None)
		.await;
	assert_eq!(replayed.status(), 403, "a ticket is single-use");
	assert!(replayed.headers().get("set-cookie").is_none());
	assert_eq!(gateway.get(&host, "/", None).await.status(), 403);
	let missing = gateway.get(&host, "/__aidash/ticket", None).await;
	assert_eq!(missing.status(), 403, "a ticket path without a ticket");
	let posted = gateway
		.request(reqwest::Method::POST, &host, "/__aidash/ticket?t=x", None)
		.send()
		.await
		.unwrap();
	assert_eq!(posted.status(), 405);

	// An expired ticket, and a ticket for another preview's host.
	let (status, second) = issue_ticket(&c, "/api/previews/tickets", ticket.clone()).await;
	assert_eq!(status, 200, "{second}");
	let (same_host, expired) = ticket_parts(&second);
	assert_eq!(same_host, host, "one subdomain per File version");
	sqlx::query(
		"UPDATE core_preview_tickets SET expires_at = now() - interval '1 second' WHERE used_at IS NULL",
	)
	.execute(c.f.store.pool.fixture_driver())
	.await
	.unwrap();
	let response = gateway
		.get(&host, &format!("/__aidash/ticket?t={expired}"), None)
		.await;
	assert_eq!(response.status(), 403, "an expired ticket is refused");
	let (status, third) = issue_ticket(&c, "/api/previews/tickets", ticket).await;
	assert_eq!(status, 200, "{third}");
	let (_, fresh) = ticket_parts(&third);
	let other = format!("{}.localhost", PreviewLabel::generate().unwrap().as_str());
	let response = gateway
		.get(&other, &format!("/__aidash/ticket?t={fresh}"), None)
		.await;
	assert_eq!(
		response.status(),
		403,
		"a ticket opens only its own preview"
	);
	let response = gateway
		.get(
			"dashboard.example",
			&format!("/__aidash/ticket?t={fresh}"),
			None,
		)
		.await;
	assert_eq!(response.status(), 403, "only the preview domain is served");

	// The page, its manifest neighbours, and nothing else.
	let page = gateway.get(&host, "/", Some(&cookie)).await;
	assert_eq!(page.status(), 200);
	assert_confined(&page, Some(DASHBOARD));
	assert_eq!(page.headers()["content-type"], "text/html; charset=utf-8");
	let page = page.text().await.unwrap();
	assert!(page.contains("<html>preview</html>"), "{page}");
	let asset = gateway.get(&host, "/assets/app.js", Some(&cookie)).await;
	assert_eq!(asset.status(), 200);
	assert_confined(&asset, Some(DASHBOARD));
	let asset = asset.text().await.unwrap();
	assert_eq!(asset.trim(), "app()");
	let head = gateway
		.request(reqwest::Method::HEAD, &host, "/", Some(&cookie))
		.send()
		.await
		.unwrap();
	assert_eq!(head.status(), 200);
	assert_eq!(
		head.headers()["content-length"],
		page.len().to_string().as_str()
	);
	// A client normalises `..` away, so only empty segments test the escape here.
	for path in ["/missing.html", "/assets//app.js", "/assets/app.js/"] {
		let response = gateway.get(&host, path, Some(&cookie)).await;
		assert_eq!(response.status(), 404, "{path}");
	}
	let posted = gateway
		.request(reqwest::Method::POST, &host, "/", Some(&cookie))
		.body("x")
		.send()
		.await
		.unwrap();
	assert_eq!(posted.status(), 405, "a File preview only reads");
	assert_eq!(
		gateway
			.get(&host, "/", Some(&"z".repeat(43)))
			.await
			.status(),
		403,
		"an unknown session"
	);

	// One viewing session, holding who viewed and the bytes actually sent.
	let sessions: Vec<(String, String, i64)> =
		sqlx::query_as("SELECT subject, origin, served_bytes FROM core_preview_sessions")
			.fetch_all(c.f.store.pool.fixture_driver())
			.await
			.unwrap();
	assert_eq!(
		sessions,
		vec![(
			"alice".to_owned(),
			DASHBOARD.to_owned(),
			(page.len() + asset.len()) as i64
		)],
		"a session is recorded once, with the bytes of both GETs and none of the HEAD"
	);
	gateway.stop().await;
	c.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn another_preview_is_refused_and_a_revoked_viewer_stops_at_the_next_request(
	#[future] capability_fixture: CoreFixture,
) {
	let mut c = capability_fixture.await;
	let (area, file) = area_and_file(&c).await;
	offer_previews(&c);
	let gateway = PreviewGateway::start(&c, None).await;
	let (status, issued) = issue_ticket(
		&c,
		"/api/previews/tickets",
		json!({"area_id": area, "file_id": file}),
	)
	.await;
	assert_eq!(status, 200, "{issued}");
	let (host, ticket) = ticket_parts(&issued);

	// The dashboard's navigation is cross-site; another preview is same-site.
	let refused = gateway
		.request(
			reqwest::Method::GET,
			&host,
			&format!("/__aidash/ticket?t={ticket}"),
			None,
		)
		.header("sec-fetch-site", "same-site")
		.send()
		.await
		.unwrap();
	assert_eq!(
		refused.status(),
		403,
		"a sibling preview cannot spend a ticket"
	);
	assert_confined(&refused, None);
	let exchanged = gateway
		.request(
			reqwest::Method::GET,
			&host,
			&format!("/__aidash/ticket?t={ticket}"),
			None,
		)
		.header("sec-fetch-site", "cross-site")
		.send()
		.await
		.unwrap();
	assert_eq!(exchanged.status(), 303, "the refusal did not consume it");
	let cookie = exchanged.headers()["set-cookie"]
		.to_str()
		.unwrap()
		.split(';')
		.next()
		.unwrap()
		.split_once('=')
		.unwrap()
		.1
		.to_owned();
	let own = gateway
		.request(reqwest::Method::GET, &host, "/assets/app.js", Some(&cookie))
		.header("sec-fetch-site", "same-origin")
		.send()
		.await
		.unwrap();
	assert_eq!(own.status(), 200, "the page's own requests are same-origin");
	let sibling = gateway
		.request(reqwest::Method::GET, &host, "/", Some(&cookie))
		.header("sec-fetch-site", "SAME-SITE")
		.send()
		.await
		.unwrap();
	assert_eq!(sibling.status(), 403, "even with the viewer's cookie");

	// The cookie is not authority: the next request re-runs the download decision.
	c.policy["policies"].as_array_mut().unwrap().push(json!({
		"id":"no-file-read","effect":"deny","subjects":{"ids":["alice"]},
		"actions":["file.read"],"resources":{"kinds":["working_area"]}
	}));
	common::replace_policy(&c.f.store, "acme", c.policy.clone()).await;
	let revoked = gateway.get(&host, "/", Some(&cookie)).await;
	assert_eq!(revoked.status(), 404, "file.read masks the Working Area");
	assert_confined(&revoked, None);
	let (status, body) = issue_ticket(
		&c,
		"/api/previews/tickets",
		json!({"area_id": area, "file_id": file}),
	)
	.await;
	assert!(
		matches!(status, 403 | 404),
		"no new ticket either: {status} {body}"
	);
	gateway.stop().await;
	c.close().await;
}

/// A Working Area with two HTML pages, each its own File preview, and an asset.
async fn area_with_pages(c: &CoreFixture) -> (Uuid, [Uuid; 2]) {
	let run = admit(c).await;
	let (status, created) = request(
		&c.app,
		&c.token,
		"POST",
		&path_for_patch(run.id),
		json!({"idempotency_key":Uuid::new_v4(),"expected_revision":1,"preconditions":{"index.html":null,"second.html":null,"assets/app.js":null},"patch":"*** Begin Patch\n*** Add File: index.html\n+<html>preview</html>\n*** Add File: second.html\n+<html>second</html>\n*** Add File: assets/app.js\n+app()\n*** End Patch"}),
	)
	.await;
	assert_eq!(status, 200, "{created}");
	let (status, area) = request(
		&c.app,
		&c.token,
		"GET",
		&format!("/api/executions/{}/working-area", run.id),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{area}");
	let file = |path: &str| -> Uuid {
		serde_json::from_value(
			area["manifest"]
				.as_array()
				.unwrap()
				.iter()
				.find(|file| file["path"] == path)
				.unwrap()["file_id"]
				.clone(),
		)
		.unwrap()
	};
	(
		serde_json::from_value(area["id"].clone()).unwrap(),
		[file("index.html"), file("second.html")],
	)
}

/// One HTTP/1.1 exchange on a connection the test keeps, so it knows which
/// connection holds which slot. Returns the status, the lower-case headers
/// and the body.
pub(super) async fn on_connection(
	stream: &mut tokio::net::TcpStream,
	host: &str,
	path: &str,
	cookie: Option<&str>,
) -> (u16, std::collections::HashMap<String, String>, String) {
	use tokio::io::AsyncWriteExt;
	let cookie = cookie
		.map(|value| format!("Cookie: {}={value}\r\n", aidash_domain::preview::COOKIE))
		.unwrap_or_default();
	stream
		.write_all(format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{cookie}\r\n").as_bytes())
		.await
		.unwrap();
	read_response(stream).await
}

/// Read one response head and its `Content-Length` body.
pub(super) async fn read_response(
	stream: &mut tokio::net::TcpStream,
) -> (u16, std::collections::HashMap<String, String>, String) {
	use tokio::io::AsyncReadExt;
	let mut buffer = Vec::new();
	let mut chunk = [0_u8; 4096];
	let read = async {
		loop {
			if let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
				let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
				let mut lines = head.lines();
				let status = lines.next().unwrap().split_whitespace().nth(1).unwrap();
				let headers: std::collections::HashMap<String, String> = lines
					.filter_map(|line| line.split_once(':'))
					.map(|(name, value)| {
						(name.trim().to_ascii_lowercase(), value.trim().to_owned())
					})
					.collect();
				let length: usize = headers
					.get("content-length")
					.map_or(0, |value| value.parse().unwrap());
				while buffer.len() < end + 4 + length {
					let read = stream.read(&mut chunk).await.unwrap();
					assert!(read > 0, "the connection closed inside a body");
					buffer.extend_from_slice(&chunk[..read]);
				}
				let body = String::from_utf8_lossy(&buffer[end + 4..end + 4 + length]).into_owned();
				return (status.parse().unwrap(), headers, body);
			}
			let read = stream.read(&mut chunk).await.unwrap();
			assert!(read > 0, "the connection closed before a response");
			buffer.extend_from_slice(&chunk[..read]);
		}
	};
	tokio::time::timeout(std::time::Duration::from_secs(20), read)
		.await
		.expect("the gateway answers")
}

/// Ticket, exchange and cookie for the File version `file`.
async fn open_file(
	c: &CoreFixture,
	gateway: &PreviewGateway,
	area: Uuid,
	file: Uuid,
) -> (String, String) {
	let (status, issued) = issue_ticket(
		c,
		"/api/previews/tickets",
		json!({"area_id": area, "file_id": file}),
	)
	.await;
	assert_eq!(status, 200, "{issued}");
	let (host, ticket) = ticket_parts(&issued);
	let cookie = gateway.exchange(&host, &ticket).await;
	(host, cookie)
}

#[rstest::rstest]
#[tokio::test]
async fn connection_slots_bound_unsigned_clients_and_each_preview(
	#[future] capability_fixture: CoreFixture,
) {
	let c = capability_fixture.await;
	let (area, files) = area_with_pages(&c).await;
	let (file, page) = (files[0], files[1]);
	offer_previews(&c);
	// Two connections before sign-in, three admitted, two for each preview.
	let gateway = PreviewGateway::start(&c, Some((2, 3, 2))).await;
	let (host, cookie) = open_file(&c, &gateway, area, file).await;
	let connect = || tokio::net::TcpStream::connect(gateway.address);
	// The exchange's own connection gives its slot back once it closes.
	tokio::time::sleep(std::time::Duration::from_millis(200)).await;

	// Each preview has its own few slots; the next connection is told to retry.
	let mut first = connect().await.unwrap();
	let mut second = connect().await.unwrap();
	assert_eq!(
		on_connection(&mut first, &host, "/", Some(&cookie)).await.0,
		200
	);
	assert_eq!(
		on_connection(&mut second, &host, "/", Some(&cookie))
			.await
			.0,
		200
	);
	let mut third = connect().await.unwrap();
	let (status, headers, body) = on_connection(&mut third, &host, "/", Some(&cookie)).await;
	assert_eq!(status, 503, "{body}");
	assert_eq!(body, "preview_connection_limit");
	assert_eq!(headers["retry-after"], "5");
	assert_eq!(headers["connection"], "close");
	assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
	// A kept-alive connection serves its preview again without a new slot.
	assert_eq!(
		on_connection(&mut first, &host, "/assets/app.js", Some(&cookie))
			.await
			.0,
		200
	);
	drop(first);
	let mut fourth = connect().await.unwrap();
	let freed = async {
		loop {
			let (status, _, _) = on_connection(&mut fourth, &host, "/", Some(&cookie)).await;
			if status == 200 {
				return;
			}
			fourth = connect().await.unwrap();
			tokio::time::sleep(std::time::Duration::from_millis(50)).await;
		}
	};
	tokio::time::timeout(std::time::Duration::from_secs(10), freed)
		.await
		.expect("a closed connection gives its slot back");

	// A second preview can serve while the first is full, up to the total ceiling.
	let (page_host, page_cookie) = open_file(&c, &gateway, area, page).await;
	assert_ne!(page_host, host, "each File version has its own subdomain");
	let mut fresh = connect().await.unwrap();
	assert_eq!(
		on_connection(&mut fresh, &page_host, "/", Some(&page_cookie))
			.await
			.0,
		200,
		"a connection of its own serves it"
	);
	let mut over_total_limit = connect().await.unwrap();
	let (status, headers, body) =
		on_connection(&mut over_total_limit, &page_host, "/", Some(&page_cookie)).await;
	assert_eq!((status, body.as_str()), (503, "preview_gateway_busy"));
	assert_eq!(headers["retry-after"], "5");

	// A connection held for one preview may not carry another's requests.
	let (status, headers, body) =
		on_connection(&mut second, &page_host, "/", Some(&page_cookie)).await;
	assert_eq!(status, 421, "{body}");
	assert_eq!(body, "preview_misdirected");
	assert_eq!(headers["connection"], "close");
	let unknown = format!("{}.localhost", PreviewLabel::generate().unwrap().as_str());
	let (status, _, body) = on_connection(&mut fourth, &unknown, "/", Some(&cookie)).await;
	assert_eq!(
		(status, body.as_str()),
		(403, "preview forbidden"),
		"an unknown preview is refused before any slot"
	);
	drop((second, third, fourth, fresh));

	// Before sign-in only a few connections are held; others are answered at once.
	tokio::time::sleep(std::time::Duration::from_millis(200)).await;
	let idle = [connect().await.unwrap(), connect().await.unwrap()];
	tokio::time::sleep(std::time::Duration::from_millis(200)).await;
	// The refusal answers the request head, so the client sends one.
	let mut turned_away = connect().await.unwrap();
	let (status, headers, body) = on_connection(&mut turned_away, &host, "/", None).await;
	assert_eq!(status, 503);
	assert_eq!(body, "preview_gateway_busy");
	assert_eq!(headers["retry-after"], "5");
	drop(idle);
	let served = async {
		loop {
			let mut stream = connect().await.unwrap();
			let (status, _, _) = on_connection(&mut stream, &host, "/", Some(&cookie)).await;
			if status == 200 {
				return;
			}
			tokio::time::sleep(std::time::Duration::from_millis(50)).await;
		}
	};
	tokio::time::timeout(std::time::Duration::from_secs(10), served)
		.await
		.expect("the slots come back when the idle connections close");
	gateway.stop().await;
	c.close().await;
}
