use std::{path::PathBuf, time::Duration};

use serde_json::{Value, json};
use tokio::io::{
	AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf, split,
};

use super::{
	CancellationToken, Observation, Outcome, Request, StopReason, ToolCallStatus, TurnError,
	TurnEvent, UpdateSource, exchange,
};

fn new_prompt() -> Request {
	Request::Prompt {
		session: None,
		text: "Draft slide three".into(),
		model: None,
	}
}

struct Agent {
	requests: Lines<BufReader<ReadHalf<DuplexStream>>>,
	responses: WriteHalf<DuplexStream>,
}

impl Agent {
	fn new(stream: DuplexStream) -> Self {
		let (reader, writer) = split(stream);
		Self {
			requests: BufReader::new(reader).lines(),
			responses: writer,
		}
	}

	async fn receive(&mut self) -> Value {
		serde_json::from_str(&self.requests.next_line().await.unwrap().unwrap()).unwrap()
	}

	async fn send(&mut self, message: Value) {
		let mut bytes = serde_json::to_vec(&message).unwrap();
		bytes.push(b'\n');
		self.responses.write_all(&bytes).await.unwrap();
	}

	async fn reply(&mut self, request: &Value, result: Value) {
		self.send(json!({"jsonrpc": "2.0", "id": request["id"], "result": result}))
			.await;
	}

	async fn receive_prompt(&mut self) -> Value {
		let initialize = self.receive().await;
		assert_eq!(initialize["method"], "initialize");
		assert_eq!(initialize["params"]["protocolVersion"], 1);
		self.reply(&initialize, json!({"protocolVersion": 1})).await;

		let new_session = self.receive().await;
		assert_eq!(new_session["method"], "session/new");
		assert_eq!(new_session["params"]["cwd"], "/work");
		assert_eq!(new_session["params"]["mcpServers"], json!([]));
		self.reply(&new_session, json!({"sessionId": "slide-session"}))
			.await;

		let prompt = self.receive().await;
		assert_eq!(prompt["method"], "session/prompt");
		assert_eq!(prompt["params"]["sessionId"], "slide-session");
		assert_eq!(
			prompt["params"]["prompt"],
			json!([{"type": "text", "text": "Draft slide three"}])
		);
		prompt
	}

	async fn update(&mut self, session_id: &str, update: Value) {
		self.send(json!({
			"jsonrpc": "2.0",
			"method": "session/update",
			"params": {"sessionId": session_id, "update": update}
		}))
		.await;
	}
}

#[tokio::test]
async fn streams_only_the_requested_session_and_declines_permission() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
	let requester = exchange(
		stdin,
		stdout,
		PathBuf::from("/work"),
		new_prompt(),
		Duration::from_secs(5),
		CancellationToken::new(),
		move |event| events.send(event).unwrap(),
	);
	let agent = async {
		let mut agent = Agent::new(agent);
		let prompt = agent.receive_prompt().await;
		agent
			.update(
				"other-session",
				json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "other task"}}),
			)
			.await;
		agent
			.update(
				"slide-session",
				json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "internal thought"}}),
			)
			.await;
		agent
			.update(
				"slide-session",
				json!({"sessionUpdate": "tool_call", "toolCallId": "export", "title": "Export", "name": "export_slides", "status": "pending"}),
			)
			.await;
		agent
			.send(json!({
				"jsonrpc": "2.0",
				"id": 42,
				"method": "session/request_permission",
				"params": {
					"sessionId": "slide-session",
					"toolCall": {"toolCallId": "export"},
					"options": [
						{"optionId": "allow", "name": "Allow", "kind": "allow_always"},
						{"optionId": "deny", "name": "Deny", "kind": "reject_once"}
					]
				}
			}))
			.await;
		let decision = agent.receive().await;
		assert_eq!(decision["id"], 42);
		assert_eq!(
			decision["result"]["outcome"],
			json!({"outcome": "selected", "optionId": "deny"})
		);
		agent
			.update(
				"slide-session",
				json!({"sessionUpdate": "tool_call_update", "toolCallId": "export", "status": "failed"}),
			)
			.await;
		agent
			.update(
				"slide-session",
				json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Export was declined."}}),
			)
			.await;
		agent
			.reply(&prompt, json!({"stopReason": "end_turn"}))
			.await;
	};

	let (result, ()) = tokio::join!(requester, agent);
	assert_eq!(result.unwrap(), Outcome::Prompt(StopReason::EndTurn));
	assert!(matches!(
		observed.try_recv().unwrap(),
		TurnEvent::Initialized { .. }
	));
	assert!(
		matches!(observed.try_recv().unwrap(), TurnEvent::SessionStarted(id) if id.0.as_ref() == "slide-session")
	);
	assert!(matches!(
		observed.try_recv().unwrap(),
		TurnEvent::PromptQueued
	));
	assert!(matches!(
		observed.try_recv().unwrap(),
		TurnEvent::Update { source: UpdateSource::Live, update: Observation::Tool {
			id, name: Some(name), status: Some(ToolCallStatus::Pending),
		} } if id.0.as_ref() == "export" && name == "export_slides"
	));
	assert!(matches!(
		observed.try_recv().unwrap(),
		TurnEvent::Update { source: UpdateSource::Live, update: Observation::Tool { id, status: Some(ToolCallStatus::Failed), .. } }
			if id.0.as_ref() == "export"
	));
	assert!(
		matches!(observed.try_recv().unwrap(), TurnEvent::Update { source: UpdateSource::Live, update: Observation::Message(text) } if text == "Export was declined.")
	);
	assert!(observed.try_recv().is_err());
}

