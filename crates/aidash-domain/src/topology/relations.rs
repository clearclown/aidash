//! Checks on the written relations. A board or notes Thread uses one
//! intermediate vertex so a large Thread never builds a quadratic edge list.
use super::{
	document::*,
	validation::{Check, Rule},
};
use std::collections::{BTreeMap, BTreeSet};

type Graph = Vec<Vec<usize>>;

fn reached(graph: &Graph, starts: impl IntoIterator<Item = usize>) -> Vec<bool> {
	let mut seen = vec![false; graph.len()];
	let mut stack: Vec<_> = starts.into_iter().collect();
	while let Some(v) = stack.pop() {
		if !seen[v] {
			seen[v] = true;
			stack.extend(&graph[v]);
		}
	}
	seen
}

fn reverse(graph: &Graph) -> Graph {
	let mut reverse = vec![vec![]; graph.len()];
	for (a, edges) in graph.iter().enumerate() {
		for &b in edges {
			reverse[b].push(a);
		}
	}
	reverse
}

// Iterative Kosaraju: report every cyclic component, and do not blame the
// acyclic Participants downstream of it. A long chain uses no call stack.
fn cycles(graph: &Graph, doc: &Topology, c: &mut Check<'_>) {
	let mut seen = vec![false; graph.len()];
	let mut order = Vec::new();
	for root in 0..graph.len() {
		let mut stack = vec![(root, false)];
		while let Some((v, done)) = stack.pop() {
			if done {
				order.push(v);
			} else if !seen[v] {
				seen[v] = true;
				stack.push((v, true));
				stack.extend(graph[v].iter().map(|&n| (n, false)));
			}
		}
	}
	let back = reverse(graph);
	seen.fill(false);
	for root in order.into_iter().rev() {
		if seen[root] {
			continue;
		}
		let mut stack = vec![root];
		let mut group = Vec::new();
		while let Some(v) = stack.pop() {
			if !seen[v] {
				seen[v] = true;
				group.push(v);
				stack.extend(&back[v]);
			}
		}
		if group.len() > 1 || graph[root].contains(&root) {
			let names: Vec<_> = group.iter().map(|&i| doc.participants[i].id()).collect();
			c.error(
				Rule::Cycles,
				"undeclared_cycle",
				format!("/participants/{root}"),
				format!(
					"Work can cycle among {names:?}. Remove the cyclic ask or pass pairs or declare their shape."
				),
			);
		}
	}
}

