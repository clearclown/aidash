//! Test oracle for a finite hand-over without declared back pairs.
//! Run every permitted ask before forwarding work. A ticket names a return
//! address. Copying a ticket at a fork keeps that address and adds an answer
//! the receiver must supply before the original hand-over can be retired.
use super::super::Topology;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Routes {
	asks: BTreeSet<usize>,
	passes: BTreeSet<usize>,
	parents: BTreeSet<usize>,
}

struct Ticket {
	// None denotes a Conductor hand-over. Some names the asking invocation.
	asker: Option<usize>,
	copies: usize,
}

struct Invocation {
	holder: usize,
	cargo: Vec<usize>,
	open_asks: usize,
}

#[derive(Debug)]
pub(super) struct Outcome {
	pub(super) all_returned: bool,
	pub(super) waiting: BTreeSet<String>,
	pub(super) wakes: BTreeMap<String, usize>,
}

struct Simulation<'a> {
	doc: &'a Topology,
	routes: Vec<Routes>,
	exits: BTreeSet<usize>,
	tickets: Vec<Ticket>,
	inbox: Vec<Vec<usize>>,
	active: Vec<Invocation>,
	wakes: BTreeMap<String, usize>,
}

// Can some live piece still arrive by passing, including one whose holder
// must first get an ask back? Only joins need this test. Inspect live work,
// since an unreachable predecessor will never send anything.
impl Simulation<'_> {
	fn join_waits(&self, holder: usize) -> bool {
		if self.routes[holder].parents.len() < 2 {
			return false;
		}
		let mut upstream = BTreeSet::new();
		let mut stack: Vec<_> = self.routes[holder].parents.iter().copied().collect();
		while let Some(node) = stack.pop() {
			if upstream.insert(node) {
				stack.extend(&self.routes[node].parents);
			}
		}
		upstream.iter().any(|&id| !self.inbox[id].is_empty())
			|| self
				.active
				.iter()
				.any(|f| !f.cargo.is_empty() && upstream.contains(&f.holder))
	}

	fn deliver(&mut self, holder: usize, asker: Option<usize>) {
		self.inbox[holder].push(self.tickets.len());
		self.tickets.push(Ticket { asker, copies: 1 });
	}

	fn wake(&mut self, holder: usize) {
		let frame = self.active.len();
		self.active.push(Invocation {
			holder,
			cargo: std::mem::take(&mut self.inbox[holder]),
			open_asks: self.routes[holder].asks.len(),
		});
		*self
			.wakes
			.entry(self.doc.participants[holder].id().to_owned())
			.or_default() += 1;
		for target in self.routes[holder].asks.clone() {
			self.deliver(target, Some(frame));
		}
	}

	fn finish(&mut self, frame: usize) -> bool {
		let holder = self.active[frame].holder;
		if self.active[frame].open_asks != 0 || self.active[frame].cargo.is_empty() {
			return false;
		}
		let targets = &self.routes[holder].passes;
		let cargo = std::mem::take(&mut self.active[frame].cargo);
		if !targets.is_empty() {
			for &id in &cargo {
				self.tickets[id].copies += targets.len() - 1;
			}
			for &target in targets {
				self.inbox[target].extend(&cargo);
			}
			return true;
		}
		let mut progress = false;
		for id in cargo {
			let ticket = &mut self.tickets[id];
			if ticket.asker.is_none() && !self.exits.contains(&holder) {
				self.active[frame].cargo.push(id);
				continue;
			}
			progress = true;
			ticket.copies -= 1;
			if ticket.copies == 0
				&& let Some(asker) = ticket.asker
			{
				self.active[asker].open_asks -= 1;
			}
		}
		progress
	}
}

/// The caller supplies the written relations after comparison with the
/// expansion. This exercises both expansion and document admission without
/// using the validator's traversal to decide the outcome.
pub(super) fn simulate(doc: &Topology) -> Outcome {
	let ids: BTreeMap<_, _> = doc
		.participants
		.iter()
		.enumerate()
		.map(|(i, p)| (p.id(), i))
		.collect();
	let mut routes: Vec<_> = doc.participants.iter().map(|_| Routes::default()).collect();
	for t in &doc.threads {
		for [a, b] in &t.ask {
			routes[ids[a.as_str()]].asks.insert(ids[b.as_str()]);
		}
		for [a, b] in &t.pass {
			routes[ids[a.as_str()]].passes.insert(ids[b.as_str()]);
			routes[ids[b.as_str()]].parents.insert(ids[a.as_str()]);
		}
	}
	let mut s = Simulation {
		doc,
		routes,
		exits: doc.exit_points.iter().map(|s| ids[s.as_str()]).collect(),
		tickets: Vec::new(),
		inbox: vec![Vec::new(); ids.len()],
		active: Vec::new(),
		wakes: BTreeMap::new(),
	};
	for entry in doc.entry_points.iter().collect::<BTreeSet<_>>() {
		s.deliver(ids[entry.as_str()], None);
	}
	loop {
		let mut progress = false;
		for holder in 0..ids.len() {
			if !s.inbox[holder].is_empty() && !s.join_waits(holder) {
				s.wake(holder);
				progress = true;
			}
		}
		for frame in 0..s.active.len() {
			progress |= s.finish(frame);
		}
		if !progress {
			break;
		}
	}
	let waiting = (0..ids.len())
		.filter(|&i| {
			!s.inbox[i].is_empty()
				|| s.active
					.iter()
					.any(|f| f.holder == i && !f.cargo.is_empty())
		})
		.map(|i| doc.participants[i].id().to_owned())
		.collect();
	Outcome {
		all_returned: s
			.tickets
			.iter()
			.filter(|t| t.asker.is_none())
			.all(|t| t.copies == 0),
		waiting,
		wakes: s.wakes,
	}
}
