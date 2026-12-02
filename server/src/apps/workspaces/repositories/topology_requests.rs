//! A Graph View edit is a person-authored message, serialized with replacement.
use super::{channels, conducted};
use crate::apps::workspaces::{access::Lease, posting, serializers::ChannelMessageInput};
use crate::{Error, Result, authorization::identity::Actor, federation::Federation};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditChange {
	path: String,
	#[serde(
		default,
		deserialize_with = "present_value",
		skip_serializing_if = "Option::is_none"
	)]
	before: Option<Value>,
	#[serde(
		default,
		deserialize_with = "present_value",
		skip_serializing_if = "Option::is_none"
	)]
	after: Option<Value>,
}

fn present_value<'de, D: serde::Deserializer<'de>>(
	source: D,
) -> std::result::Result<Option<Value>, D::Error> {
	Value::deserialize(source).map(Some)
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditRequest {
	expected_revision: i64,
	document: Value,
	changes: Vec<EditChange>,
	reason: String,
	summary: String,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct PostedRequest {
	pub message_id: Uuid,
}

pub(crate) async fn post(
	f: &Federation,
	actor: Actor,
	thread: Uuid,
	key: Uuid,
	edit: EditRequest,
) -> Result<PostedRequest> {
	let mut lease = Lease::begin_message_create(&f.store, actor, thread).await?;
	let result = post_locked(f, &mut lease, thread, key, edit).await;
	let posted = lease.finish(result).await?;
	f.notify.notify_waiters();
	Ok(posted)
}

async fn post_locked(
	f: &Federation,
	lease: &mut Lease,
	thread: Uuid,
	key: Uuid,
	edit: EditRequest,
) -> Result<PostedRequest> {
	aidash_domain::nonempty(&edit.reason, "reason")?;
	let document = serde_json::to_string(&edit.document)?;
	if document.len() > aidash_domain::topology::MAX_DOCUMENT_BYTES {
		return Err(Error::Invalid("Topology document exceeds 256 KiB.".into()));
	}
	if conducted::closed(lease.tx(), thread).await? {
		return Err(Error::Conflict("The Thread is closed.".into()));
	}
	let (run, task) = channels::root_execution(lease, thread)
		.await?
		.filter(|(r, _)| r.agent_id == aidash_domain::tool::conductor::ID)
		.ok_or(Error::Forbidden)?;
	let revision = crate::authorization::execution::conductor::saved(lease.access_mut(), thread)
		.await?
		.map_or(0, |s| s.revision);
	if edit.expected_revision != revision {
		return Err(Error::Conflict("The Topology revision changed.".into()));
	}
	let changes = edit
		.changes
		.iter()
		.map(serde_json::to_string)
		.collect::<std::result::Result<Vec<_>, _>>()?
		.join("\n");
	let violations = aidash_domain::topology::parse(
		&document,
		&crate::authorization::execution::conductor::SUPPORTED,
	)
	.err();
	let findings = violations
		.map(|v| serde_json::to_string(&v))
		.transpose()?
		.unwrap_or_else(|| "nothing".into());
	let content = format!(
		"The person edited the team in the Graph View and sent it to you.\n\nRevision they started from: {revision}\nWhat they changed:\n{}\n{changes}\nThe structure they want:\n{document}\nTheir reason: {}\nWhat the editor's check found: {findings}",
		edit.summary, edit.reason
	);
	let (message, inserted) = posting::post(
		&f.store,
		Some(f),
		lease,
		thread,
		ChannelMessageInput {
			content,
			idempotency_key: key,
			attachment_ids: vec![],
			file_versions: vec![],
		},
	)
	.await?;
	if inserted {
		if !posting::deliver(f, lease, (run, task), &message).await? {
			return Err(Error::Conflict(
				"The Conductor cannot receive the request.".into(),
			));
		}
		f.store
			.event(
				lease.tx(),
				Some(thread),
				"topology.requested",
				json!({"message_id":message.message.id,"summary":edit.summary,"reason":edit.reason}),
			)
			.await?;
	}
	Ok(PostedRequest {
		message_id: message.message.id,
	})
}