#[tokio::test]
async fn peer_disconnect_during_prompt_has_no_confirmed_outcome() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let (result, ()) = tokio::join!(
		exchange(
			stdin,
			stdout,
			PathBuf::from("/work"),
			new_prompt(),
			Duration::from_secs(5),
			CancellationToken::new(),
			|_| {},
		),
		async {
			Agent::new(agent).receive_prompt().await;
		}
	);
	assert_eq!(result, Err(TurnError::Disconnected));
}

#[tokio::test(start_paused = true)]
async fn peer_that_never_answers_initialize_hits_the_deadline() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let (result, ()) = tokio::join!(
		exchange(
			stdin,
			stdout,
			PathBuf::from("/work"),
			new_prompt(),
			Duration::from_secs(5),
			CancellationToken::new(),
			|_| panic!("there should be no session before initialization"),
		),
		async {
			let mut agent = Agent::new(agent);
			assert_eq!(agent.receive().await["method"], "initialize");
			assert!(agent.requests.next_line().await.unwrap().is_none());
		},
	);
	assert_eq!(result, Err(TurnError::TimedOut));
}

#[tokio::test]
async fn replays_history_without_sending_a_prompt() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let (events, mut observed) = tokio::sync::mpsc::unbounded_channel();
	let requester = exchange(
		stdin,
		stdout,
		PathBuf::from("/work"),
		Request::RecoverHistory {
			session: "slide-session".into(),
		},
		Duration::from_secs(5),
		CancellationToken::new(),
		move |event| events.send(event).unwrap(),
	);
	let agent = async {
		let mut agent = Agent::new(agent);
		let initialize = agent.receive().await;
		assert_eq!(initialize["method"], "initialize");
		agent
			.reply(
				&initialize,
				json!({
					"protocolVersion": 1,
					"agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}}}
				}),
			)
			.await;
		let load = agent.receive().await;
		assert_eq!(load["method"], "session/load");
		assert_eq!(load["params"]["sessionId"], "slide-session");
		agent
			.update(
				"slide-session",
				json!({
					"sessionUpdate": "user_message_chunk",
					"content": {"type": "text", "text": "Draft slide three"}
				}),
			)
			.await;
		agent.reply(&load, json!({})).await;
		assert!(agent.requests.next_line().await.unwrap().is_none());
	};
	let (result, ()) = tokio::join!(requester, agent);
	assert_eq!(result, Ok(Outcome::HistoryReplayed));
	assert!(matches!(
		observed.try_recv().unwrap(),
		TurnEvent::Initialized { .. }
	));
	assert!(matches!(observed.try_recv().unwrap(), TurnEvent::Update {
		source: UpdateSource::Replayed,
		update: Observation::RequestText(text),
	} if text == "Draft slide three"));
	assert!(
		matches!(observed.try_recv().unwrap(), TurnEvent::SessionRestored(id) if id.0.as_ref() == "slide-session")
	);
	assert!(observed.try_recv().is_err());
}

