//! Deployment-provided tools whose work reaches an external service (ADR 0187).
use super::{
	ToolEffect, provider_tools,
	providers::{ToolDescriptor, ToolTier},
};

/// Only a positive MCP server annotation establishes a read.
pub fn mcp_effect(read_only_hint: Option<bool>) -> ToolEffect {
	if read_only_hint == Some(true) {
		ToolEffect::ReadOnly
	} else {
		ToolEffect::Unsafe
	}
}

/// HTTP methods are case-sensitive.
pub fn web_request_effect(method: &str) -> ToolEffect {
	match method {
		"GET" | "HEAD" => ToolEffect::ReadOnly,
		_ => ToolEffect::Unsafe,
	}
}

impl ToolDescriptor {
	/// The older tier values are still part of immutable Registry records.
	/// Classify those operations by provider identity so pinned revisions, too,
	/// follow the Tenant switch and the current approval policy.
	pub fn is_preinstalled(&self) -> bool {
		self.tier == ToolTier::Preinstalled
			|| matches!(
				(self.provider.as_str(), self.operation.as_str()),
				("core.egress@1", "outbound_get") | ("research.page@1", "fetch")
			) || provider_tools::declaration(&self.provider)
			.is_some_and(|tool| tool.alias == self.operation)
	}
}
