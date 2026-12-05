//! Fixed memory learning roles are provisioned by the ordinary approval flow.
use crate::{
	Error, Result, apps::identity::repositories::approval_preferences::is_person,
	authorization::access::Access, federation::Federation,
};
use aidash_domain::{
	memory::learning_roles::openrouter_roles, nodes::NodeName, registry::EntityRef,
};

pub(crate) async fn provision_requested_role(
	access: &mut Access,
	runtime: &Federation,
	node: &NodeName,
	agent: &EntityRef,
) -> Result<()> {
	let Some(role) = openrouter_roles()
		.into_iter()
		.find(|role| role.agent.id == agent.id && role.agent.version == agent.version)
	else {
		return Ok(());
	};
	if !is_person(&access.snapshot.bundle, &access.identity.subject) {
		return Err(Error::Forbidden);
	}
	access.use_node(node.clone()).await?;
	// Register this fixed declaration even on a Deployment whose Secret
	// Store is absent. Admission still checks the Deployment and the Tenant's
	// live Provider Credential before the definition can be used.
	let validation = runtime
		.registry
		.validation()
		.with_provider_credentials(true);
	for entry in [&role.model, &role.agent] {
		crate::apps::registry::repositories::register_in(
			&mut access.tx,
			entry,
			runtime.config.deployment.as_str(),
			&validation,
		)
		.await?;
	}
	Ok(())
}
