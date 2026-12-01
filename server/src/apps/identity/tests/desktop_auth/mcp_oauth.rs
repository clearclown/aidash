//! MCP client sign-in token endpoint (`/oauth/token`): code exchange and
//! refresh rotation. The pending request is written directly, standing in for
//! `/oauth/authorize` and consent, which fetch client metadata over HTTPS.
use super::*;

const CLIENT: &str = "https://client.example/oauth/metadata.json";
const REDIRECT: &str = "http://127.0.0.1:43123/callback";

fn form(pairs: &[(&str, &str)]) -> String {
	let mut url = reqwest::Url::parse("http://form.invalid/").unwrap();
	url.query_pairs_mut().extend_pairs(pairs);
	url.query().unwrap_or_default().to_owned()
}

async fn token(app: &common::TestApplication, pairs: &[(&str, &str)]) -> (u16, Value) {
	let response = request(
		app,
		"POST",
		"/oauth/token",
		&[("content-type", "application/x-www-form-urlencoded")],
		form(pairs),
	)
	.await;
	let status = response.status().as_u16();
	let body = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
	(status, body)
}

/// An approved request for the fixture's browser session, as consent leaves it.
async fn approved_request(
	f: &aidash_server::federation::Federation,
	code: &str,
	verifier: &str,
	expires_at: &str,
) {
	// The fixture holds a single browser session.
	let browser = Query::select()
		.column(Alias::new("id"))
		.from(Alias::new("dashboard_sessions"))
		.and_where(Expr::col(Alias::new("desktop")).eq(false))
		.to_string(PostgresQueryBuilder);
	let browser: Uuid = sqlx::query_scalar(&browser)
		.fetch_one(f.store.pool.driver())
		.await
		.unwrap();
	let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
	let query = Query::insert()
		.into_table(Alias::new("mcp_authorization_requests"))
		.columns(
			[
				"id",
				"client_id",
				"client_name",
				"redirect_uri",
				"challenge",
				"resource",
				"origin",
				"browser_session_id",
				"code_hash",
				"expires_at",
			]
			.map(Alias::new),
		)
		.from_subquery(
			Query::select()
				.expr(Expr::val(Uuid::new_v4()))
				.expr(Expr::val(CLIENT))
				.expr(Expr::val("Fixture client"))
				.expr(Expr::val(REDIRECT))
				.expr(Expr::val(challenge))
				.expr(Expr::val(format!("{ORIGIN}/mcp")))
				.expr(Expr::val(ORIGIN))
				.expr(Expr::val(browser))
				.expr(Expr::val(Sha256::digest(code.as_bytes()).to_vec()))
				.expr(Expr::cust(expires_at))
				.to_owned(),
		)
		.to_string(PostgresQueryBuilder);
	sqlx::query(&query)
		.execute(f.store.pool.driver())
		.await
		.unwrap();
}

fn exchange<'a>(code: &'a str, verifier: &'a str) -> [(&'a str, &'a str); 5] {
	[
		("grant_type", "authorization_code"),
		("code", code),
		("code_verifier", verifier),
		("redirect_uri", REDIRECT),
		("client_id", CLIENT),
	]
}

fn refresh(token: &str) -> [(&str, &str); 3] {
	[
		("grant_type", "refresh_token"),
		("refresh_token", token),
		("client_id", CLIENT),
	]
}

/// Whether the MCP sign-in (its dashboard session) has been revoked.
async fn sign_in_revoked(f: &aidash_server::federation::Federation) -> bool {
	let query = Query::select()
		.expr(Expr::col(Alias::new("revoked_at")).is_not_null())
		.from(Alias::new("dashboard_sessions"))
		.and_where(
			Expr::col(Alias::new("id")).in_subquery(
				Query::select()
					.column(Alias::new("session_id"))
					.from(Alias::new("mcp_sessions"))
					.to_owned(),
			),
		)
		.to_string(PostgresQueryBuilder);
	sqlx::query_scalar(&query)
		.fetch_one(f.store.pool.driver())
		.await
		.unwrap()
}

fn invalid_grant((status, body): (u16, Value)) {
	assert_eq!(status, 400, "{body}");
	assert_eq!(body["error"], "invalid_grant", "{body}");
}

#[rstest::rstest]
#[tokio::test]
async fn mcp_code_needs_its_verifier_works_once_and_expires(
	#[future(awt)]
	#[from(desktop_fixture)]
	fixture: common::ApplicationFixture,
) {
	let (f, url, schema) = fixture.runtime.parts();
	let app = fixture.application;
	let verifier = "v".repeat(64);
	approved_request(
		&f,
		"live-code",
		&verifier,
		"clock_timestamp()+interval '60 seconds'",
	)
	.await;
	invalid_grant(token(&app, &exchange("live-code", &"w".repeat(64))).await);
	let (status, tokens) = token(&app, &exchange("live-code", &verifier)).await;
	assert_eq!(
		status, 200,
		"a mismatched verifier leaves the code usable: {tokens}"
	);
	assert!(tokens["access_token"].as_str().is_some());
	invalid_grant(token(&app, &exchange("live-code", &verifier)).await);

	approved_request(
		&f,
		"old-code",
		&verifier,
		"clock_timestamp()-interval '1 second'",
	)
	.await;
	invalid_grant(token(&app, &exchange("old-code", &verifier)).await);
	common::cleanup(f, &url, &schema).await;
}

#[rstest::rstest]
#[tokio::test]
async fn mcp_refresh_recovers_only_briefly_then_ends_the_sign_in(
	#[future(awt)]
	#[from(desktop_fixture)]
	fixture: common::ApplicationFixture,
) {
	let (f, url, schema) = fixture.runtime.parts();
	let app = fixture.application;
	let verifier = "v".repeat(64);
	approved_request(
		&f,
		"code",
		&verifier,
		"clock_timestamp()+interval '60 seconds'",
	)
	.await;
	let (status, first) = token(&app, &exchange("code", &verifier)).await;
	assert_eq!(status, 200, "{first}");
	let first = first["refresh_token"].as_str().unwrap().to_owned();

	let (status, second) = token(&app, &refresh(&first)).await;
	assert_eq!(status, 200, "{second}");
	let second = second["refresh_token"].as_str().unwrap().to_owned();
	// The response carrying `second` was lost: the client retries with `first`.
	let (status, recovered) = token(&app, &refresh(&first)).await;
	assert_eq!(
		status, 200,
		"a lost response is recoverable at once: {recovered}"
	);
	let recovered = recovered["refresh_token"].as_str().unwrap().to_owned();
	assert_ne!(recovered, second);
	invalid_grant(token(&app, &refresh(&second)).await);

	assert!(!sign_in_revoked(&f).await);
	// Past the recovery window an unused successor no longer excuses the old
	// token: presenting it is a replay and ends the whole sign-in.
	let age = Query::update()
		.table(Alias::new("mcp_refresh_credentials"))
		.value_expr(
			Alias::new("created_at"),
			Expr::cust(format!(
				"clock_timestamp() - make_interval(secs => {})",
				aidash_domain::identity::mcp_clients::RECOVERY_SECONDS + 60
			)),
		)
		.to_string(PostgresQueryBuilder);
	sqlx::query(&age)
		.execute(f.store.pool.driver())
		.await
		.unwrap();
	invalid_grant(token(&app, &refresh(&first)).await);
	assert!(
		sign_in_revoked(&f).await,
		"a late replay revokes the sign-in"
	);
	invalid_grant(token(&app, &refresh(&recovered)).await);
	common::cleanup(f, &url, &schema).await;
}