#[tokio::test]
async fn follows_up_in_the_restored_session_and_waits_for_cancellation_acknowledgement() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let cancel = CancellationToken::new();
	let requester = exchange(
		stdin,
		stdout,
		PathBuf::from("/work"),
		Request::Prompt {
			session: Some("slide-session".into()),
			text: "Update slide three".into(),
			model: Some("opus".into()),
		},
		Duration::from_secs(5),
		cancel.clone(),
		|_| {},
	);
	let agent = async {
		let mut agent = Agent::new(agent);
		let initialize = agent.receive().await;
		agent
			.reply(
				&initialize,
				json!({
					"protocolVersion": 1,
					"agentCapabilities": {"sessionCapabilities": {"resume": {}}}
				}),
			)
			.await;
		let resume = agent.receive().await;
		assert_eq!(resume["method"], "session/resume");
		assert_eq!(resume["params"]["sessionId"], "slide-session");
		let model_options = |current| {
			json!({"configOptions": [{
				"id": "model",
				"name": "Model",
				"category": "model",
				"type": "select",
				"currentValue": current,
				"options": [{"value": "sonnet", "name": "Sonnet"}, {"value": "opus", "name": "Opus"}]
			}]})
		};
		agent.reply(&resume, model_options("sonnet")).await;
		let selection = agent.receive().await;
		assert_eq!(selection["method"], "session/set_config_option");
		assert_eq!(selection["params"]["sessionId"], "slide-session");
		assert_eq!(selection["params"]["value"], "opus");
		agent.reply(&selection, model_options("opus")).await;
		let prompt = agent.receive().await;
		assert_eq!(prompt["method"], "session/prompt");
		assert_eq!(prompt["params"]["sessionId"], "slide-session");
		assert_eq!(prompt["params"]["prompt"][0]["text"], "Update slide three");
		cancel.cancel();
		let stop = agent.receive().await;
		assert_eq!(stop["method"], "session/cancel");
		assert_eq!(stop["params"]["sessionId"], "slide-session");
		agent
			.reply(&prompt, json!({"stopReason": "cancelled"}))
			.await;
	};
	let (result, ()) = tokio::join!(requester, agent);
	assert_eq!(result, Ok(Outcome::Prompt(StopReason::Cancelled)));
}

#[tokio::test]
async fn unsupported_restoration_does_not_open_a_replacement_session() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let requester = exchange(
		stdin,
		stdout,
		PathBuf::from("/work"),
		Request::Prompt {
			session: Some("slide-session".into()),
			text: "Update slide three".into(),
			model: None,
		},
		Duration::from_secs(5),
		CancellationToken::new(),
		|_| {},
	);
	let agent = async {
		let mut agent = Agent::new(agent);
		let initialize = agent.receive().await;
		agent
			.reply(&initialize, json!({"protocolVersion": 1}))
			.await;
		assert!(agent.requests.next_line().await.unwrap().is_none());
	};
	let (result, ()) = tokio::join!(requester, agent);
	assert_eq!(result, Err(TurnError::RestorationUnsupported));
}

#[tokio::test]
async fn unavailable_named_model_prevents_the_prompt() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let requester = exchange(
		stdin,
		stdout,
		PathBuf::from("/work"),
		Request::Prompt {
			session: None,
			text: "Update slide three".into(),
			model: Some("opus".into()),
		},
		Duration::from_secs(5),
		CancellationToken::new(),
		|_| {},
	);
	let agent = async {
		let mut agent = Agent::new(agent);
		let initialize = agent.receive().await;
		agent
			.reply(&initialize, json!({"protocolVersion": 1}))
			.await;
		let open = agent.receive().await;
		assert_eq!(open["method"], "session/new");
		agent
			.reply(
				&open,
				json!({
					"sessionId": "slide-session",
					"configOptions": [{
						"id": "model",
						"name": "Model",
						"category": "model",
						"type": "select",
						"currentValue": "sonnet",
						"options": [{"value": "sonnet", "name": "Sonnet"}]
					}]
				}),
			)
			.await;
		assert!(agent.requests.next_line().await.unwrap().is_none());
	};
	let (result, ()) = tokio::join!(requester, agent);
	assert_eq!(result, Err(TurnError::ModelUnavailable));
}
