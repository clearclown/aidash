mod nested;
use super::{
	agent, one,
	simulator::{run, simulate},
};
use crate::topology::{
	Rule, STAGE_THREE, Topology, decode, parse, validate,
	validation::{
		Check,
		expansion::{Class, Traffic, expand},
	},
};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn s(key: &str, value: Value) -> Value {
	json!({key:value,"why":"standard"})
}
fn one_at(id: &str) -> Value {
	s("one", json!(id))
}
fn doc(shape: Value, ids: &[&str], entries: &[&str], exits: &[&str]) -> Topology {
	let mut v = one();
	v["shape"] = shape;
	v["participants"] = json!(ids.iter().map(|id| agent(id)).collect::<Vec<_>>());
	v["entry_points"] = json!(entries);
	v["exit_points"] = json!(exits);
	decode(&v.to_string()).unwrap()
}
fn wire(d: &mut Topology) {
	let kinds = d.participants.iter().map(|p| (p.id(), p.kind())).collect();
	let e = expand(
		d,
		&mut Check {
			kinds,
			errors: vec![],
		},
	);
	d.threads = e.threads();
}
fn checked(mut d: Topology) -> Topology {
	wire(&mut d);
	parse(&serde_json::to_string(&d).unwrap(), &STAGE_THREE).unwrap()
}
fn chain(ids: &[&str]) -> Value {
	s("chain", json!(ids))
}
fn star(h: &str, b: &str) -> Value {
	s("star", json!({"hub":h,"spokes":[b]}))
}
fn ring(ids: &[&str], n: u64) -> Value {
	s("ring", json!({"order":ids,"rounds":n}))
}
fn lp(body: Value, n: u64) -> Value {
	s("loop", json!({"body":body,"rounds":n}))
}

#[test]
fn leaf_shapes_and_compositions_expand_the_specified_directions() {
	let a = one_at("a");
	let b = one_at("b");
	let cases = [
		(
			s("tree", json!({"root":"a","children":{"a":["b"],"b":["c"]}})),
			vec!["a", "b", "c"],
			vec!["a"],
			vec!["a"],
			vec![("a", "b"), ("b", "c")],
			vec![],
		),
		(
			ring(&["a", "b"], 2),
			vec!["a", "b"],
			vec!["a"],
			vec!["a"],
			vec![],
			vec![("a", "b"), ("b", "a")],
		),
		(
			s("mesh", json!({"members":["a","b"]})),
			vec!["a", "b"],
			vec!["a"],
			vec!["a"],
			vec![("a", "b"), ("b", "a")],
			vec![],
		),
		(
			s("series", json!([a, b, one_at("c")])),
			vec!["a", "b", "c"],
			vec!["a"],
			vec!["c"],
			vec![],
			vec![("a", "b"), ("b", "c")],
		),
		(
			s("parallel", json!([a, b])),
			vec!["a", "b"],
			vec!["a", "b"],
			vec!["a", "b"],
			vec![],
			vec![],
		),
		(
			lp(chain(&["a", "b"]), 2),
			vec!["a", "b"],
			vec!["a"],
			vec!["b"],
			vec![],
			vec![("a", "b"), ("b", "a")],
		),
		(
			s("overlay", json!([chain(&["a", "b"]), star("a", "b")])),
			vec!["a", "b"],
			vec!["a"],
			vec!["b"],
			vec![("a", "b")],
			vec![("a", "b")],
		),
		(
			s(
				"substitute",
				json!({"in":star("a","b"),"replace":"b","with":chain(&["b","c"])}),
			),
			vec!["a", "b", "c"],
			vec!["a"],
			vec!["a"],
			vec![("a", "b")],
			vec![("b", "c")],
		),
	];
	for (shape, ids, entry, exit, ask, pass) in cases {
		let d = checked(doc(shape, &ids, &entry, &exit));
		let pairs = |asking: bool| {
			d.threads
				.iter()
				.flat_map(move |t| if asking { &t.ask } else { &t.pass })
				.map(|[a, b]| (a.as_str(), b.as_str()))
				.collect::<BTreeSet<_>>()
		};
		assert_eq!(pairs(true), ask.into_iter().collect());
		assert_eq!(pairs(false), pass.into_iter().collect());
		let outcome = simulate(&d);
		assert!(
			outcome.all_returned && outcome.waiting.is_empty(),
			"{outcome:?} on {:?}",
			d.shape
		);
	}
}

