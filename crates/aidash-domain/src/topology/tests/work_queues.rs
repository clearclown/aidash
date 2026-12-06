use super::*;
use serde_json::json;

#[test]
fn slim_participants_reject_conductor_overrides_and_drafts() {
	for bad_field in [
		("role", json!("Override role")),
		("tools", json!(["file_read"])),
		("secrets", json!(["API_KEY"])),
		("model", json!("gpt@1.0.0")),
	] {
		let mut doc = one();
		doc["participants"][0][bad_field.0] = bad_field.1;
		assert!(decode(&doc.to_string()).is_err(), "{}", bad_field.0);
	}
	let mut draft_doc = one();
	draft_doc["participants"][0] = json!({
		"id": "a",
		"draft": {"policy": "default", "instructions": "do work"},
		"why": "standard"
	});
	assert!(decode(&draft_doc.to_string()).is_err());
}

#[test]
fn queued_parallel_single_and_subgraph_validate_and_match_schema() {
	let parallel_single = json!({
		"participants": [
			{"id": "ocr", "agent": "ocr@1.0.0", "why": "Per-item document extraction"}
		],
		"shape": {
			"parallel": {
				"queue": "ingest-docs",
				"body": {"one": "ocr", "why": "Single document item"}
			},
			"why": "Process independent documents dynamically"
		},
		"threads": [],
		"entry_points": ["ocr"],
		"exit_points": ["ocr"],
		"why_entry_exit": "standard",
		"load_balancing": [
			{
				"queue": "ingest-docs",
				"source": {"glob": "docs/*.pdf"},
				"why": "Dynamic scaling across all received client files"
			}
		]
	});
	let doc = parse(&parallel_single.to_string(), &STAGE_THREE).unwrap();
	let schema = serde_json::to_value(schemars::schema_for!(Topology)).unwrap();
	assert!(
		jsonschema::validator_for(&schema)
			.unwrap()
			.is_valid(&parallel_single)
	);
	let slots = team::queued_slots(&doc);
	assert_eq!(slots.len(), 1);
	assert_eq!(slots[0].queue, "ingest-docs");
	assert!(slots[0].members.contains("ocr"));
}

#[test]
fn star_spoke_subgraph_with_external_agent_validates_and_restricts_enqueue() {
	let consulting = json!({
		"participants": [
			{"id": "hub", "agent": "engagement-manager@1.0.0", "why": "Issue framing and integration"},
			{"id": "slide_author", "external_agent": "claude-code-slides@1.0.0", "why": "Chapter slide authoring"},
			{"id": "fact_checker", "agent": "fact-checker@1.0.0", "why": "Independent figure verification"}
		],
		"shape": {
			"star": {
				"hub": "hub",
				"spokes": [
					{
						"queue": "slide-sections",
						"body": {
							"chain": ["slide_author", "fact_checker"],
							"why": "Author and verify each chapter as one item"
						}
					}
				]
			},
			"why": "EM dispatches chapter waves and integrates verified outputs"
		},
		"threads": [
			{
				"id": "hub-to-author",
				"participants": ["hub", "slide_author"],
				"writers": ["hub", "slide_author"],
				"ask": [["hub", "slide_author"]],
				"pass": [],
				"why": "standard"
			},
			{
				"id": "author-to-check",
				"participants": ["slide_author", "fact_checker"],
				"writers": ["slide_author", "fact_checker"],
				"ask": [],
				"pass": [["slide_author", "fact_checker"]],
				"why": "standard"
			}
		],
		"entry_points": ["hub"],
		"exit_points": ["hub"],
		"why_entry_exit": "standard",
		"load_balancing": [
			{
				"queue": "slide-sections",
				"scaling": {
					"mode": "dynamic",
					"max_concurrency": 6,
					"why_limit": "Protect concurrent ACP deck rendering quota"
				},
				"why": "Scale chapter production dynamically across waves"
			}
		]
	});
	let doc = parse(&consulting.to_string(), &STAGE_THREE).unwrap();
	// Only upstream hub gets queue_enqueue; queued body members cannot self-enqueue
	assert!(team::can_enqueue(&doc, "hub", "slide-sections"));
	assert!(!team::can_enqueue(&doc, "slide_author", "slide-sections"));
	assert!(!team::can_enqueue(&doc, "fact_checker", "slide-sections"));
	assert!(team::tools(&doc, "hub").contains(&"queue_enqueue"));
	assert!(team::tools(&doc, "hub").contains(&"work_return"));
	assert!(!team::tools(&doc, "slide_author").contains(&"queue_enqueue"));
	assert!(!team::tools(&doc, "slide_author").contains(&"work_return"));
	assert!(!team::tools(&doc, "fact_checker").contains(&"queue_enqueue"));
	assert!(!team::tools(&doc, "fact_checker").contains(&"work_return"));
}

