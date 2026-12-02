//! Operations available to the built-in Conductor of a conducted Thread.
pub const ID: &str = "aidash.conductor";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const TOOLS: &[&str] = &[
	"goal_propose",
	"topology_check",
	"topology_apply",
	"work_handoff",
];

pub fn allows(operation: &str) -> bool {
	TOOLS.contains(&operation)
		|| matches!(
			operation,
			"thread_read"
				| "human_request"
				| "thread_observe"
				| "thread_search"
				| "thread_message"
				| "skill_list"
				| "skill_load"
				| "skill_read"
				| "file_search"
				| "file_read"
				| "drive_search"
				| "agent_discover"
		)
}

/// A grant-free document can be applied without requesting an approval.
pub fn grants_nothing(document: &str) -> bool {
	crate::topology::decode(document).is_ok_and(|doc| doc.participants.iter().all(|p| matches!(p,
		crate::topology::Participant::Agent { tools, secrets, .. } | crate::topology::Participant::Person { tools, secrets, .. } | crate::topology::Participant::Draft { tools, secrets, .. } if tools.is_empty() && secrets.is_empty())))
}

/// Check the resolved operation, independent of the name advertised to a model.
pub fn permits(agent: &str, version: &str, operation: &str) -> bool {
	if agent == ID {
		version == VERSION && allows(operation)
	} else {
		!TOOLS.contains(&operation)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn conductor_cannot_create_work_outside_the_topology_or_access_memory() {
		for op in [
			"task_create",
			"task_delegate",
			"subnode_create",
			"task_wait",
			"memory_recall",
			"memory_reflect",
			"memory_mutate",
			"deliverable_note",
			"connection_request",
			"duty_list",
		] {
			assert!(!permits(ID, VERSION, op), "{op}");
		}
		for op in TOOLS {
			assert!(permits(ID, VERSION, op));
			assert!(!permits("worker", VERSION, op));
		}
	}
}