#[test]
fn boards_deliver_notes_to_the_named_members_everyone_or_the_moderator() {
	for wake in [json!("named"), json!("all"), json!({"moderator":"b"})] {
		let d = checked(doc(
			s("board", json!({"members":["a","b","c"],"wake":wake})),
			&["a", "b", "c"],
			&["a"],
			&["a"],
		));
		assert_eq!(d.threads.len(), 1);
		assert_eq!(d.threads[0].writers.len(), 3);
		assert_eq!(d.threads[0].ask.len(), 6);
		let result = simulate(&d);
		assert!(result.all_returned && result.waiting.is_empty());
		let expected = if wake == "named" {
			vec![("a", 2), ("b", 2), ("c", 2)]
		} else if wake == "all" {
			vec![("a", 6), ("b", 6), ("c", 6)]
		} else {
			vec![("b", 6)]
		};
		assert_eq!(
			result.notices,
			expected
				.into_iter()
				.map(|(id, n)| (id.to_owned(), n))
				.collect()
		);
	}
}

#[test]
fn rounds_can_end_early_and_never_exceed_the_declaration() {
	for (shape, entries, exits) in [
		(ring(&["a", "b"], 3), vec!["a"], vec!["a"]),
		(lp(chain(&["a", "b"]), 3), vec!["a"], vec!["b"]),
		(ring(&["a"], 3), vec!["a"], vec!["a"]),
	] {
		let ids = if shape["ring"]["order"]
			.as_array()
			.is_some_and(|v| v.len() == 1)
		{
			vec!["a"]
		} else {
			vec!["a", "b"]
		};
		let d = checked(doc(shape, &ids, &entries, &exits));
		for budget in [0, 1, 3, 9] {
			let r = run(&d, budget, 1);
			assert!(r.all_returned && r.waiting.is_empty(), "{r:?}");
			assert_eq!(r.back_uses.values().sum::<u64>(), budget.min(3));
		}
	}
}

#[test]
fn invalid_composition_and_board_boundaries_name_their_source() {
	let parallel = s("parallel", json!([one_at("a"), one_at("b")]));
	for (mut d, rule, code) in [
		(
			doc(
				lp(parallel.clone(), 1),
				&["a", "b"],
				&["a", "b"],
				&["a", "b"],
			),
			Rule::SimplePassing,
			"loop_interface",
		),
		(
			doc(
				s("overlay", json!([parallel, chain(&["a", "b"])])),
				&["a", "b"],
				&["a", "b"],
				&["a", "b"],
			),
			Rule::SimplePassing,
			"overlay_pass",
		),
		(
			doc(
				s("overlay", json!([one_at("a"), one_at("b")])),
				&["a", "b"],
				&["a"],
				&["a"],
			),
			Rule::SimplePassing,
			"overlay_member",
		),
		(
			doc(
				s("parallel", json!([one_at("a"), one_at("a")])),
				&["a"],
				&["a"],
				&["a"],
			),
			Rule::Form,
			"parallel_overlap",
		),
		(
			doc(
				s(
					"substitute",
					json!({"in":ring(&["a","b"],1),"replace":"a","with":s("parallel",json!([one_at("a"),one_at("c")]))}),
				),
				&["a", "b", "c"],
				&["a", "c"],
				&["a", "c"],
			),
			Rule::SimplePassing,
			"back_pair_count",
		),
		(
			doc(
				s(
					"board",
					json!({"members":["a","b","c","d","e","f","g","h","i"],"wake":"all"}),
				),
				&["a", "b", "c", "d", "e", "f", "g", "h", "i"],
				&["a"],
				&["a"],
			),
			Rule::Boards,
			"wake_all_limit",
		),
	] {
		wire(&mut d);
		let e = validate(&d, &STAGE_THREE);
		assert!(e.iter().any(|v| v.code == code && v.rule == rule), "{e:?}");
	}
}

#[test]
fn multiple_entries_wake_the_critic_once_after_every_piece_arrives() {
	let parts = s(
		"parallel",
		json!([one_at("a"), chain(&["b", "c"]), one_at("d")]),
	);
	let d = checked(doc(
		s("series", json!([parts, one_at("j")])),
		&["a", "b", "c", "d", "j"],
		&["a", "b", "d"],
		&["j"],
	));
	let r = simulate(&d);
	assert_eq!(r.wakes["j"], 1);
	assert!(r.all_returned && r.waiting.is_empty());
}

