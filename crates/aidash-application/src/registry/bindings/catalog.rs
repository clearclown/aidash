//! Registry admission uses immutable documents without legacy overlays.
use crate::{
	Error, Result,
	ports::{
		bindings::{BindingCatalog, StoredAgentPlugin},
		registry::DefinitionLookup,
	},
};
use aidash_domain::registry::{Entry, Projection, bindings::QualifiedRef};
use async_trait::async_trait;

pub struct LookupCatalog<'a> {
	pub definitions: &'a mut dyn DefinitionLookup,
	pub node: &'a str,
}
#[async_trait]
impl BindingCatalog for LookupCatalog<'_> {
	async fn definition(&mut self, reference: &QualifiedRef) -> Result<Entry> {
		if reference.registry_deployment != self.node {
			return Err(Error::Invalid(
				"Binding origin is unavailable on this Node".into(),
			));
		}
		self.definitions
			.definition(&reference.id, &reference.version)
			.await
	}
	async fn agent_plugin(&mut self, digest: &str) -> Result<Option<StoredAgentPlugin>> {
		self.definitions.agent_plugin(digest).await
	}
	async fn installation(&mut self, projection: &Projection) -> Result<()> {
		self.definitions.binding_installation(projection).await
	}
	async fn source(&mut self, definition: &Entry) -> Result<()> {
		use aidash_domain::registry::bindings::sources::NativeSource;
		if definition.kind == "skill" {
			return Ok(());
		}
		let descriptor =
			aidash_domain::registry::bindings::sources::validate_definition(definition)?;
		// A Run of an Agent version starts once its uploaded Reference Documents
		// are extracted, so what it is sent never changes between its steps
		// (#1168, #624). The caller may try again later.
		if descriptor.is_some_and(|descriptor| {
			matches!(descriptor.source, NativeSource::PrivateReferences { .. })
		}) {
			let extracting = self.definitions.extracting_documents(definition).await?;
			if extracting > 0 {
				return Err(Error::Conflict(format!(
					"REFERENCE_DOCUMENTS_EXTRACTING: {extracting} Reference Documents of this Agent version are still being extracted; try again once they are ready"
				)));
			}
		}
		Ok(())
	}
}

/// Tenant and receiver-export paths cannot borrow the Node's Peer Credential
/// to import another Node's definitions.
pub struct LocalCatalog<'a>(pub LookupCatalog<'a>);
#[async_trait]
impl BindingCatalog for LocalCatalog<'_> {
	async fn definition(&mut self, reference: &QualifiedRef) -> Result<Entry> {
		self.0.definition(reference).await
	}
	async fn agent_plugin(&mut self, digest: &str) -> Result<Option<StoredAgentPlugin>> {
		self.0.agent_plugin(digest).await
	}
	async fn installation(&mut self, projection: &Projection) -> Result<()> {
		self.0.installation(projection).await
	}
	async fn source(&mut self, definition: &Entry) -> Result<()> {
		self.0.source(definition).await
	}
}

#[cfg(test)]
mod tests;
