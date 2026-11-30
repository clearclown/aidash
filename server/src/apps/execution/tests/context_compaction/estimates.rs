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
#[ignore = "bug: #1260"]
async fn a_tokenized_model_counts_below_bytes_and_more_reported_input_demotes_it(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: an o200k model. The second answer reports far more input than any
	// count of the request; the tool result is long multilingual text.
	let l = LongRun::new(
		runtime,
		json!({"request_estimator":{"tokenized":"o200k_base"}}),
	)
	.await;
	let run = l.delegate().await;
	l.call("call-0", "plugin_0", json!({}), None);
	l.reply(
		json!({"role":"assistant","content":null,"tool_calls":[{"id":"call-1","type":"function",
		"function":{"name":"plugin_0","arguments":"{}"}}]}),
		1_000_000,
	);
	l.tool_result(json!({"text":"東京の資料 tokenizer probe ".repeat(100)}));
	l.tool_result(json!({"ok":true}));
	l.reply(json!({"role":"assistant","content":"Finished"}), 1);

	// Act
	l.complete(run.id).await;

	// Assert: the first steps count with the encoding, below the byte bound.
	let rows = estimates(&l, run.id).await;
	assert_eq!(rows.len(), 3, "{rows:?}");
	let (estimator, tokens, basis, _) = &rows[0];
	assert_eq!(estimator, "tokenized", "{rows:?}");
	assert!(*tokens < basis.unwrap() + 1024, "{rows:?}");
	assert_eq!(rows[1].0, "tokenized", "{rows:?}");
	// The provider reported more input than the second step estimated, so the
	// following step falls back to the byte bound.
	assert_eq!(rows[1].3, Some(1_000_000));
	assert!(rows[1].1 < 1_000_000);
	assert_eq!(rows[2].0, "bytes", "{rows:?}");
	assert!(rows[2].1 >= rows[2].2.unwrap(), "{rows:?}");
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