#[test]
fn substituted_edges_keep_the_original_region_and_the_rewrite_path() {
	let d = checked(doc(
		s(
			"substitute",
			json!({"in":ring(&["a","b"],2),"replace":"a","with":chain(&["a","c"])}),
		),
		&["a", "b", "c"],
		&["a"],
		&["c"],
	));
	let e = expand(
		&d,
		&mut Check {
			kinds: BTreeMap::new(),
			errors: vec![],
		},
	);
	let back = e
		.edges()
		.find(|e| matches!(e.class, Class::Back(2)))
		.unwrap();
	assert_eq!(
		(back.traffic, back.pair, back.source.as_ref()),
		(Traffic::Pass, ["b", "a"], "/shape/substitute/in/ring")
	);
	assert_eq!(back.via[0].as_ref(), "/shape/substitute");
	assert!(simulate(&d).all_returned);
}

#[test]
fn known_gap_claim_one_overlay_can_create_an_ordinary_ask_cycle() {
	let d1 = checked(doc(star("a", "b"), &["a", "b"], &["a"], &["a"]));
	let d2 = checked(doc(star("b", "a"), &["a", "b"], &["b"], &["b"]));
	let mut d = doc(
		s("overlay", json!([d1.shape, d2.shape])),
		&["a", "b"],
		&["a"],
		&["a"],
	);
	wire(&mut d);
	let errors = validate(&d, &STAGE_THREE);
	assert_eq!(errors.len(), 1);
	assert_eq!(errors[0].rule, Rule::Cycles);
}

#[test]
fn known_gap_claim_two_a_terminal_fork_returns_before_any_participant_join() {
	let ends = s("parallel", json!([one_at("b"), one_at("c")]));
	let d = checked(doc(
		s("series", json!([one_at("a"), ends])),
		&["a", "b", "c"],
		&["a"],
		&["b", "c"],
	));
	let r = simulate(&d);
	assert!(r.all_returned && r.waiting.is_empty());
	assert_eq!(r.unjoined_forks, 1);
}

#[test]
fn known_gap_claim_one_a_fully_replaced_slot_must_be_declared_but_cannot_be_reached() {
	let mut d = doc(
		s(
			"substitute",
			json!({"in":one_at("a"),"replace":"a","with":one_at("b")}),
		),
		&["a", "b"],
		&["b"],
		&["b"],
	);
	wire(&mut d);
	assert!(
		validate(&d, &STAGE_THREE)
			.iter()
			.any(|e| e.rule == Rule::Reachability)
	);
	d.participants.remove(0);
	assert!(
		validate(&d, &STAGE_THREE)
			.iter()
			.any(|e| e.code == "unknown_participant")
	);
}

#[test]
fn the_participant_join_receives_every_copy_of_a_split() {
	let lanes = s("parallel", json!([chain(&["b", "d"]), one_at("c")]));
	let d = checked(doc(
		s("series", json!([one_at("a"), lanes, one_at("j")])),
		&["a", "b", "c", "d", "j"],
		&["a"],
		&["j"],
	));
	let r = simulate(&d);
	assert!(r.all_returned && r.waiting.is_empty());
	assert_eq!((r.wakes["j"], r.unjoined_forks), (1, 0));
}

#[test]
fn an_ordinary_edge_survives_a_peer_exemption_with_the_same_endpoints() {
	let base = s(
		"overlay",
		json!([star("a", "b"), s("mesh", json!({"members":["a","b"]}))]),
	);
	let good = checked(doc(base.clone(), &["a", "b"], &["a"], &["a"]));
	assert!(simulate(&good).all_returned);
	let mut d = doc(
		s("overlay", json!([base, star("b", "a")])),
		&["a", "b"],
		&["a"],
		&["a"],
	);
	wire(&mut d);
	assert!(
		validate(&d, &STAGE_THREE)
			.iter()
			.any(|v| v.rule == Rule::Cycles)
	);
}

#[test]
fn people_receive_notes_and_nodes_stay_in_two_party_threads() {
	let mut d = doc(
		s("tree", json!({"root":"a","children":{"a":["b","c"]}})),
		&["a", "b", "c"],
		&["a"],
		&["a"],
	);
	d.participants[1] = serde_json::from_value(
		json!({"id":"b","person":"requester","role":"approve","why":"standard"}),
	)
	.unwrap();
	d.participants[2] =
		serde_json::from_value(json!({"id":"c","node":"remote","role":"answer","why":"standard"}))
			.unwrap();
	let d = checked(d);
	assert!(
		d.threads
			.iter()
			.filter(|t| t.participants.iter().any(|id| id == "b"))
			.all(|t| t.ask.is_empty() && t.pass.is_empty())
	);
	let mut board = d.clone();
	board.shape = serde_json::from_value(s(
		"board",
		json!({"members":["a","b","c"],"wake":{"moderator":"outside"}}),
	))
	.unwrap();
	wire(&mut board);
	let e = validate(&board, &STAGE_THREE);
	assert!(e.iter().any(|v| v.code == "node_thread"));
	assert!(e.iter().any(|v| v.code == "board_moderator"));
}