#[test]
fn work_queue_static_validation_catches_missing_orphan_limit_and_boundary_faults() {
	// Missing load_balancing entry
	let missing_lb = json!({
		"participants": [{"id": "a", "agent": "w@1.0.0", "why": "standard"}],
		"shape": {"parallel": {"queue": "docs", "body": {"one": "a", "why": "standard"}}, "why": "standard"},
		"threads": [],
		"entry_points": ["a"],
		"exit_points": ["a"],
		"why_entry_exit": "standard"
	});
	let err = parse(&missing_lb.to_string(), &STAGE_THREE).unwrap_err();
	has(
		&err,
		Rule::WorkQueues,
		"missing_load_balancing",
		"/shape/parallel",
	);

	// Orphan load_balancing entry & max_concurrency without why_limit
	let mut orphan = one();
	orphan["load_balancing"] = json!([
		{
			"queue": "ghost-queue",
			"scaling": {"max_concurrency": 4},
			"why": "orphan"
		}
	]);
	let err = validate(&decode(&orphan.to_string()).unwrap(), &STAGE_THREE);
	has(
		&err,
		Rule::WorkQueues,
		"why_limit_required",
		"/load_balancing/0/scaling/why_limit",
	);
	has(
		&err,
		Rule::WorkQueues,
		"unknown_queue",
		"/load_balancing/0/queue",
	);

	// Nested Work Queue inside another Work Queue
	let nested = json!({
		"participants": [{"id": "a", "agent": "w@1.0.0", "why": "standard"}],
		"shape": {
			"parallel": {
				"queue": "outer",
				"body": {"queue": "inner", "body": {"one": "a", "why": "standard"}, "why": "standard"}
			},
			"why": "standard"
		},
		"threads": [],
		"entry_points": ["a"],
		"exit_points": ["a"],
		"why_entry_exit": "standard",
		"load_balancing": [
			{"queue": "outer", "why": "outer"},
			{"queue": "inner", "why": "inner"}
		]
	});
	let err = parse(&nested.to_string(), &STAGE_THREE).unwrap_err();
	has(
		&err,
		Rule::WorkQueues,
		"nested_work_queue",
		"/shape/parallel",
	);

	// Board crossing a Work Queue boundary violates closed-subgraph rule
	let crossing_board = json!({
		"participants": [
			{"id": "hub", "agent": "em@1.0.0", "why": "standard"},
			{"id": "a", "agent": "w@1.0.0", "why": "standard"},
			{"id": "b", "agent": "w@1.0.0", "why": "standard"}
		],
		"shape": {
			"overlay": [
				{
					"star": {
						"hub": "hub",
						"spokes": [
							{"queue": "q", "body": {"chain": ["a", "b"], "why": "standard"}}
						]
					},
					"why": "standard"
				},
				{
					"board": {"members": ["hub", "a", "b"], "wake": "named", "entry_points": ["hub"], "exit_points": ["hub"]},
					"why": "standard"
				}
			],
			"why": "standard"
		},
		"threads": [
			{"id": "t1", "participants": ["hub", "a"], "writers": ["hub", "a"], "ask": [["hub", "a"]], "pass": [], "why": "standard"},
			{"id": "t2", "participants": ["a", "b"], "writers": ["a", "b"], "ask": [], "pass": [["a", "b"]], "why": "standard"},
			{"id": "t3", "participants": ["hub", "a", "b"], "writers": ["hub", "a", "b"], "ask": [["hub", "a"], ["hub", "b"], ["a", "hub"], ["a", "b"], ["b", "hub"], ["b", "a"]], "pass": [], "wake": "named", "why": "standard"}
		],
		"entry_points": ["hub"],
		"exit_points": ["hub"],
		"why_entry_exit": "standard",
		"load_balancing": [{"queue": "q", "why": "standard"}]
	});
	let err = validate(&decode(&crossing_board.to_string()).unwrap(), &STAGE_THREE);
	has(&err, Rule::WorkQueues, "queue_boundary_board", "/threads/2");
}
