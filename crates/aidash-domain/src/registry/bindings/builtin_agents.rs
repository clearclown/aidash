//! Exact identities and optional Runner bindings of the release-owned Agents.
use super::QualifiedRef;

pub const VERSION: &str = "1.0.0";
pub const IDS: [&str; 8] = [
	"aidash.general-assistant",
	"aidash.researcher",
	"aidash.developer",
	"aidash.code-reviewer",
	"aidash.data-analyst",
	"aidash.document-maker",
	"aidash.writer-translator",
	"aidash.secretary",
];

pub fn sandbox_tools(id: &str) -> &'static [(&'static str, &'static str)] {
	match id {
		"aidash.developer" => &[("shell", "1.1.0"), ("apply_patch", "1.1.0")],
		"aidash.data-analyst" => &[("code_interpreter", "1.1.0"), ("document_read", "1.0.0")],
		"aidash.document-maker" => &[("document_read", "1.0.0"), ("document_create", "1.0.0")],
		_ => &[],
	}
}

/// Page reading is a versioned optional dependency for the request-reading
/// Agents. Keep this pin when the provider releases a later declaration.
pub fn page_target(node: &str) -> QualifiedRef {
	QualifiedRef {
		registry_deployment: node.into(),
		id: "aidash.research.page.fetch".into(),
		version: "2.0.0".into(),
	}
}

pub fn optional_page(agent: &QualifiedRef, target: &QualifiedRef) -> bool {
	((agent.id == crate::tool::conductor::ID && agent.version == crate::tool::conductor::VERSION)
		|| (matches!(
			agent.id.as_str(),
			"aidash.general-assistant" | "aidash.researcher"
		) && agent.version == VERSION))
		&& target == &page_target(&agent.registry_deployment)
}

pub fn optional_tool(agent: &QualifiedRef, target: &QualifiedRef) -> bool {
	optional_page(agent, target) || optional_sandbox_operation(agent, target).is_some()
}

/// Metadata can be pinned before Catalog Approval. Execution still requires it.
pub fn optional_sandbox_operation<'a>(
	agent: &QualifiedRef,
	target: &'a QualifiedRef,
) -> Option<&'a str> {
	if let Some(operation) = crate::tool::configurator::sandbox_operation(agent, target) {
		return Some(operation);
	}
	if agent.version != VERSION || agent.registry_deployment != target.registry_deployment {
		return None;
	}
	let operation = target.id.strip_prefix("aidash.")?;
	(sandbox_tools(&agent.id).contains(&(operation, target.version.as_str()))
		|| (agent.id == "aidash.developer"
			&& matches!(operation, "shell_poll" | "shell_cancel")
			&& target.version == "1.0.0")
		|| (agent.id == "aidash.data-analyst"
			&& matches!(operation, "python_poll" | "python_cancel")
			&& target.version == "1.0.0")
		|| (matches!(
			agent.id.as_str(),
			"aidash.data-analyst" | "aidash.document-maker"
		) && matches!(operation, "document_poll" | "document_cancel")
			&& target.version == "1.0.0"))
		.then_some(operation)
}