#[test]
fn known_gap_claim_two_asked_work_can_start_a_fresh_round_budget() {
	let mut d = doc(
		s("overlay", json!([ring(&["a", "b"], 1), star("a", "b")])),
		&["a", "b"],
		&["a"],
		&["a"],
	);
	wire(&mut d);
	assert!(validate(&d, &STAGE_THREE).is_empty());
	let r = run(&d, 1, 1);
	assert!(!r.all_returned);
	assert!(r.recursive_asks.contains(&("a".to_owned(), "b".to_owned())));
}

#[test]
fn a_hidden_interface_in_series_retains_its_local_entry_and_exit() {
	let middle = s(
		"mesh",
		json!({"members":["b","c"],"entry_points":["b"],"exit_points":["b"]}),
	);
	let d = checked(doc(
		s("series", json!([one_at("a"), middle, one_at("d")])),
		&["a", "b", "c", "d"],
		&["a"],
		&["d"],
	));
	let passes: BTreeSet<_> = d
		.threads
		.iter()
		.flat_map(|t| t.pass.iter())
		.map(|[a, b]| (a.as_str(), b.as_str()))
		.collect();
	assert_eq!(passes, [("a", "b"), ("b", "d")].into());
}

#[test]
fn explicitly_declared_mesh_entry_must_be_a_local_exit() {
	let mut d = doc(
		s(
			"mesh",
			json!({"members":["a","b"],"entry_points":["a"],"exit_points":["b"]}),
		),
		&["a", "b"],
		&["a"],
		&["b"],
	);
	wire(&mut d);
	assert!(
		validate(&d, &STAGE_THREE)
			.iter()
			.any(|v| v.code == "local_entry_without_exit")
	);
}

#[test]
fn parse_reports_the_first_failing_stage_when_expansion_finds_errors_for_several_stages() {
	let d = doc(
		s(
			"loop",
			json!({"body":s("parallel",json!([one_at("a"),one_at("a")])),"rounds":1}),
		),
		&["a"],
		&[],
		&[],
	);
	let all = validate(&d, &STAGE_THREE);
	for rule in [
		Rule::Form,
		Rule::Expansion,
		Rule::SimplePassing,
		Rule::EntryExit,
	] {
		assert!(all.iter().any(|v| v.rule == rule));
	}
	let first = parse(&serde_json::to_string(&d).unwrap(), &STAGE_THREE).unwrap_err();
	assert_eq!(first.len(), 1);
	assert_eq!(first[0].code, "parallel_overlap");
}

#[test]
fn known_gap_claim_two_a_loop_continuation_can_return_its_copies_separately() {
	// Shrunk by the nested generator. Replacing the first stage makes the
	// loop exit both pass back and pass to c on each enabled traversal.
	let shape = s(
		"substitute",
		json!({
			"in":s("series",json!([one_at("a"),one_at("c")])),
			"replace":"a","with":lp(chain(&["a","b"]),2)
		}),
	);
	let d = checked(doc(shape, &["a", "b", "c"], &["a"], &["c"]));
	let r = run(&d, 2, 1);
	assert!(r.all_returned && r.waiting.is_empty());
	assert_eq!(r.unjoined_forks, 2);
}

#[test]
fn known_gap_claim_two_a_loop_can_repeat_an_outstanding_ask() {
	// Shrunk by the nested generator. Asked work passes from b back to
	// a, which starts another ask while the original invocation waits.
	let shape = lp(s("overlay", json!([chain(&["a", "b"]), star("a", "b")])), 2);
	let d = checked(doc(shape, &["a", "b"], &["a"], &["b"]));
	let early = run(&d, 0, 1);
	assert!(early.all_returned && early.waiting.is_empty());
	let r = run(&d, 2, 1);
	assert!(!r.all_returned && r.waiting.contains("a"));
	assert!(r.recursive_asks.contains(&("a".to_owned(), "b".to_owned())));
}
