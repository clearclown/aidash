//! Release-pinned Conductor and the Skill it reads on its first turn.
use aidash_domain::registry::{
	Entry,
	bindings::{DEFAULT_TOOLS, QualifiedRef},
};
pub use aidash_domain::tool::conductor::{ID, VERSION};
use serde_json::json;
pub const GUIDE: &str = "aidash.conducting-guide";

pub fn definitions(node: &str) -> crate::Result<[Entry; 2]> {
	let guide = json!({"id":GUIDE,"kind":"skill","version":VERSION,
		"name":{"en":"Conducting guide"},"description":{"en":"Settle a request, choose its team and judge the result."},
		"tags":["system"],"languages":[],"capabilities":[],"schema":{},
		"config":{"instructions":include_str!("conducting-guide.md")}});
	let mut bindings = vec![
		json!({"kind":"skill","target":{"registry_deployment":node,"id":GUIDE,"version":VERSION}}),
	];
	for &name in aidash_domain::tool::conductor::TOOLS {
		bindings
			.push(json!({"kind":"tool","target":QualifiedRef::builtin(node,name),"alias":name}));
	}
	let removed: Vec<_> = DEFAULT_TOOLS
		.iter()
		.copied()
		.filter(|op| !aidash_domain::tool::conductor::allows(op))
		.collect();
	let agent = json!({"id":ID,"kind":"agent","version":VERSION,
		"name":{"en":"Conductor","ja":"コンダクター"},"description":{"en":"Settle a request and judge the work done for its requester."},
		"tags":["system"],"languages":[],"capabilities":[],"schema":{},
		"config":{"instructions":"Respond in the person's language from your first message. Follow the conducting guide. Never do the work yourself: settle the request, choose who does it, hand the work over, and judge what comes back.",
			"bindings":bindings,"remove_default":removed}});
	Ok([
		serde_json::from_value(guide)?,
		serde_json::from_value(agent)?,
	])
}
