//! Saved Site Sign-ins through the production repository and the encrypted
//! PostgreSQL Secret Store (ADR 0164).
#![allow(clippy::disallowed_methods)] // Disposable fixture access only.
#[path = "../../execution/tests/support/fixtures.rs"]
mod common;
use aidash_application::site_signins::{Service, SiteSignins};
use aidash_server::apps::identity::repositories::{
	secret_store::PostgresStore, site_signins::NativeRepository,
};
use serde_json::{Value, json};
use std::sync::Arc;

fn state(name: &str, domain: &str, value: &str) -> Value {
	json!({"cookies":[{"name":name,"value":value,"domain":domain,"path":"/","expires":-1,
		"httpOnly":true,"secure":true,"sameSite":"Lax"}],"origins":[]})
}

#[rstest::rstest]
#[tokio::test]
async fn saved_site_sign_ins_belong_to_one_person_and_tenant_and_can_be_deleted(
	#[future(awt)]
	#[from(common::native_application)]
	fixture: common::ApplicationFixture,
) {
	// Arrange
	let (f, url, schema) = fixture.runtime.parts();
	let app = fixture.application;
	common::bootstrap(&f, &app, "http://127.0.0.1:9").await;
	let store = Arc::new(
		PostgresStore::new(f.store.control_pool.clone(), "11".repeat(32).into(), vec![])
			.await
			.unwrap(),
	);
	let service = Service {
		repository: Arc::new(NativeRepository {
			pool: f.store.control_pool.clone(),
		}),
		store: store.clone(),
		reader: Some(store),
	};
	// Act
	service
		.save(
			"acme",
			"alice",
			None,
			&state("sid", ".example.com", "alice-secret"),
		)
		.await
		.unwrap();
	service
		.save(
			"acme",
			"bob",
			None,
			&state("sid", "example.com", "bob-secret"),
		)
		.await
		.unwrap();
	let loaded = service.load("acme", "alice").await.unwrap().unwrap();
	// Assert: each person loads only their own value
	assert_eq!(loaded["cookies"][0]["value"], "alice-secret");
	let bob = service.load("acme", "bob").await.unwrap().unwrap();
	assert_eq!(bob["cookies"][0]["value"], "bob-secret");
	// Act: a second save replaces the value in place
	service
		.save(
			"acme",
			"alice",
			Some(&loaded),
			&state("sid", ".example.com", "renewed"),
		)
		.await
		.unwrap();
	let listed = service.list("acme", "alice").await.unwrap();
	let renewed = service.load("acme", "alice").await.unwrap().unwrap();
	// Assert
	assert_eq!(listed.len(), 1);
	assert_eq!(listed[0].domain, "example.com");
	assert_eq!(renewed["cookies"][0]["value"], "renewed");
	// Act: deleting one person leaves the other
	assert_eq!(
		service
			.delete_person("acme", "alice")
			.await
			.unwrap()
			.deleted,
		1
	);
	// Assert
	assert!(service.load("acme", "alice").await.unwrap().is_none());
	assert!(service.load("acme", "bob").await.unwrap().is_some());
	// Act: a Tenant Administrator deletes everyone's
	assert_eq!(service.delete_tenant("acme").await.unwrap().deleted, 1);
	// Assert
	assert!(service.load("acme", "bob").await.unwrap().is_none());
	common::cleanup(f, &url, &schema).await;
}
