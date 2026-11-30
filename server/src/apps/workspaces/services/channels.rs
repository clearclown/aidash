//! Channel use cases resolved through the request DI context.
use crate::apps::workspaces::{access::Lease, attachments, history, posting, serializers::*};
use crate::{Result, authorization::identity::Actor, federation::Federation};
use reinhardt::injectable;
use uuid::Uuid;

#[derive(Clone)]
pub struct Channels {
	runtime: Federation,
	actor: Actor,
}

#[injectable(scope = "request")]
pub async fn channels(#[inject] runtime: Federation, #[inject] actor: Actor) -> Channels {
	Channels { runtime, actor }
}

impl Channels {
	pub async fn post_message(
		&self,
		thread: Uuid,
		input: ChannelMessageInput,
	) -> Result<ChannelMessage> {
		crate::http::validate(&input)?;
		// A File version cited from a Run on another Node is retained there, so
		// its grant's chain is re-evaluated before this message's transaction.
		crate::apps::execution::capabilities::services::federation_previews::require_cited_chains(
			&self.runtime,
			&self.actor,
			&input.file_versions,
		)
		.await?;
		let mut lease =
			Lease::begin_message_create(&self.runtime.store, self.actor.clone(), thread).await?;
		let result = async {
			// Serialize Root Task selection with concurrent starts and sends.
			crate::apps::workspaces::models::Thread::lock_existing(&mut **lease.tx(), thread)
				.await?;
			// Like direct execution input, lock the execution before appending
			// any events so finalization can keep the same lock order.
			let root =
				crate::apps::workspaces::repositories::channels::root_execution(&mut lease, thread)
					.await?;
			let (mut message, inserted) = posting::post(
				&self.runtime.store,
				Some(&self.runtime),
				&mut lease,
				thread,
				input,
			)
			.await?;
			let mut attachments: Vec<_> = message.attachments.iter_mut().collect();
			super::readability::annotate(
				&mut lease,
				thread,
				self.runtime.config.deployment.as_str(),
				&mut attachments,
			)
			.await?;
			let delivered = if let Some(root) = root.filter(|_| inserted) {
				posting::deliver(&self.runtime, &mut lease, root, &message).await?;
				true
			} else {
				false
			};
			Ok((message, delivered))
		}
		.await;
		let (message, delivered) = lease.finish(result).await?;
		if delivered {
			self.runtime.notify.notify_waiters();
		}
		Ok(message)
	}

	pub async fn history(
		&self,
		thread: Uuid,
		input: ChannelHistoryQuery,
	) -> Result<ChannelMessagePage> {
		crate::http::validate(&input)?;
		let mut lease = Lease::begin(
			&self.runtime.store,
			self.actor.clone(),
			thread,
			"thread.read",
		)
		.await?;
		lease.access_mut().lists = true;
		let result = history::page(&self.runtime.store, &mut lease, thread, input).await;
		let result = match result {
			Ok(mut page) => {
				let mut attachments: Vec<_> = page
					.messages
					.iter_mut()
					.flat_map(|message| message.attachments.iter_mut())
					.collect();
				super::readability::annotate(
					&mut lease,
					thread,
					self.runtime.config.deployment.as_str(),
					&mut attachments,
				)
				.await
				.map(|()| page)
			}
			Err(error) => Err(error),
		};
		lease.finish(result).await
	}
	pub async fn upload(
		&self,
		thread: Uuid,
		input: ChannelAttachmentUploadQuery,
		body: &[u8],
	) -> Result<ChannelAttachment> {
		crate::http::validate(&input)?;
		let mut lease = Lease::begin(
			&self.runtime.store,
			self.actor.clone(),
			thread,
			"message.create",
		)
		.await?;
		let result =
			attachments::upload(&self.runtime.store, &mut lease, thread, input, body).await;
		let result = match result {
			Ok(mut attachment) => super::readability::annotate(
				&mut lease,
				thread,
				self.runtime.config.deployment.as_str(),
				&mut [&mut attachment],
			)
			.await
			.map(|()| attachment),
			Err(error) => Err(error),
		};
		lease.finish(result).await
	}
	pub async fn describe(
		&self,
		thread: Uuid,
		attachment: Uuid,
		input: ChannelAttachmentDescription,
	) -> Result<ChannelAttachment> {
		crate::http::validate(&input)?;
		let mut lease = Lease::begin(
			&self.runtime.store,
			self.actor.clone(),
			thread,
			"message.create",
		)
		.await?;
		let result = attachments::describe(
			&self.runtime.store,
			&mut lease,
			thread,
			attachment,
			&input.description,
		)
		.await;
		lease.finish(result).await
	}
	pub async fn download(
		&self,
		thread: Uuid,
		attachment: Uuid,
	) -> Result<(ChannelAttachment, Vec<u8>)> {
		let mut lease = Lease::begin(
			&self.runtime.store,
			self.actor.clone(),
			thread,
			"thread.read",
		)
		.await?;
		let result =
			attachments::download(&self.runtime.store, &mut lease, thread, attachment).await;
		lease.finish(result).await
	}
}
