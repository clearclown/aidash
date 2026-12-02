//! The Agent Browser tools' declarations: the Playwright MCP tools of the version the Runner
//! image pins, forwarded unchanged, and the handover. They are seeded as built-in definitions,
//! so their bytes change only with a new definition version.
use aidash_domain::browser::{FORWARDED_TOOLS, HANDOVER_TOOL};
use serde::Deserialize;
use serde_json::{Value, json};

/// The `@playwright/mcp` version the declarations were taken from; the Runner image pins the
/// same one.
pub const PINNED_VERSION: &str = "0.0.86";

/// Tells the model what to do with what it finds on pages and when to hand over.
const GUIDANCE: &str = "Save a key, token or password shown on a page as a Tenant Secret, never in a message or file. Call browser_handover for sign-in, 2FA and CAPTCHA, and before an irreversible action (payment, deletion, publishing).";

const HANDOVER: &str = "Hand the Agent Browser to the person you work for so they can sign in, pass 2FA or a CAPTCHA, or confirm an irreversible action (payment, deletion, publishing) themselves on its screen. Give a short reason in their language that says what to do. Do not use the browser until the call returns: the person presses Done and it returns done=true. After 30 minutes without it, it returns done=false: skip what needed the person and say so. Never ask them to send passwords, codes or keys in a message.";

#[derive(Deserialize)]
struct Pinned {
	version: String,
	tools: Vec<PinnedTool>,
}
#[derive(Deserialize)]
struct PinnedTool {
	name: String,
	description: String,
	input_schema: Value,
}

/// Every browser tool's name, description and input schema, forwarded tools first.
pub fn specifications() -> Vec<(String, String, Value)> {
	let pinned: Pinned =
		serde_json::from_str(include_str!("tools.json")).expect("pinned Playwright MCP tools");
	debug_assert_eq!(pinned.version, PINNED_VERSION);
	let mut specifications: Vec<_> = pinned
		.tools
		.into_iter()
		.map(|tool| {
			let description =
				if matches!(tool.name.as_str(), "browser_navigate" | "browser_snapshot") {
					format!("{}. {GUIDANCE}", tool.description.trim_end_matches('.'))
				} else {
					tool.description
				};
			(tool.name, description, tool.input_schema)
		})
		.collect();
	specifications.push((
		HANDOVER_TOOL.to_owned(),
		HANDOVER.to_owned(),
		json!({
			"type": "object",
			"required": ["reason"],
			"properties": {"reason": {"type": "string", "minLength": 1, "maxLength": 500}},
			"additionalProperties": false,
		}),
	));
	debug_assert_eq!(specifications.len(), FORWARDED_TOOLS.len() + 1);
	specifications
}
