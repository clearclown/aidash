#![allow(clippy::disallowed_methods)] // Fixtures reach the database outside a tenancy scope.
#[path = "../../execution/tests/support/fixtures.rs"]
mod common;
use aidash_application::tenancy::TEST_FIXTURE;
use aidash_server::apps::execution::services::lifecycle::ProcessLifecycle;

use futures_util::FutureExt;
use reinhardt::db::backends::{DatabaseConnection, dialect::PostgresBackend};
use reinhardt::db::migrations::{DatabaseMigrationRecorder, FilesystemSource, MigrationSource};
use reinhardt::server::ShutdownCoordinator;
use reinhardt::test::fixtures::api_client_from_url;
use rstest::{fixture, rstest};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};

#[rstest]
#[tokio::test]
async fn simultaneous_replica_startup_reuses_the_preapplied_native_schema(
	#[from(common::runtime)] runtime_fixture: common::RuntimeFuture,
	#[future(awt)]
	#[from(migration_recorder)]
	#[with(runtime_fixture.clone())]
	recorder: DatabaseMigrationRecorder,
	#[future(awt)] migrations: Vec<reinhardt::db::migrations::Migration>,
) {
	// Arrange: deployment runs `manage migrate` before starting application replicas.
	// Retain the disposable environment through all simultaneous startup Acts.
	let runtime_owner = runtime_fixture.await;
	let (f, url, schema) = runtime_owner.parts();
	// Act: simultaneous startup is the lifecycle operation under test.
	let (a, b, c) = tokio::join!(
		common::application(f.clone()),
		common::application(f.clone()),
		common::application(f.clone())
	);
	let token = common::tenant_token(&f.store, "acme").await;
	for app in [&a, &b, &c] {
		let (status, thread) = common::request(
			app,
			&token,
			"POST",
			"/api/threads",
			json!({"title":"Replica startup"}),
		)
		.await;
		assert_eq!(status, 200, "{thread}");
	}
	// Assert: startup neither creates another history nor reapplies schema operations.
	let applied = recorder.get_applied_migrations().await.unwrap();
	let expected: BTreeSet<_> = migrations
		.iter()
		.map(|m| (m.app_label.as_str(), m.name.as_str()))
		.collect();
	let actual: BTreeSet<_> = applied
		.iter()
		.map(|m| (m.app.as_str(), m.name.as_str()))
		.collect();
	assert_eq!(actual, expected);
	assert_eq!(applied.len(), migrations.len());
	assert_eq!(f.store.threads(&TEST_FIXTURE).await.unwrap().len(), 3);
	common::cleanup(f, &url, &schema).await;
}

#[rstest]
#[tokio::test]
async fn probes_report_draining_without_restarting_for_dependency_failure(
	#[future(awt)] probe_fixture: ProbeFixture,
) {
	// Arrange
	let (f, url, schema) = probe_fixture.application.runtime.parts();
	let app = probe_fixture.application.application.clone();
	let ProbeFixture {
		stop,
		probe,
		client,
		..
	} = probe_fixture;
	let (_, subject, _) = common::bootstrap(&f, &app, "http://127.0.0.1:9").await;
	assert_eq!(
		common::request(&app, &subject, "GET", "/api/deployment", Value::Null)
			.await
			.0,
		403
	);
	assert_eq!(
		common::request(
			&app,
			&f.config.api_token,
			"GET",
			"/api/deployment",
			Value::Null
		)
		.await
		.1["enabled"],
		false
	);
	assert_eq!(client.get("/ready").await.unwrap().status_code(), 200);
	// Act
	f.store.control_pool.close().await;
	let unavailable = client.get("/ready").await.unwrap();
	stop.shutdown();
	let draining = client.get("/ready").await.unwrap();
	let live = client.get("/live").await.unwrap();
	// Assert
	assert_eq!(unavailable.status_code(), 503);
	assert_eq!(draining.status_code(), 503);
	assert_eq!(live.status_code(), 200);
	assert_eq!(client.get("/api/state").await.unwrap().status_code(), 404);
	drop(probe);
	common::cleanup(f, &url, &schema).await;
}

#[fixture]
async fn migration_recorder(
	#[future(awt)]
	#[from(common::runtime)]
	runtime_fixture: common::RuntimeFixture,
) -> DatabaseMigrationRecorder {
	DatabaseMigrationRecorder::new(DatabaseConnection::new(Arc::new(PostgresBackend::new(
		runtime_fixture.federation.store.pool.driver().clone(),
	))))
}
#[fixture]
async fn migrations() -> Vec<reinhardt::db::migrations::Migration> {
	FilesystemSource::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations"))
		.all_migrations()
		.await
		.unwrap()
}
#[fixture]
fn shutdown() -> ShutdownCoordinator {
	ShutdownCoordinator::new(Duration::from_secs(3))
}

