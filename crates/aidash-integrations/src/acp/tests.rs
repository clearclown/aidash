use std::{path::PathBuf, time::Duration};

use serde_json::{Value, json};
use tokio::io::{
	AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf, split,
};

use super::{StopReason, ToolCallStatus, TurnError, TurnEvent, prompt};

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
	let requester = prompt(
		stdin,
		stdout,
		PathBuf::from("/work"),
		"Draft slide three".into(),
		Duration::from_secs(5),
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
	assert_eq!(result.unwrap(), StopReason::EndTurn);
	assert!(
		matches!(observed.try_recv().unwrap(), TurnEvent::SessionStarted(id) if id.0.as_ref() == "slide-session")
	);
	assert!(matches!(
		observed.try_recv().unwrap(),
		TurnEvent::ToolReported {
			id, name: Some(name), status: Some(ToolCallStatus::Pending),
		} if id.0.as_ref() == "export" && name == "export_slides"
	));
	assert!(matches!(
		observed.try_recv().unwrap(),
		TurnEvent::ToolReported { id, status: Some(ToolCallStatus::Failed), .. }
			if id.0.as_ref() == "export"
	));
	assert!(
		matches!(observed.try_recv().unwrap(), TurnEvent::Message(text) if text == "Export was declined.")
	);
	assert!(observed.try_recv().is_err());
}

#[tokio::test]
async fn peer_disconnect_during_prompt_has_no_confirmed_outcome() {
	let (client, agent) = tokio::io::duplex(8192);
	let (stdout, stdin) = split(client);
	let (result, ()) = tokio::join!(
		prompt(
			stdin,
			stdout,
			PathBuf::from("/work"),
			"Draft slide three".into(),
			Duration::from_secs(5),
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
		prompt(
			stdin,
			stdout,
			PathBuf::from("/work"),
			"Draft slide three".into(),
			Duration::from_secs(5),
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
