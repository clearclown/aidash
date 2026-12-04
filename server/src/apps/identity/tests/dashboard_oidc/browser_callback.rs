//! A browser callback through the dashboard, the issuer's token endpoint and PostgreSQL.
use super::*;
use openidconnect::{
	JsonWebKeyId, PrivateSigningKey,
	core::{CoreJsonWebKeySet, CoreRsaPrivateSigningKey},
};
use reinhardt_test::msw::{MockResponse, MockServiceWorker, rest};

#[rstest::rstest]
#[tokio::test]
async fn successful_callback_starts_one_session_and_consumes_the_login(
	#[from(common::runtime)] runtime: common::RuntimeFuture,
	browser_client: reinhardt::test::APIClientBuilder,
) {
	let mock = MockServiceWorker::new();
	mock.start().await;
	let issuer = format!("{}/issuer", mock.url());
	let metadata = json!({
		"issuer":issuer,"authorization_endpoint":format!("{issuer}/authorize"),
		"token_endpoint":format!("{issuer}/token"),"jwks_uri":format!("{issuer}/keys"),
		"response_types_supported":["code"],"subject_types_supported":["public"],
		"id_token_signing_alg_values_supported":["RS256"]
	});
	let discoveries = AtomicUsize::new(0);
	mock.handle(
		rest::get("/issuer/.well-known/openid-configuration")
			.expect(2)
			.respond_with(move |_| {
				if discoveries.fetch_add(1, Ordering::SeqCst) == 0 {
					MockResponse::text("issuer unavailable").with_status(503)
				} else {
					MockResponse::json(metadata.clone())
				}
			}),
	);
	let pem = include_str!("../../../execution/tests/fixtures/oidc/signing-test-only.pem");
	let signing =
		CoreRsaPrivateSigningKey::from_pem(pem, Some(JsonWebKeyId::new("login".into()))).unwrap();
	mock.handle(rest::get("/issuer/keys").respond(MockResponse::json(json!(
		CoreJsonWebKeySet::new(vec![signing.as_verification_key()])
	))));
	let owner = runtime.await;
	let (mut f, url, schema) = owner.parts();
	f.config.oidc = Some(OidcConfig {
		issuer: issuer.clone(),
		client_id: "aidash".into(),
		client_secret: "fixture".into(),
		public_origin: "https://127.0.0.1:8080".into(),
		session_absolute_seconds: 43200,
		session_idle_seconds: 1800,
	});
	let mut app = common::application(f.clone()).await;
	app.api_http = Arc::new(browser_client.base_url(&app.server.url).build());
	let get = async |path: &str, cookie: &str| {
		common::http_response(&app, "GET", path, &[("cookie", cookie)], &[]).await
	};
	let outage = get("/auth/login?return_to=%2Fdashboard", "").await;
	assert!(
		(500..600).contains(&outage.status_code()),
		"{}",
		outage.text()
	);
	let reservations: i64 = sqlx::query_scalar("SELECT count(*) FROM dashboard_login_transactions")
		.fetch_one(f.store.pool.fixture_driver())
		.await
		.unwrap();
	assert_eq!(reservations, 0, "failed discovery left a login reservation");
	let login = get("/auth/login?return_to=%2Fdashboard", "").await;
	assert_eq!(login.status_code(), 307);
	let consent = reqwest::Url::parse(login.header("location").unwrap()).unwrap();
	let params: std::collections::HashMap<_, _> = consent.query_pairs().collect();
	assert_eq!(params["code_challenge_method"], "S256");
	let browser = login
		.header("set-cookie")
		.unwrap()
		.split(';')
		.next()
		.unwrap();
	let now = chrono::Utc::now().timestamp();
	let claims = json!({"iss":issuer,"aud":"aidash","sub":"callback-user","nonce":params["nonce"],"iat":now,"exp":now+300,"sid":"callback-session"});
	let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::RS256);
	header.kid = Some("login".into());
	let der = base64::engine::general_purpose::STANDARD
		.decode(
			pem.lines()
				.filter(|line| !line.starts_with("-----"))
				.collect::<String>(),
		)
		.unwrap();
	let token = jsonwebtoken::encode(
		&header,
		&claims,
		&jsonwebtoken::EncodingKey::from_rsa_der(&der),
	)
	.unwrap();
	mock.handle(
		rest::post("/issuer/token")
			.body_contains("code_verifier=")
			.expect(1)
			.respond(MockResponse::json(
				json!({"access_token":"fixture-access","token_type":"Bearer","id_token":token}),
			)),
	);
	let callback = format!("/auth/callback?state={}&code=fixture-code", params["state"]);
	let response = get(&callback, browser).await;
	assert_eq!(response.status_code(), 303, "{}", response.text());
	assert_eq!(response.header("location"), Some("/dashboard"));
	let session = response
		.headers()
		.get_all("set-cookie")
		.iter()
		.filter_map(|v| v.to_str().ok())
		.filter_map(|v| v.split(';').next())
		.find(|v| v.starts_with("__Host-aidash-session="))
		.unwrap();
	let info = get("/auth/session", session).await;
	assert_eq!(info.status_code(), 200, "{}", info.text());
	assert_eq!(
		info.json_value().unwrap()["deployment_administrator"],
		false
	);
	let replay = get(&callback, browser).await;
	assert_eq!(replay.status_code(), 401);
	let count: i64 = sqlx::query_scalar(
		"SELECT count(*) FROM dashboard_sessions WHERE provider_sid = 'callback-session'",
	)
	.fetch_one(f.store.pool.fixture_driver())
	.await
	.unwrap();
	assert_eq!(count, 1);
	mock.verify();
	drop(app);
	common::cleanup(f, &url, &schema).await;
}
