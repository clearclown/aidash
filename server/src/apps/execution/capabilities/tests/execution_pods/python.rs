//! Python cell results and interpreter identity through the execution API.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reinhardt_test::msw::{InterceptedRequest, MockResponse, rest};

async fn cell(p: &Pod, run: Uuid, code: &str, expected_session: Option<Uuid>) -> Value {
	let (status, admitted) = p
		.post(
			&format!("/api/executions/{run}/python"),
			json!({"idempotency_key":Uuid::new_v4(),"code":code,"expected_revision":1,
				"expected_session_id":expected_session,"timeout_seconds":30}),
		)
		.await;
	assert_eq!(status, 200, "{admitted}");
	admitted["operation_id"].clone()
}

fn answer_cell(
	p: &Pod,
	code: &'static str,
	answer: impl Fn(Value) -> MockResponse + Send + Sync + 'static,
) {
	p.runner.worker.handle(
		rest::post("/v3/tasks/:task/python/cell")
			.matching(move |request: &InterceptedRequest| {
				request.body_json::<Value>().unwrap_or_default()["code"] == code
			})
			.once()
			.respond_with(move |request: &InterceptedRequest| {
				answer(request.body_json::<Value>().unwrap())
			}),
	);
}

fn receipt(request: &Value, extra: Value) -> MockResponse {
	let mut result = json!({
		"operation_id":request["operation_id"], "scratch_space_id":request["scratch_space_id"],
		"run_id":request["run_id"], "status":"completed", "outcome":"exited", "exit_code":0,
	});
	result
		.as_object_mut()
		.unwrap()
		.extend(extra.as_object().unwrap().clone());
	MockResponse::json(result)
}

#[rstest::rstest]
#[tokio::test]
async fn a_python_cell_refuses_a_stale_session_and_reports_a_fresh_interpreter(#[future] pod: Pod) {
	let p = pod.await;
	let run = p.admit().await;
	let space = p.scratch_space(&run).await;
	let first = Uuid::new_v4();
	let replacement = Uuid::new_v4();
	answer_cell(&p, "value = 42", move |request| {
		receipt(
			&request,
			json!({"session_id":first,"python_result":{"status":"completed","stdout":""}}),
		)
	});
	answer_cell(&p, "print(value)", |_| {
		MockResponse::json(json!({"code":"session_reset","message":"the interpreter is gone"}))
			.with_status(409)
	});
	answer_cell(&p, "print(42)", move |request| {
		receipt(
			&request,
			json!({"session_id":replacement,"session_replaced":true,
			"python_result":{"status":"completed","stdout":"42\n","truncated":true}}),
		)
	});
	let _worker = CapabilityWorker::start(&p);

	let initial = cell(&p, run.id, "value = 42", None).await;
	p.operation_until(&initial, "completed").await;
	let initial = p.poll_tool(run.id, "python", &initial).await;
	assert_eq!(initial["session_id"], json!(first));

	let stale = cell(&p, run.id, "print(value)", Some(first)).await;
	let stored = p.operation_until(&stale, "failed").await;
	assert_eq!(stored["session_reset"], true);
	let refused = p.poll_tool(run.id, "python", &stale).await;
	assert_eq!(refused["error"]["code"], "SESSION_RESET");
	assert_eq!(refused["effects_may_have_occurred"], false);

	let fresh = cell(&p, run.id, "print(42)", None).await;
	p.operation_until(&fresh, "completed").await;
	let recovered = p.poll_tool(run.id, "python", &fresh).await;
	assert_eq!(recovered["session_id"], json!(replacement));
	assert_eq!(recovered["truncated"], true);
	let output = recovered["output"].as_str().unwrap();
	assert!(
		output.contains("earlier variables and imports are gone"),
		"{output}"
	);
	assert!(output.ends_with("42\n"), "{output}");

	let calls = p.runner.bodies("/v2/python/cell");
	assert_eq!(calls.len(), 3);
	assert_eq!(calls[1]["expected_session_id"], json!(first));
	assert!(calls[2]["expected_session_id"].is_null());
	assert_eq!(calls[2]["scratch_space_id"], space.to_string());
	assert_eq!(calls[2]["run_id"], run.id.to_string());
	assert!(
		calls[2]["proxy_credential"]
			.as_str()
			.is_some_and(|value| !value.is_empty())
	);
	assert_eq!(p.runner.calls("/v2/commands/submit"), 0);
	p.close().await;
}

#[rstest::rstest]
#[case::exception(
	json!({"python_result":{"status":"failed","stdout":"ValueError: fixture\n"}}),
	"PYTHON_ERROR",
	"ValueError: fixture\n"
)]
#[case::runner_cell_error(
	json!({"python_result":{"status":"failed","code":"python_unavailable","message":"interpreter unavailable","stdout":"starting\n"}}),
	"PYTHON_UNAVAILABLE",
	"starting\n"
)]
#[case::interpreter_ended(
	json!({"stdout":STANDARD.encode("partial"),"stderr":STANDARD.encode("interpreter exited")}),
	"PYTHON_SESSION_ENDED",
	"partial\ninterpreter exited"
)]
#[tokio::test]
async fn a_failed_python_cell_keeps_the_runner_diagnostic(
	#[case] runner_fields: Value,
	#[case] error: &str,
	#[case] output: &str,
	#[future] pod: Pod,
) {
	let p = pod.await;
	let run = p.admit().await;
	const CODE: &str = "raise ValueError('fixture')";
	answer_cell(&p, CODE, move |request| {
		receipt(&request, runner_fields.clone())
	});
	let _worker = CapabilityWorker::start(&p);

	let id = cell(&p, run.id, CODE, None).await;
	p.operation_until(&id, "failed").await;
	let result = p.poll_tool(run.id, "python", &id).await;
	assert_eq!(result["status"], "failed", "{result}");
	assert_eq!(result["error"]["code"], error);
	assert_eq!(result["output"], output);
	assert_eq!(result["effects_may_have_occurred"], true);
	p.close().await;
}