type ProbeContextFuture = futures_util::future::Shared<
	futures_util::future::BoxFuture<'static, (common::ApplicationFixture, ShutdownCoordinator)>,
>;
type ProbeServerFuture = futures_util::future::Shared<
	futures_util::future::BoxFuture<
		'static,
		Arc<reinhardt::test::fixtures::server::TestServerGuard>,
	>,
>;
type ProbeClientFuture = futures_util::future::Shared<
	futures_util::future::BoxFuture<'static, Arc<reinhardt::test::APIClient>>,
>;
#[fixture]
fn probe_context(
	#[from(common::native_application)] application: common::ApplicationFuture,
	shutdown: ShutdownCoordinator,
) -> ProbeContextFuture {
	async move {
		let application = application.await;
		ProcessLifecycle::register(&application.application.context, shutdown.clone());
		(application, shutdown)
	}
	.boxed()
	.shared()
}
#[fixture]
fn probe_server(probe_context: ProbeContextFuture) -> ProbeServerFuture {
	async move {
		let (application, _) = probe_context.await;
		// Share the native guard across dependent asynchronous fixtures.
		// Serve production probe routes directly to preserve their method dispatch.
		Arc::new(
			reinhardt::test::fixtures::server::test_server_guard(
				aidash_server::apps::execution::urls::probe_url_patterns()
					.with_di_context(application.application.context.clone()),
			)
			.await,
		)
	}
	.boxed()
	.shared()
}
#[fixture]
fn probe_client(probe_server: ProbeServerFuture) -> ProbeClientFuture {
	async move {
		let server = probe_server.await;
		// Resolve the owned guard before constructing its URL client.
		Arc::new(api_client_from_url(&server.url))
	}
	.boxed()
	.shared()
}
struct ProbeFixture {
	application: common::ApplicationFixture,
	stop: ShutdownCoordinator,
	probe: Arc<reinhardt::test::fixtures::server::TestServerGuard>,
	client: Arc<reinhardt::test::APIClient>,
}
#[fixture]
async fn probe_fixture(
	probe_context: ProbeContextFuture,
	#[from(probe_server)]
	#[with(probe_context.clone())]
	server: ProbeServerFuture,
	#[from(probe_client)]
	#[with(server.clone())]
	client: ProbeClientFuture,
) -> ProbeFixture {
	let (application, stop) = probe_context.await;
	ProbeFixture {
		application,
		stop,
		probe: server.await,
		client: client.await,
	}
}

async fn manage(root: &std::path::Path, args: &[&str]) -> std::process::Output {
	// These commands must remain usable while the Deployment cannot load settings.
	let mut command = tokio::process::Command::new(env!("CARGO_BIN_EXE_manage"));
	command
		.args(args)
		.env_clear()
		.env("TOKIO_WORKER_THREADS", "2")
		.env("REINHARDT_SETTINGS_DIR", root)
		.current_dir(root)
		.kill_on_drop(true);
	if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
		command.env("LLVM_PROFILE_FILE", profile);
	}
	tokio::time::timeout(Duration::from_secs(90), command.output())
		.await
		.expect("the offline command must finish")
		.unwrap()
}

#[rstest]
#[tokio::test]
async fn e2e_knowledge_migration_seed_check_detects_and_repairs_drift(
	#[from(reinhardt::test::fixtures::temp_dir)] directory: tempfile::TempDir,
) {
	let root = directory.path();
	std::fs::write(root.join("base.toml"), "invalid settings!").unwrap();
	for app in
		std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("migrations")).unwrap()
	{
		let app = app.unwrap();
		if app.file_type().unwrap().is_dir() {
			for direction in ["forward", "backward"] {
				std::fs::create_dir_all(root.join(app.file_name()).join("sql").join(direction))
					.unwrap();
			}
		}
	}
	let root_arg = root.to_str().unwrap();
	let write = ["migrationseeds", "--write", "--migration-dir", root_arg];
	let check = ["migrationseeds", "--check", "--migration-dir", root_arg];
	let generated = manage(root, &write).await;
	assert!(
		generated.status.success(),
		"{}",
		String::from_utf8_lossy(&generated.stderr)
	);
	assert!(manage(root, &check).await.status.success());

	let asset = "knowledge/sql/forward/0061_keyless_openai_compatible.sql";
	let path = root.join(asset);
	let original = std::fs::read(&path).unwrap();
	let drift = b"-- hand-edited fixture";
	std::fs::write(&path, drift).unwrap();
	let rejected = manage(root, &check).await;
	assert!(!rejected.status.success());
	let diagnostic = String::from_utf8_lossy(&rejected.stderr);
	assert!(diagnostic.contains(asset), "{diagnostic}");
	assert!(
		diagnostic.contains("differs from its Reinhardt Query builder"),
		"{diagnostic}"
	);
	assert_eq!(std::fs::read(&path).unwrap(), drift);

	assert!(manage(root, &write).await.status.success());
	assert_eq!(std::fs::read(path).unwrap(), original);
	assert!(manage(root, &check).await.status.success());
}