fn needs_cycle_expansion(s: &Shape) -> bool {
	match s {
		Shape::Ring { .. } | Shape::Loop { .. } | Shape::Mesh { .. } | Shape::Board { .. } => true,
		Shape::Parallel { parallel: p, .. } | Shape::Series { series: p, .. } => {
			p.iter().any(needs_cycle_expansion)
		}
		Shape::Overlay { overlay: p, .. } => p.iter().any(|x| needs_cycle_expansion(x)),
		Shape::Substitute { substitute: s, .. } => {
			needs_cycle_expansion(&s.r#in) || needs_cycle_expansion(&s.with)
		}
		_ => false,
	}
}

pub(super) fn check(doc: &Topology, c: &mut Check<'_>) {
	let n = doc.participants.len();
	let ids: BTreeMap<_, _> = doc
		.participants
		.iter()
		.enumerate()
		.map(|(i, p)| (p.id(), i))
		.collect();
	let lookup = |s: &String| ids.get(s.as_str()).copied();
	let exits: BTreeSet<_> = doc.exit_points.iter().filter_map(lookup).collect();
	let entries: Vec<_> = doc.entry_points.iter().filter_map(lookup).collect();
	let mut pass = vec![vec![]; n];
	let mut work = vec![vec![]; n];
	let mut notes = vec![vec![]; n + doc.threads.len()];
	let mut board_edges = Vec::new();
	for (i, t) in doc.threads.iter().enumerate() {
		let path = format!("/threads/{i}");
		let members: BTreeSet<_> = t.participants.iter().collect();
		let writers: BTreeSet<_> = t.writers.iter().collect();
		let board = members.len() >= 3 || t.wake.is_some();
		if board {
			if members.len() < 3 {
				c.error(
					Rule::Boards,
					"board_size",
					format!("{path}/participants"),
					"Give a board at least three distinct Participants, or omit wake on a two-party Thread.",
				);
			}
			if writers.is_empty() {
				c.error(
					Rule::Boards,
					"board_writers",
					format!("{path}/writers"),
					"Name at least one board Participant who may write.",
				);
			}
			match &t.wake {
				None => c.error(
					Rule::Boards,
					"board_wake",
					format!("{path}/wake"),
					"Choose named, all, or a moderator for the board's wake mode.",
				),
				Some(Wake::All) if members.len() > 8 => c.error(
					Rule::Boards,
					"wake_all_limit",
					format!("{path}/wake"),
					"Use named or a moderator when a board has more than eight Participants.",
				),
				Some(Wake::Moderator(id)) if !members.contains(id) || !writers.contains(id) => c
					.error(
						Rule::Boards,
						"board_moderator",
						format!("{path}/wake/moderator"),
						"Choose a board Participant listed among its writers.",
					),
				_ => {}
			}
		}
		for (j, p) in t.participants.iter().enumerate() {
			if members.len() != 2 && c.kinds.get(p.as_str()) == Some(&ParticipantKind::Node) {
				c.error(
					Rule::PeopleAndNodes,
					"node_thread",
					format!("{path}/participants/{j}"),
					"Place another Node in a two-party Thread.",
				);
			}
			if let Some(v) = lookup(p) {
				notes[n + i].push(v);
				if board {
					board_edges.push((n + i, v));
				}
			}
		}
		for p in &writers {
			if members.contains(p)
				&& let Some(v) = lookup(p)
			{
				notes[v].push(n + i);
				if board {
					board_edges.push((v, n + i));
				}
			}
		}
		for (key, pairs) in [("ask", &t.ask), ("pass", &t.pass)] {
			for (j, [from, to]) in pairs.iter().enumerate() {
				let p = format!("{path}/{key}/{j}");
				if c.kinds.get(from.as_str()) == Some(&ParticipantKind::Node) {
					c.error(
						Rule::PeopleAndNodes,
						"node_giver",
						format!("{p}/0"),
						"Remove this outgoing work pair. Another Node can only receive work.",
					);
				}
				if c.kinds.get(to.as_str()) == Some(&ParticipantKind::Person) {
					c.error(
						Rule::PeopleAndNodes,
						"person_receiver",
						format!("{p}/1"),
						"Send this person a question or approval as a note. Choose an Agent or Node for work.",
					);
				}
				if let (Some(a), Some(b)) = (lookup(from), lookup(to)) {
					if key == "pass" {
						pass[a].push(b);
						if doc.participants[b].kind() == ParticipantKind::Node
							&& !exits.contains(&b)
						{
							c.error(
								Rule::PeopleAndNodes,
								"node_pass_target",
								format!("{p}/1"),
								"Make this Node an Exit Point or ask it for a result.",
							);
						}
					}
					work[a].push(b);
				}
			}
		}
	}
	if !needs_cycle_expansion(&doc.shape) {
		cycles(&work, doc, c);
	}
	work.resize_with(notes.len(), Vec::new);
	for (a, b) in board_edges {
		work[a].push(b);
	}
	let working = reached(&work, entries.iter().copied());
	let notified = reached(
		&notes,
		(0..n).filter(|&i| {
			working[i]
				&& matches!(
					doc.participants[i].kind(),
					ParticipantKind::Agent | ParticipantKind::Draft
				)
		}),
	);
	let carriers = reached(&pass, entries);
	let can_return = reached(&reverse(&pass), exits);
	for (i, p) in doc.participants.iter().enumerate() {
		let person = p.kind() == ParticipantKind::Person;
		if !(if person { notified[i] } else { working[i] }) {
			let repair = if person {
				"Connect this person by notes from a reachable Agent."
			} else {
				"Connect this Participant by work from an Entry Point."
			};
			c.error(
				Rule::Reachability,
				"unreachable",
				format!("/participants/{i}"),
				repair,
			);
		}
		if carriers[i] && !can_return[i] {
			c.error(Rule::Carriers,"stranded_carrier",format!("/participants/{i}"),"This carrier cannot return the hand-over. Make it an Exit Point or give it a pass path to one.");
		}
	}
}
