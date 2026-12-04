//! ADR 0047: a credential and a dashboard context name their Tenant, and the
//! lookup runs in that Tenant's scope, so naming another Tenant finds nothing.
use super::*;

// Hold the lookup open so PostgreSQL's application name can be read while
// the lookup transaction is active. A Deployment Scope sets a distinct
// application name even when the query would otherwise return the same row.
async fn observe_lookup<T>(
	fixture: &GoogleBrowser,
	lock_table: &str,
	request: impl Future<Output = T>,
) -> T {
	let pool = &fixture.federation.store.pool;
	let db = pool.fixture_driver();
	let mut lock = db.begin().await.unwrap();
	sqlx::query(lock_table).execute(&mut *lock).await.unwrap();
	let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
		.fetch_one(&mut *lock)
		.await
		.unwrap();
	let observe = async {
		common::wait_for_blocked(pool, blocker, 1).await;
		let scopes: Vec<String> = sqlx::query_scalar(
			"SELECT application_name FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
		)
		.bind(blocker)
		.fetch_all(db)
		.await
		.unwrap();
		lock.rollback().await.unwrap();
		scopes
	};
	let (response, scopes) = tokio::join!(request, observe);
	assert_eq!(scopes.len(), 1, "one authentication lookup is blocked");
	assert!(
		!scopes[0].starts_with("deployment:"),
		"authentication lookup opened a Deployment Scope: {scopes:?}"
	);
	response
}

// A browser context `mapping:<Tenant>:<id>` that names another Tenant than
// the Mapping's own is refused, as is an unknown Mapping or a malformed
// selector; only the Mapping's own Tenant opens it.
#[rstest::rstest]
#[tokio::test]
async fn a_mapping_selector_naming_another_tenant_finds_nothing(
	#[future(awt)]
	#[from(google_browser)]
	fixture: GoogleBrowser,
) {
	let (status, session) = call(
		&fixture.app,
		"GET",
		"/auth/session",
		true,
		false,
		None,
		false,
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{session}");
	let mapping = &session["mappings"][0];
	let tenant = mapping["tenant"].as_str().unwrap().to_owned();
	let id = mapping["id"].as_str().unwrap().to_owned();
	// Another Tenant that exists, so the refusal is not just an unknown name.
	common::tenant_token(&fixture.federation.store, "acme").await;

	let open = |context: String| {
		let app = &fixture.app;
		async move {
			call(
				app,
				"GET",
				"/api/session",
				true,
				false,
				Some(&context),
				false,
				Value::Null,
			)
			.await
		}
	};
	let (status, body) = observe_lookup(
		&fixture,
		"LOCK TABLE dashboard_mappings IN ACCESS EXCLUSIVE MODE",
		open(format!("mapping:{tenant}:{id}")),
	)
	.await;
	assert_eq!(status, 200, "{body}");
	for context in [
		format!("mapping:acme:{id}"),
		format!("mapping:{tenant}:{}", Uuid::new_v4()),
		format!("mapping:{tenant}"),
		"tenant_administrator".to_owned(),
	] {
		let (status, body) = open(context.clone()).await;
		assert_eq!(status, 403, "{context}: {body}");
		assert!(body.get("subject").is_none(), "{context}: {body}");
	}
}

// A Subject Credential whose Tenant segment is rewritten to another Tenant
// authenticates nobody there: the secret is looked up only in the Tenant the
// token names.
#[rstest::rstest]
#[tokio::test]
async fn a_subject_credential_rewritten_to_another_tenant_authenticates_nobody(
	#[future(awt)]
	#[from(google_browser)]
	fixture: GoogleBrowser,
) {
	let store = &fixture.federation.store;
	let token = common::tenant_token(store, "acme").await;
	common::tenant_token(store, "beta").await;
	let secret = token
		.strip_prefix("aidash_subject_acme_")
		.expect("a Subject Credential names its Tenant");
	let (status, body) = observe_lookup(
		&fixture,
		"LOCK TABLE authorization_credentials IN ACCESS EXCLUSIVE MODE",
		common::request(&fixture.app, &token, "GET", "/api/registry", Value::Null),
	)
	.await;
	assert_eq!(status, 200, "{body}");
	for forged in [
		format!("aidash_subject_beta_{secret}"),
		format!("aidash_subject_unknown_{secret}"),
	] {
		let (status, body) =
			common::request(&fixture.app, &forged, "GET", "/api/registry", Value::Null).await;
		assert_eq!(status, 401, "{body}");
	}
}