#[rstest]
#[tokio::test]
async fn e2e_knowledge_evaluation_queries_read_run_counters_inside_tenant_scope(
	#[future(awt)]
	#[from(common::native_application)]
	application: common::ApplicationFixture,
	#[from(reinhardt::test::fixtures::temp_dir)] directory: tempfile::TempDir,
) {
	let (f, url, schema) = application.runtime.parts();
	let app = application.application;
	let (_, _, task) = common::bootstrap(&f, &app, "http://127.0.0.1:9").await;
	let task = f.store.task(&TEST_FIXTURE, task).await.unwrap();
	let tenant = aidash_domain::tenancy::TenantName::new("acme").unwrap();
	let agent = f.registry.get(&tenant, "research", "1.0.0").await.unwrap();
	let run = common::local_run(&f.store, &TEST_FIXTURE, &task, &agent).await;
	common::tenant_root(&f, "other").await;
	std::fs::write(directory.path().join("base.toml"), "invalid settings!").unwrap();

	let exported = manage(directory.path(), &["diagnostics", "evaluation"]).await;
	assert!(
		exported.status.success(),
		"{}",
		String::from_utf8_lossy(&exported.stderr)
	);
	let document: Value = serde_json::from_slice(&exported.stdout).unwrap();
	for tenant in ["acme", "other"] {
		let scope = aidash_application::tenancy::TenancyScope::tenant(tenant).unwrap();
		let mut tx = f.store.pool.begin(&scope).await.unwrap();
		aidash_server::database::native::query("SET TRANSACTION READ ONLY")
			.execute(&mut **tx)
			.await
			.unwrap();
		for name in [
			"inference_usage",
			"decision_attempts",
			"memory_model_attempts",
			"generation_embedding_usage",
			"context_compaction_attempts",
			"run_recovery",
		] {
			let mut rows: Vec<Value> =
				aidash_server::database::native::query_scalar(document[name].as_str().unwrap())
					.scalar_all(&mut **tx)
					.await
					.unwrap_or_else(|error| panic!("{name}: {error}"));
			if tenant == "acme" && name == "run_recovery" {
				assert_eq!(rows.len(), 1);
				let mut row = rows.remove(0);
				let updated_at: chrono::DateTime<chrono::Utc> = serde_json::from_value(
					row.as_object_mut().unwrap().remove("updated_at").unwrap(),
				)
				.unwrap();
				assert_eq!(updated_at, run.updated_at);
				assert_eq!(
					row,
					json!({
						"run_id":run.id, "task_id":task.id, "phase":run.phase().as_str(),
						"control":run.control.as_str(), "step":run.step, "semantic_retry_cycle":0,
						"compactions":0, "overflow_attempts":0, "overflow_request_tokens":null,
						"window_permille":1000, "estimator_demoted":false, "context_reason":null,
					})
				);
			} else {
				assert!(rows.is_empty(), "{tenant} {name}: {rows:?}");
			}
		}
		tx.rollback().await.unwrap();
	}
	common::cleanup(f, &url, &schema).await;
}

#[rstest]
#[tokio::test]
async fn e2e_knowledge_management_startup_rejects_an_invalid_nats_endpoint(
	#[from(reinhardt::test::fixtures::temp_dir)] directory: tempfile::TempDir,
) {
	let root = directory.path();
	let mut settings: toml::Table = toml::from_str(include_str!(concat!(
		env!("CARGO_MANIFEST_DIR"),
		"/settings/base.example.toml"
	)))
	.unwrap();
	let deployment = settings
		.get_mut("deployment")
		.unwrap()
		.as_table_mut()
		.unwrap();
	let token = "deployment-validation-test-token";
	deployment.insert("api_token".into(), toml::Value::String(token.into()));
	deployment.insert(
		"nats_url".into(),
		toml::Value::String("https://127.0.0.1:9".into()),
	);
	std::fs::write(root.join("base.toml"), toml::to_string(&settings).unwrap()).unwrap();

	let output = manage(
		root,
		&[
			"memory-recovery",
			"status",
			"--directory",
			root.to_str().unwrap(),
		],
	)
	.await;
	assert!(!output.status.success());
	let diagnostic = String::from_utf8_lossy(&output.stderr);
	assert!(
		diagnostic.contains("deployment.nats_url must identify a NATS server"),
		"{diagnostic}"
	);
	assert!(!diagnostic.contains(token), "{diagnostic}");
	assert!(output.stdout.is_empty());
}
