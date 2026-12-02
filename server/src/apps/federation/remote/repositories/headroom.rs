//! Registered definitions and private contents retain their native read authority.
use crate::federation::Federation;
use aidash_application::{
	Result, ports::execution::headroom::Definitions, registry::DefinitionValidation,
};
use aidash_domain::{Run, RunMetadata, registry::Entry, tenancy::TenantName};
use async_trait::async_trait;
use serde_json::Value;
use std::borrow::Cow;
use uuid::Uuid;

pub(crate) struct Context<'a>(
	pub(crate) &'a Federation,
	pub(crate) Option<(&'a Run, &'a TenantName)>,
);

impl Context<'_> {
	async fn execution(&self, id: Uuid) -> Result<Cow<'_, Run>> {
		if let Some((run, _)) = self.1 {
			return Ok(Cow::Borrowed(run));
		}
		Ok(Cow::Owned(
			self.0
				.store
				.run(&self.0.store.run_tenancy(id).await?, id)
				.await?,
		))
	}

	async fn tenant(&self, id: Uuid) -> Result<Cow<'_, TenantName>> {
		if let Some((_, tenant)) = self.1 {
			return Ok(Cow::Borrowed(tenant));
		}
		Ok(Cow::Owned(self.0.store.run_tenant(id).await?))
	}
}

#[async_trait]
impl Definitions for Context<'_> {
	fn node(&self) -> &str {
		self.0.config.deployment.as_str()
	}
	async fn snapshot(
		&self,
		run: &RunMetadata,
	) -> Result<aidash_domain::registry::bindings::BindingSnapshot> {
		self.execution(run.id)
			.await?
			.context
			.binding_snapshot
			.as_deref()
			.cloned()
			.ok_or_else(|| aidash_application::Error::Invalid("Run has no Binding snapshot".into()))
	}
	async fn definition(&self, run: &RunMetadata, id: &str, version: &str) -> Result<Entry> {
		let tenant = self.tenant(run.id).await?;
		self.0
			.registry
			.get_for_run(&tenant, run.clone(), id, version)
			.await
			.map_err(Into::into)
	}
	async fn documents(
		&self,
		run: &RunMetadata,
		sources: &[Entry],
		budget: &aidash_domain::registry::knowledge::delivery::Budget,
	) -> Result<Value> {
		let tenant = self.tenant(run.id).await?;
		self.0
			.registry
			.deliver_documents(&tenant, sources, budget)
			.await
			.map_err(Into::into)
	}
	fn validation(&self) -> DefinitionValidation {
		crate::bootstrap::registry_validation_for(&self.0.store)
	}
	async fn standing_instructions(
		&self,
		run: &RunMetadata,
	) -> Result<aidash_domain::standing_instructions::StandingInstructions> {
		Ok(self
			.execution(run.id)
			.await?
			.context
			.standing_instructions
			.clone()
			.unwrap_or_default())
	}
	async fn pinned_headroom(&self, run: Uuid) -> Result<usize> {
		if self.1.is_some() {
			// The new execution is still in its admission transaction.
			return Ok(0);
		}
		aidash_application::capabilities::skills::context_headroom_reserve(
			&mut crate::bootstrap::skill_headroom(&self.0.store),
			run,
		)
		.await
	}
}
