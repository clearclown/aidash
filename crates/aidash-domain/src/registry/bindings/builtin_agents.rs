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
		"aidash.data-analyst" | "aidash.document-maker" => &[("code_interpreter", "1.1.0")],
		_ => &[],
	}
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
		|| (!sandbox_tools(&agent.id).is_empty()
			&& agent.id != "aidash.developer"
			&& matches!(operation, "python_poll" | "python_cancel")
			&& target.version == "1.0.0"))
		.then_some(operation)
}
