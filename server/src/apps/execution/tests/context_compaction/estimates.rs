//! Request Estimates against provider-reported tokens (ADR 0017).
use super::*;

/// Main Usage Records of one Run: estimator, estimate, byte basis and reported input.
async fn estimates(l: &LongRun, run: Uuid) -> Vec<(String, i64, Option<i64>, Option<i64>)> {
	sqlx::query_as(
		"SELECT estimator, estimated_tokens, byte_basis, input_tokens FROM inference_usage \
		 WHERE run_id = $1 AND purpose = 'main' ORDER BY created_at, attempt_id",
	)
	.bind(run)
	.fetch_all(l.f.store.pool.fixture_driver())
	.await
	.unwrap()
}

#[rstest::rstest]
#[tokio::test]
async fn the_registry_refuses_an_active_tokenizer_override(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	let l = LongRun::new(runtime, json!({})).await;
	let tenant = aidash_domain::tenancy::TenantName::new("acme").unwrap();
	let mut model = l.f.registry.get(&tenant, "small", "1.0.0").await.unwrap();
	model.version = "1.0.1".into();
	model.config["request_estimator"] = json!({"tokenized": "o200k_base"});
	let (status, body) = common::post(&l.app, &l.token, "/api/registry", json!(model)).await;
	assert_eq!(status, 400, "{body}");
	assert!(body.to_string().contains("request_estimator"), "{body}");
	l.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_default_model_estimates_with_the_byte_bound_until_calibrated(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: no estimator named, and no calibration samples yet.
	let l = LongRun::new(runtime, json!({})).await;
	let run = l.delegate().await;
	l.reply(json!({"role":"assistant","content":"Finished"}), 120);

	// Act
	l.complete(run.id).await;

	// Assert: the estimate never undercounts the bytes sent, and the provider's
	// own count is recorded beside it.
	let rows = estimates(&l, run.id).await;
	assert_eq!(rows.len(), 1, "{rows:?}");
	let (estimator, tokens, basis, reported) = &rows[0];
	assert_eq!(estimator, "bytes");
	assert!(*tokens >= basis.unwrap(), "{rows:?}");
	assert_eq!(*reported, Some(120));
	let sent = l.inferences()[0].to_string().len() as i64;
	assert!(
		basis.unwrap() >= sent,
		"basis {basis:?} < {sent} bytes on the wire"
	);
	l.close().await;
}

#[rstest::rstest]
#[case::o200k("o200k_base")]
#[case::gemma("gemma4")]
#[tokio::test]
async fn tokenized_diagnostics_count_long_utf8_without_changing_the_active_estimate(
	#[case] encoding: &str,
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	let l = LongRun::new(
		runtime,
		json!({"estimate_diagnostics":{"token_encoding":encoding}}),
	)
	.await;
	let run = l.delegate().await;
	let history = "DIAGNOSTIC-PROBE 東京の資料 café ".repeat(650);
	l.call("counted-history", "plugin_0", json!({}), Some(&history));
	l.reply(json!({"role":"assistant","content":"Finished"}), 80);

	l.complete(run.id).await;

	let inferences = l.inferences();
	assert_eq!(inferences.len(), 2);
	assert!(inferences[1]["messages"].to_string().contains(&history));
	let (active, tokens, diagnostics): (String, i64, Value) = sqlx::query_as(
		"SELECT estimator, estimated_tokens, shadow_estimates FROM inference_usage \
		 WHERE run_id = $1 AND purpose = 'main' ORDER BY created_at DESC, attempt_id DESC LIMIT 1",
	)
	.bind(run.id)
	.fetch_one(l.f.store.pool.fixture_driver())
	.await
	.unwrap();
	assert_eq!(active, "bytes");
	let estimate = diagnostics
		.as_array()
		.unwrap()
		.iter()
		.find(|item| item["estimate"]["estimator"] == "tokenized")
		.expect("the configured tokenizer produced a diagnostic estimate");
	let counted = estimate["estimate"]["tokens"].as_i64().unwrap();
	assert!(counted < tokens, "{diagnostics}");
	assert!(!diagnostics.to_string().contains("DIAGNOSTIC-PROBE"));
	l.close().await;
}
