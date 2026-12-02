use super::{shapes::flow, simulator::simulate};
use crate::topology::{
	Operator, Rule, STAGE_TWO, Support, Topology, parse, relations, validate, validation::Check,
};
use proptest::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const HOST: Support = Support {
	operators: &[
		Operator::One,
		Operator::Star,
		Operator::Chain,
		Operator::Parallel,
		Operator::Series,
		Operator::Overlay,
	],
	..STAGE_TWO
};

fn op(key: &str, value: Value) -> Value {
	json!({key:value,"why":"standard"})
}
fn leaf(id: &str) -> Value {
	op("one", json!(id))
}
fn star(a: &str, b: &str) -> Value {
	op("star", json!({"hub":a,"spokes":[b]}))
}

// Each solver gets its own helper. The overlay optionally asks a second
// solver (a carrier) or that solver's helper (who can answer immediately).
fn team(solvers: usize, target: Option<(&str, usize)>) -> Topology {
	let names: Vec<_> = (0..solvers)
		.flat_map(|i| [format!("s{i}"), format!("h{i}")])
		.collect();
	let mut participants: Vec<_> = names.iter().map(String::as_str).collect();
	participants.push("critic");
	let entries: Vec<_> = names.iter().step_by(2).map(String::as_str).collect();
	let pass: Vec<_> = entries.iter().map(|&s| (s, "critic")).collect();
	let mut asks: Vec<_> = names
		.chunks_exact(2)
		.map(|p| (p[0].as_str(), p[1].as_str()))
		.collect();
	let parts: Vec<_> = asks.iter().map(|&(a, b)| star(a, b)).collect();
	let mut shape = op(
		"series",
		json!([op("parallel", json!(parts)), leaf("critic")]),
	);
	if let Some((kind, i)) = target {
		let y = &names[2 * i + usize::from(kind == "helper")];
		shape = op("overlay", json!([shape, star("s0", y)]));
		asks.push(("s0", y));
	}
	let mut doc = flow(&participants, &entries, &["critic"], &asks, &pass);
	doc.shape = serde_json::from_value(shape).unwrap();
	doc
}

#[test]
fn join_refusal_and_both_repairs_match_live_pieces() {
	let stall = team(2, Some(("solver", 1)));
	let errors = parse(&serde_json::to_string(&stall).unwrap(), &HOST).unwrap_err();
	// Without the new clause the unmodified document passes every other check.
	assert_eq!(errors.len(), 1);
	assert_eq!(
		(errors[0].rule, errors[0].code),
		(Rule::Carriers, "ask_join_stall")
	);
	for name in ["s0", "s1", "critic"] {
		assert!(errors[0].message.contains(name));
	}
	let outcome = simulate(&stall);
	assert!(!outcome.all_returned && outcome.waiting.contains("critic"));
	for repaired in [team(2, None), team(2, Some(("helper", 1)))] {
		assert!(validate(&repaired, &HOST).is_empty());
		let outcome = simulate(&repaired);
		assert!(outcome.all_returned && outcome.waiting.is_empty());
		assert_eq!(outcome.wakes["critic"], 1);
	}
}

fn check_flow(doc: &Topology) -> bool {
	let mut check = Check {
		kinds: BTreeMap::new(),
		errors: vec![],
	};
	let pass = doc
		.threads
		.iter()
		.flat_map(|t| &t.pass)
		.map(|[a, b]| [a.as_str(), b.as_str()]);
	let asks = doc
		.threads
		.iter()
		.flat_map(|t| &t.ask)
		.map(|[a, b]| ([a.as_str(), b.as_str()], "/shape"));
	relations::ask_joins(doc, pass, asks, &mut check);
	check.errors.is_empty()
}

#[test]
fn indirect_join_waits_and_crossed_joins_escape_the_direct_pair_clause() {
	for doc in [
		flow(
			&["x", "p", "y", "j"],
			&["x", "p"],
			&["j"],
			&[("x", "y"), ("y", "j")],
			&[("x", "j"), ("p", "j")],
		),
		flow(
			&["a", "x", "y", "j", "k"],
			&["a", "x", "y"],
			&["j", "k"],
			&[("x", "k"), ("y", "j")],
			&[("a", "j"), ("a", "k"), ("x", "j"), ("y", "k")],
		),
	] {
		assert!(!check_flow(&doc));
		let r = simulate(&doc);
		assert!(!r.all_returned && !r.waiting.is_empty());
	}
}

proptest! {
	#[test]
	fn generated_compositions_agree_with_the_simulator(n in 2usize..12,case in 0..3usize,offset in any::<usize>()){
		let index=1+offset%(n-1);
		let target=match case {0=>None,1=>Some(("helper",index)),_=>Some(("solver",index))};
		let doc=team(n,target);
		let errors=validate(&doc,&HOST);
		let r=simulate(&doc);
		prop_assert_eq!(errors.is_empty(),r.all_returned && r.waiting.is_empty());
		prop_assert_eq!(errors.is_empty(),case!=2);
		prop_assert!(errors.iter().all(|e|e.code=="ask_join_stall"));
	}
}

#[test]
fn every_four_vertex_forward_wiring_agrees_in_both_directions() {
	let ids = ["a", "b", "c", "d"];
	let edges: Vec<_> = (0..4)
		.flat_map(|a| (a + 1..4).map(move |b| (ids[a], ids[b])))
		.collect();
	for p in 0..64 {
		let pass: Vec<_> = edges
			.iter()
			.enumerate()
			.filter_map(|(i, &edge)| (p & (1 << i) != 0).then_some(edge))
			.collect();
		if !ids
			.iter()
			.any(|v| pass.iter().filter(|(_, b)| b == v).count() >= 2)
		{
			continue;
		}
		for a in 0..64 {
			let asks: Vec<_> = edges
				.iter()
				.enumerate()
				.filter_map(|(i, &edge)| (a & (1 << i) != 0).then_some(edge))
				.collect();
			let entries: Vec<_> = ids
				.iter()
				.copied()
				.filter(|v| !pass.iter().chain(&asks).any(|(_, b)| b == v))
				.collect();
			let exits: Vec<_> = ids
				.iter()
				.copied()
				.filter(|v| !pass.iter().any(|(a, _)| a == v))
				.collect();
			let doc = flow(&ids, &entries, &exits, &asks, &pass);
			let result = simulate(&doc);
			assert_eq!(
				check_flow(&doc),
				result.all_returned && result.waiting.is_empty(),
				"ask {asks:?}, pass {pass:?}"
			);
		}
	}
}
