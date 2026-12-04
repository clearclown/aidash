//! ACP v1 over streams supplied by the caller. The caller owns process isolation and lifecycle.

use std::{
	io,
	path::PathBuf,
	sync::{Arc, OnceLock},
	time::Duration,
};

use agent_client_protocol::{
	Client, ErrorCode, Lines, is_connection_terminated, is_incoming_transport_closed,
	on_receive_notification, on_receive_request,
	schema::ProtocolVersion,
	v1::schema::{
		ContentBlock, Implementation, InitializeRequest, NewSessionRequest, PermissionOptionKind,
		PromptRequest, RequestPermissionOutcome, RequestPermissionRequest,
		RequestPermissionResponse, SelectedPermissionOutcome, SessionId, SessionNotification,
		SessionUpdate, StopReason, TextContent, ToolCallId, ToolCallStatus,
	},
};
use futures_util::{SinkExt, TryStreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{FramedRead, FramedWrite, LinesCodec};

const MAX_INCOMING_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// An observed update for this turn. Text is Task content and belongs in an
/// access-controlled record.
pub enum TurnEvent {
	SessionStarted(SessionId),
	Message(String),
	ToolReported {
		id: ToolCallId,
		name: Option<String>,
		status: Option<ToolCallStatus>,
	},
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TurnError {
	#[error("the ACP agent selected unsupported protocol version {0}")]
	UnsupportedVersion(ProtocolVersion),
	#[error("the ACP agent disconnected before confirming the outcome")]
	Disconnected,
	#[error("the ACP turn reached its deadline before confirming the outcome")]
	TimedOut,
	#[error("ACP request failed with code {0}")]
	Protocol(ErrorCode),
}

impl From<agent_client_protocol::Error> for TurnError {
	fn from(error: agent_client_protocol::Error) -> Self {
		if is_connection_terminated(&error) || is_incoming_transport_closed(&error) {
			Self::Disconnected
		} else {
			Self::Protocol(error.code)
		}
	}
}

/// Sends one text prompt in a fresh session. The returned stop reason describes
/// the ACP turn. The caller determines whether the requested work was delivered.
/// This adapter grants no client file, terminal, MCP, or tool permissions.
pub async fn prompt(
	agent_stdin: impl AsyncWrite + Send + Unpin + 'static,
	agent_stdout: impl AsyncRead + Send + Unpin + 'static,
	cwd: PathBuf,
	text: String,
	timeout: Duration,
	observe: impl Fn(TurnEvent) + Send + Sync + 'static,
) -> Result<StopReason, TurnError> {
	let incoming = FramedRead::new(
		agent_stdout,
		LinesCodec::new_with_max_length(MAX_INCOMING_FRAME_BYTES),
	)
	.map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid ACP input frame"));
	let outgoing = SinkExt::<String>::sink_map_err(
		FramedWrite::new(agent_stdin, LinesCodec::new()),
		io::Error::other,
	);
	let session = Arc::new(OnceLock::new());
	let observe = Arc::new(observe);
	let update_session = Arc::clone(&session);
	let permission_session = Arc::clone(&session);
	let observe_update = Arc::clone(&observe);

	let turn = Client
		.v1()
		.on_receive_notification(
			async move |notification: SessionNotification, _| {
				if update_session.get() == Some(&notification.session_id)
					&& let Some(event) = reported_event(notification.update)
				{
					observe_update(event);
				}
				Ok(())
			},
			on_receive_notification!(),
		)
		.on_receive_request(
			async move |request: RequestPermissionRequest, responder, _| {
				if permission_session.get() != Some(&request.session_id) {
					return responder
						.respond_with_error(agent_client_protocol::Error::invalid_params());
				}
				let outcome = request
					.options
					.into_iter()
					.find(|option| option.kind == PermissionOptionKind::RejectOnce)
					.map_or(RequestPermissionOutcome::Cancelled, |option| {
						RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(
							option.option_id,
						))
					});
				responder.respond(RequestPermissionResponse::new(outcome))
			},
			on_receive_request!(),
		)
		.connect_with(Lines::new(outgoing, incoming), async move |connection| {
			let client_info =
				Implementation::new("aidash", env!("CARGO_PKG_VERSION")).title("Aidash");
			let initialized = connection
				.send_request(InitializeRequest::new(ProtocolVersion::V1).client_info(client_info))
				.block_task()
				.await?;
			if initialized.protocol_version != ProtocolVersion::V1 {
				return Ok(Err(TurnError::UnsupportedVersion(
					initialized.protocol_version,
				)));
			}
			let opened = connection
				.send_request(NewSessionRequest::new(cwd))
				.block_task()
				.await?;
			let session_id = opened.session_id;
			session.get_or_init(|| session_id.clone());
			observe(TurnEvent::SessionStarted(session_id.clone()));
			let response = connection
				.send_request(PromptRequest::new(
					session_id,
					vec![ContentBlock::Text(TextContent::new(text))],
				))
				.block_task()
				.await?;
			Ok(Ok(response.stop_reason))
		});

	tokio::time::timeout(timeout, turn)
		.await
		.map_err(|_| TurnError::TimedOut)?
		.map_err(TurnError::from)?
}

fn reported_event(update: SessionUpdate) -> Option<TurnEvent> {
	match update {
		SessionUpdate::AgentMessageChunk(chunk) => match chunk.content {
			ContentBlock::Text(content) => Some(TurnEvent::Message(content.text)),
			_ => None,
		},
		SessionUpdate::ToolCall(call) => Some(TurnEvent::ToolReported {
			id: call.tool_call_id,
			name: call.name,
			status: Some(call.status),
		}),
		SessionUpdate::ToolCallUpdate(update) => Some(TurnEvent::ToolReported {
			id: update.tool_call_id,
			name: update.fields.name,
			status: update.fields.status,
		}),
		_ => None,
	}
}

#[cfg(test)]
mod tests;
