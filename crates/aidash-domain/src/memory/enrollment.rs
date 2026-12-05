//! User consent and pinned billing for system-managed memory Duties.
use crate::registry::EntityRef;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Route {
	ChatGptPlan,
	OpenRouter,
	DeploymentHosted,
}

/// A persisted choice of the two catalog entries and the intended billing route.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Selection {
	pub extraction_agent: EntityRef,
	pub consolidation_agent: EntityRef,
	pub route: Route,
}

/// Concrete authority resolved from the Requester's selection by the host.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Payer {
	ChatGptPlan { connection: Uuid, identity: Uuid },
	OpenRouter { credential: Uuid },
	DeploymentHosted,
}

impl Payer {
	pub fn route(&self) -> Route {
		match self {
			Self::ChatGptPlan { .. } => Route::ChatGptPlan,
			Self::OpenRouter { .. } => Route::OpenRouter,
			Self::DeploymentHosted => Route::DeploymentHosted,
		}
	}
}
