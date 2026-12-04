//! Release-pinned Conductor and the Skill it reads on its first turn.
use aidash_domain::registry::{
	Entry,
	bindings::{DEFAULT_TOOLS, QualifiedRef},
};
pub use aidash_domain::tool::conductor::{ID, VERSION};
use serde_json::json;
pub const GUIDE: &str = "aidash.conducting-guide";

pub fn definitions(node: &str) -> crate::Result<[Entry; 2]> {
	definitions_for_version(node, VERSION)
}

pub(super) fn definitions_for_version(node: &str, version: &str) -> crate::Result<[Entry; 2]> {
	let guide_text = include_str!("conducting-guide.md");
	let instructions = if matches!(
		version,
		VERSION | aidash_domain::tool::conductor::PLANNING_VERSION
	) {
		let (intro, choices) = guide_text
			.split_once("## Choose the structure\n")
			.expect("the Conducting guide has a selection section");
		let (_, remainder) = choices
			.split_once("## Write the Topology document\n")
			.expect("the Conducting guide has a Topology format section");
		let plan = include_str!("conducting-plan.txt");
		if version == VERSION {
			let (format_intro, format_rest) = remainder
				.split_once("## People, draft Agents and other Nodes")
				.expect("the Conducting guide explains addressed questions");
			format!(
				"{intro}{plan}\n{}\n## Write the Topology document\n{format_intro}{}\n## People, draft Agents and other Nodes{format_rest}",
				include_str!("conducting-handoffs.md"),
				include_str!("conducting-thread-example.md"),
			)
		} else {
			format!("{intro}{plan}\n## Write the Topology document\n{remainder}")
		}
	} else {
		guide_text.to_owned()
	};
	let guide = json!({"id":GUIDE,"kind":"skill","version":version,
		"name":{"en":"Conducting guide"},"description":{"en":"Settle a request, choose its team and judge the result."},
		"tags":["system"],"languages":[],"capabilities":[],"schema":{},
		"config":{"instructions":instructions}});
	let mut bindings = vec![
		json!({"kind":"skill","target":{"registry_deployment":node,"id":GUIDE,"version":version}}),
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
	let agent = json!({"id":ID,"kind":"agent","version":version,
		"name":{"en":"Conductor","ja":"コンダクター"},"description":{"en":"Settle a request and judge the work done for its requester."},
		"tags":["system"],"languages":[],"capabilities":[],"schema":{},
		"config":{"instructions":"Respond in the person's language from your first message. Follow the conducting guide. Never do the work yourself: settle the request, choose who does it, hand the work over, and judge what comes back.",
			"bindings":bindings,"remove_default":removed}});
	Ok([
		serde_json::from_value(guide)?,
		serde_json::from_value(agent)?,
	])
}

#[cfg(test)]
mod tests {
	use super::*;
	use aidash_domain::tool::conductor::PREVIOUS_VERSION;

	#[test]
	fn the_conducting_guide_thread_example_validates() {
		let example = include_str!("conducting-thread-example.md")
			.split_once("```json\n")
			.unwrap()
			.1
			.split_once("\n```")
			.unwrap()
			.0;
		let doc = aidash_domain::topology::parse(example, &aidash_domain::topology::STAGE_TWO)
			.expect("the documented chain must match its expanded threads");
		assert_eq!(doc.threads[0].id, "draft-review");
	}

	#[test]
	fn revised_conductor_replaces_selection_section_and_pins_the_matching_guide() {
		let node = "aidash://test";
		let [previous, previous_agent] = definitions_for_version(node, PREVIOUS_VERSION).unwrap();
		let [revised, revised_agent] = definitions(node).unwrap();
		assert_eq!(
			previous.config["instructions"],
			include_str!("conducting-guide.md")
		);
		let text = revised.config["instructions"].as_str().unwrap();
		assert!(text.contains(include_str!("conducting-plan.txt")));
		assert!(!text.contains("Start from one Agent"));
		assert!(text.contains("## Write the Topology document"));
		for (guide, agent) in [(previous, previous_agent), (revised, revised_agent)] {
			assert_eq!(
				agent.config["bindings"][0]["target"]["version"],
				guide.version
			);
			assert!(super::super::is_builtin(&guide));
			assert!(super::super::is_builtin(&agent));
		}
	}
}
