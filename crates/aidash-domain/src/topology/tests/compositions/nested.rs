//! Generate the expression independently of the expander. Materialize its
//! Threads for the composition conjectures; the fixed examples check the
//! expander against hand-written expectations.
use super::*;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use std::cell::RefCell;

#[derive(Clone, Debug)]
enum Plan {
	Leaf(u8),
	Series(Box<Plan>, Box<Plan>),
	Parallel(Box<Plan>, Box<Plan>),
	Substitute(Box<Plan>, Box<Plan>, bool),
	Loop(Box<Plan>),
	Overlay(Box<Plan>, u8),
}

fn plans() -> impl Strategy<Value = Plan> {
	(0u8..7)
		.prop_map(Plan::Leaf)
		.prop_recursive(4, 32, 2, |inner| {
			let pair = (inner.clone(), inner.clone()).prop_map(|(a, b)| (Box::new(a), Box::new(b)));
			prop_oneof![
				pair.clone().prop_map(|(a, b)| Plan::Series(a, b)),
				pair.clone().prop_map(|(a, b)| Plan::Parallel(a, b)),
				(pair, any::<bool>()).prop_map(|((a, b), keep)| Plan::Substitute(a, b, keep)),
				inner.clone().prop_map(|p| Plan::Loop(Box::new(p))),
				(inner, 0u8..4).prop_map(|(p, layer)| Plan::Overlay(Box::new(p), layer))
			]
		})
}
struct Part {
	shape: Value,
	ids: BTreeSet<String>,
	valid: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
	Closure,
	Completion,
	Copies,
}
#[derive(Default, Debug)]
struct Audit {
	seek: Option<Claim>,
	disagreements: BTreeSet<(String, String)>,
	depth: usize,
	kinds: BTreeSet<String>,
	composed: BTreeMap<String, usize>,
	rejected: BTreeMap<(String, String), usize>,
	accepted: usize,
	terminal_fork: usize,
	recursive: usize,
	stalled: usize,
	clause_refused_but_finished: usize,
	clause_refused_and_stalled: usize,
}
impl Audit {
	fn build(
		&mut self,
		p: &Plan,
		id: String,
		next: &mut usize,
		depth: usize,
	) -> Result<Part, TestCaseError> {
		self.depth = self.depth.max(depth);
		fn fresh(next: &mut usize) -> String {
			*next += 1;
			format!("p{next}")
		}
		let (shape, ids, eligible): (Value, BTreeSet<String>, bool) = match p {
			Plan::Leaf(k) => {
				let b = fresh(next);
				let c = fresh(next);
				let (shape, ids) = match k {
					0 => (one_at(&id), vec![&id]),
					1 => (chain(&[&id, &b]), vec![&id, &b]),
					2 => (star(&id, &b), vec![&id, &b]),
					3 => (
						s("tree", json!({"root":id,"children":{&id:[b],&b:[c]}})),
						vec![&id, &b, &c],
					),
					4 => (ring(&[&id, &b], 2), vec![&id, &b]),
					5 => (
						s(
							"mesh",
							json!({"members":[id,b],"entry_points":[id],"exit_points":[id]}),
						),
						vec![&id, &b],
					),
					_ => (
						s(
							"board",
							json!({"members":[id,b,c],"entry_points":[id],"exit_points":[id],"wake":"named"}),
						),
						vec![&id, &b, &c],
					),
				};
				(shape, ids.into_iter().cloned().collect(), true)
			}
			Plan::Series(left, right)
			| Plan::Parallel(left, right)
			| Plan::Substitute(left, right, _) => {
				let l = self.build(left, id.clone(), next, depth + 1)?;
				let slot = l.ids.iter().nth(*next % l.ids.len()).unwrap().clone();
				let r_id = if matches!(p, Plan::Substitute(_, _, true)) {
					slot.clone()
				} else {
					fresh(next)
				};
				let r = self.build(right, r_id, next, depth + 1)?;
				let shape = match p {
					Plan::Series(..) => s("series", json!([l.shape, r.shape])),
					Plan::Parallel(..) => s("parallel", json!([l.shape, r.shape])),
					_ => s(
						"substitute",
						json!({"in":l.shape,"replace":slot,"with":r.shape}),
					),
				};
				(
					shape,
					l.ids.union(&r.ids).cloned().collect(),
					l.valid && r.valid,
				)
			}
			Plan::Loop(body) => {
				let b = self.build(body, id, next, depth + 1)?;
				(lp(b.shape, 2), b.ids, b.valid)
			}
			Plan::Overlay(body, layer_kind) => {
				let b = self.build(body, id.clone(), next, depth + 1)?;
				let a = b.ids.first().unwrap();
				let z = b.ids.last().unwrap();
				let layer = match layer_kind {
					_ if a == z => one_at(a),
					0 => star(a, z),
					1 => star(z, a),
					3 if b.ids.len() >= 3 => {
						let middle = b.ids.iter().nth(1).unwrap();
						s(
							"board",
							json!({"members":[a,middle,z],"entry_points":[a],"exit_points":[a],"wake":"named"}),
						)
					}
					_ => s(
						"mesh",
						json!({"members":[a,z],"entry_points":[a],"exit_points":[a]}),
					),
				};
				(s("overlay", json!([b.shape, layer])), b.ids, b.valid)
			}
		};
		let key = shape
			.as_object()
			.unwrap()
			.keys()
			.find(|k| *k != "why")
			.unwrap()
			.clone();
		self.kinds.insert(key.clone());
		let ids_ref: Vec<_> = ids.iter().map(String::as_str).collect();
		let mut d = doc(shape.clone(), &ids_ref, &[], &[]);
		let e = expand(
			&d,
			&mut Check {
				kinds: BTreeMap::new(),
				errors: vec![],
			},
		);
		let entries = e.entries.iter().map(|id| id.to_string()).collect();
		let exits = e.exits.iter().map(|id| id.to_string()).collect();
		d.threads = e.threads();
		d.entry_points = entries;
		d.exit_points = exits;
		let errors = validate(&d, &STAGE_THREE);
		let valid = errors.is_empty();
		if eligible {
			*self.composed.entry(key.clone()).or_default() += 1;
			for code in errors.iter().map(|e| e.code).collect::<BTreeSet<_>>() {
				*self
					.rejected
					.entry((key.clone(), code.to_owned()))
					.or_default() += 1;
			}
			if self.seek == Some(Claim::Closure) {
				prop_assert!(
					errors
						.iter()
						.all(|v| v.rule == Rule::SimplePassing || v.code == "ask_join_stall"),
					"composition of valid inputs: {shape}, failures: {errors:?}"
				);
			}
		}
		if !valid && errors.iter().all(|e| e.code == "ask_join_stall") {
			for round_limit in [0, 2] {
				let r = run(&d, round_limit, 1);
				if r.all_returned && r.waiting.is_empty() {
					self.clause_refused_but_finished += 1;
					self.disagreements.insert((
						format!("refused_complete_rounds_{round_limit}"),
						shape.to_string(),
					));
				} else {
					self.clause_refused_and_stalled += 1;
				}
			}
		}
		if valid {
			self.accepted += 1;
			for round_limit in [0, 2] {
				let r = run(&d, round_limit, 1);
				if self.seek == Some(Claim::Completion) {
					prop_assert!(
						r.all_returned && r.waiting.is_empty(),
						"accepted {shape}, rounds {round_limit}, outcome {r:?}"
					);
				}
				if self.seek == Some(Claim::Copies) {
					prop_assert_eq!(
						r.unjoined_forks,
						0,
						"accepted {}, rounds {}",
						shape,
						round_limit
					);
				}
				if r.unjoined_forks > 0 {
					self.terminal_fork += 1;
				}
				if !r.all_returned || !r.waiting.is_empty() {
					self.disagreements.insert((
						format!("accepted_stalled_rounds_{round_limit}"),
						shape.to_string(),
					));
					if !r.recursive_asks.is_empty() {
						self.recursive += 1;
					} else {
						self.stalled += 1;
					}
				}
				// Every unreturned hand-over must have an observable holder.
				prop_assert!(r.all_returned || !r.waiting.is_empty(), "{d:?} {r:?}");
			}
		}
		Ok(Part { shape, ids, valid })
	}
}

