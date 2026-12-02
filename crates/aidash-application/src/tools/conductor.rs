//! Schemas for operations reserved to the built-in Conductor.
use super::Builtin;
use serde_json::json;

pub(super) fn builtins() -> impl Iterator<Item = Builtin> {
	aidash_domain::tool::conductor::TOOLS.iter().map(|&name| {
		let (description, properties, required) = match name {
			"goal_propose" => ("Propose the completion conditions for this Root Task.",json!({"goal":{"type":"string","minLength":1,"maxLength":4000}, "saved_topology":{"type":"object","properties":{"id":{"type":"string"},"version":{"type":"string"}},"required":["id","version"],"additionalProperties":false}}),"goal"),
			"topology_search" => ("Find approved saved Topologies by the requests their reasons describe.",json!({"query":{"type":"string"}}),"query"),
			"topology_check" => ("Check the Topology document against this Node and requester's authority.",json!({"document":{"type":"string"}}),"document"),
			"topology_apply" => ("Replace the whole team using the checked document. Supply its current revision on replacement.",json!({"document":{"type":"string"},"revision":{"type":"integer","minimum":1}}),"document"),
			"work_handoff" => ("Hand the instruction to the team's Entry Point and wait for its return.",json!({"instruction":{"type":"string","minLength":1}}),"instruction"),
			_ => unreachable!()
		};
		Builtin{name,description,contract:aidash_domain::tool::builtin_contract(name).expect("declared Conductor tool"),schema:json!({"type":"object","properties":properties,"required":[required],"additionalProperties":false})}
	})
}
