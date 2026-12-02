//! Schemas for operations reserved to the built-in Conductor.
use super::Builtin;
use serde_json::json;

pub(super) fn builtins() -> impl Iterator<Item = Builtin> {
	aidash_domain::tool::conductor::TOOLS.iter().map(|&name| {
		let (description, properties, required) = match name {
			"goal_propose" => ("Propose the completion conditions for this Root Task.",json!({"goal":{"type":"string","minLength":1,"maxLength":4000}}),"goal"),
			"topology_check" => ("Check the Topology document against this Node and requester's authority.",json!({"document":{"type":"string"}}),"document"),
			"topology_apply" => ("Replace the whole team using the checked document. Supply its current revision on replacement.",json!({"document":{"type":"string"},"revision":{"type":"integer","minimum":1}}),"document"),
			"work_handoff" => ("Hand work to the Entry Point. To answer a receiving Node, copy the question identifiers it supplied and put the answer in instruction.",json!({"instruction":{"type":"string","minLength":1},"question":{"type":"object","properties":{"task":{"type":"string","format":"uuid"},"grant":{"type":"string","format":"uuid"},"request":{"type":"string","format":"uuid"}},"required":["task","grant","request"],"additionalProperties":false}}),"instruction"),
			_ => unreachable!()
		};
		Builtin{name,description,contract:aidash_domain::tool::builtin_contract(name).expect("declared Conductor tool"),schema:json!({"type":"object","properties":properties,"required":[required],"additionalProperties":false})}
	})
}