#[test]
fn audit_both_composition_conjectures_on_reproducible_nested_inputs() {
	let report = RefCell::new(Audit::default());
	let mut runner = TestRunner::new_with_rng(
		Config {
			cases: 512,
			failure_persistence: None,
			..Config::default()
		},
		TestRng::deterministic_rng(RngAlgorithm::ChaCha),
	);
	runner
		.run(&plans(), |plan| {
			report
				.borrow_mut()
				.build(&plan, "root".to_owned(), &mut 0, 1)?;
			Ok(())
		})
		.unwrap();
	let mut audit = report.into_inner();
	for (class, wiring) in std::mem::take(&mut audit.disagreements) {
		eprintln!(
			"TOPOLOGY_DISAGREEMENT {}",
			json!({"outcome":class,"shape":serde_json::from_str::<Value>(&wiring).unwrap()})
		);
	}
	eprintln!("Nested composition audit {audit:?}");
	assert!(audit.depth >= 4 && audit.kinds.len() == 12 && audit.accepted > 512);
	assert!(audit.terminal_fork > 0);
}

#[test]
fn shrink_counterexamples_to_the_unrestricted_conjectures() {
	use proptest::test_runner::TestError;
	for claim in [Claim::Closure, Claim::Copies, Claim::Completion] {
		let mut runner = TestRunner::new_with_rng(
			Config {
				cases: 1024,
				failure_persistence: None,
				..Config::default()
			},
			TestRng::deterministic_rng(RngAlgorithm::ChaCha),
		);
		let result = runner.run(&plans(), |plan| {
			Audit {
				seek: Some(claim),
				..Audit::default()
			}
			.build(&plan, "root".into(), &mut 0, 1)?;
			Ok(())
		});
		match result {
			Err(TestError::Fail(reason, smallest)) => {
				eprintln!("Shrunk {claim:?}: {smallest:?} -> {reason}")
			}
			other => panic!("Expected a concrete counterexample for {claim:?}, got {other:?}"),
		}
	}
}
