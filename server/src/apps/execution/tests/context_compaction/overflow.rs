//! Provider-reported Context Overflow and typed pauses (ADR 0010-staged).
use super::*;

#[rstest::rstest]
#[tokio::test]
async fn a_provider_overflow_retries_once_on_a_smaller_window(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: the provider rejects the first request for its context length.
	let l = LongRun::new(runtime, json!({})).await;
	let run = l.delegate().await;
	l.reject(400, overflow_body());
	l.reply(json!({"role":"assistant","content":"Finished"}), 1);

	// Act
	let done = l.complete(run.id).await;

	// Assert: the Run shrank its effective window for good and retried.
	assert_eq!(done.context.recovery.window_permille, 750);
	assert_eq!(
		done.context.recovery.overflow_attempts, 0,
		"an accepted inference resets the count"
	);
	assert_eq!(l.inferences().len(), 2);
	let usage = l.usage(run.id).await;
	let main: Vec<&Usage> = usage.iter().filter(|u| u.purpose == "main").collect();
	assert_eq!(main.len(), 2, "{usage:?}");
	assert_eq!(main[0].outcome, "rejected");
	assert_eq!(main[0].rejection_class.as_deref(), Some("context_overflow"));
	assert_eq!(main[1].outcome, "completed");
	assert!(
		l.events(run.id)
			.await
			.contains(&"execution.context_overflow".to_owned())
	);
	l.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn an_overflow_the_smaller_window_cannot_fix_pauses_without_dispatching(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: the provider keeps rejecting, and a later answer would call a tool.
	let l = LongRun::new(runtime, json!({})).await;
	let run = l.delegate().await;
	for _ in 0..4 {
		l.reject(400, overflow_body());
	}
	l.call("never", "plugin_0", json!({}), None);

	// Act
	l.context_paused(run.id, Failure::OverflowRetriesExhausted)
		.await;

	// Assert: recovery is bounded and typed; no tool call was dispatched.
	assert_eq!(l.effects(), 0);
	let attempts = l.inferences().len();
	assert_eq!(
		attempts, 2,
		"the unchanged request stops after the first retry"
	);
	assert!(
		l.usage(run.id)
			.await
			.iter()
			.all(|u| u.rejection_class.as_deref() == Some("context_overflow"))
	);
	l.close().await;
}

#[rstest::rstest]
#[case::length("length", Failure::OutputTruncated)]
#[case::content_filter("content_filter", Failure::Refused)]
#[tokio::test]
async fn a_terminal_answer_pauses_and_never_dispatches_its_tool_call(
	#[case] finish: &str,
	#[case] reason: Failure,
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// The provider includes a tool call alongside a terminal finish reason.
	let l = LongRun::new(runtime, json!({})).await;
	let run = l.delegate().await;
	l.raw(json!({"choices":[{"index":0,"finish_reason":finish,"message":{"role":"assistant",
		"content":null,"tool_calls":[{"id":"cut","type":"function","function":{"name":"plugin_0","arguments":"{}"}}]}}],
		"usage":{"prompt_tokens":10,"completion_tokens":1024}}));

	// Act
	let paused = l.context_paused(run.id, reason).await;

	// Assert
	assert_eq!(l.inferences().len(), 1);
	assert_eq!(l.effects(), 0);
	assert!(tool_results(&paused).is_empty());
	l.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn openrouter_requests_disable_provider_transforms_so_only_the_policy_reduces_context(
	#[future(awt)]
	#[from(common::runtime)]
	runtime: RuntimeFixture,
) {
	// Arrange: an OpenRouter route, an overflow, then a tool turn and an answer.
	let l = LongRun::openrouter(runtime).await;
	let run = l.delegate().await;
	l.reject(400, overflow_body());
	l.call("call-0", "plugin_0", json!({}), None);
	l.reply(json!({"role":"assistant","content":"Finished"}), 1);

	// Act
	l.complete(run.id).await;

	// Assert: every request on the wire, including the reduced retry, turns
	// OpenRouter's middle-out compression off.
	let inferences = l.inferences();
	assert_eq!(inferences.len(), 3, "{inferences:?}");
	for body in &inferences {
		assert_eq!(body["transforms"], json!([]), "{body}");
		assert_eq!(body["model"], "vendor/fixture-small");
	}
	assert_eq!(l.effects(), 1);
	l.close().await;
}
