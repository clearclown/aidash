//! Work held by Participants. The host serializes transitions on the Card row
//! and writes each resulting notice in the same transaction.
use super::{
	Topology, Wake,
	validation::{
		Check,
		expansion::{Class, Traffic, expand},
	},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Work {
	pieces: Vec<Piece>,
	waiting: BTreeSet<String>,
	answers: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Piece {
	holder: String,
	// None is the Conductor. A Participant may ask once per waiting turn.
	asker: Option<String>,
	rounds: BTreeMap<String, u64>,
	message: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Notice {
	pub recipient: Option<String>,
	pub messages: Vec<String>,
}

impl Work {
	pub fn unfinished(&self, member: &str) -> bool {
		self.waiting.contains(member) || self.pieces.iter().any(|p| p.holder == member)
	}

	pub fn handoff(&mut self, doc: &Topology, text: &str) -> Result<Vec<Notice>, &'static str> {
		if !self.pieces.is_empty() {
			return Err("A hand-over is still running.");
		}
		for id in &doc.entry_points {
			self.receive(id, None, text);
		}
		Ok(self.wake(doc))
	}

	fn receive(&mut self, holder: &str, asker: Option<String>, text: &str) {
		self.pieces.push(Piece {
			holder: holder.into(),
			asker,
			rounds: BTreeMap::new(),
			message: text.into(),
		});
	}

	fn can_act(&self, who: &str) -> Result<(), &'static str> {
		if !self.unfinished(who)
			|| self.waiting.contains(who)
			|| self
				.pieces
				.iter()
				.all(|p| p.holder != who || !p.message.is_empty())
		{
			return Err("No delivered work is ready for this Participant.");
		}
		Ok(())
	}

	pub fn ask(
		&mut self,
		doc: &Topology,
		from: &str,
		thread: &str,
		to: &str,
		text: &str,
	) -> Result<Vec<Notice>, &'static str> {
		self.can_act(from)?;
		let declared = doc.threads.iter().any(|link| {
			link.id == thread
				&& link.writers.iter().any(|w| w == from)
				&& link.ask.iter().any(|[a, b]| a == from && b == to)
		});
		if !declared {
			return Err("The Thread does not declare this ask pair.");
		}
		self.waiting.insert(from.into());
		self.receive(to, Some(from.into()), text);
		Ok(self.wake(doc))
	}

	/// Destinations of an actual pass after applying each held piece's round budget.
	pub fn pass_targets(&self, doc: &Topology, from: &str) -> BTreeSet<String> {
		routes(doc)
			.into_iter()
			.filter(|e| {
				e.from == from
					&& self
						.pieces
						.iter()
						.any(|p| p.holder == from && p.message.is_empty() && e.enabled(p))
			})
			.map(|e| e.to)
			.collect()
	}

	pub fn pass(
		&mut self,
		doc: &Topology,
		from: &str,
		text: &str,
	) -> Result<Vec<Notice>, &'static str> {
		self.can_act(from)?;
		let edges = routes(doc);
		let mut next = Vec::new();
		for piece in self
			.pieces
			.iter()
			.filter(|p| p.holder == from && p.message.is_empty())
		{
			let mut targets: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
			for edge in edges.iter().filter(|e| e.from == from && e.enabled(piece)) {
				let paths = targets.entry(&edge.to).or_default();
				if matches!(edge.class, Class::Back(_)) {
					paths.insert(&edge.source);
				}
			}
			if targets.is_empty() {
				return Err(
					"No pass pair is available for this work. Return it at its destination.",
				);
			}
			for (target, backs) in targets {
				let mut copy = piece.clone();
				copy.holder = target.into();
				copy.message = text.into();
				for path in backs {
					*copy.rounds.entry(path.into()).or_default() += 1;
				}
				next.push(copy);
			}
		}
		self.pieces
			.retain(|p| p.holder != from || !p.message.is_empty());
		self.pieces.extend(next);
		Ok(self.wake(doc))
	}

	pub fn answer(
		&mut self,
		doc: &Topology,
		from: &str,
		text: &str,
	) -> Result<Vec<Notice>, &'static str> {
		self.can_act(from)?;
		let held = |p: &Piece| p.holder == from && p.message.is_empty();
		if !doc.exit_points.iter().any(|id| id == from)
			&& self
				.pieces
				.iter()
				.filter(|p| held(p))
				.any(|p| p.asker.is_none())
		{
			return Err("Only an Exit Point may return to the Conductor.");
		}
		let addresses: BTreeSet<_> = self
			.pieces
			.iter()
			.filter(|p| held(p))
			.map(|p| p.asker.clone())
			.collect();
		self.pieces.retain(|p| !held(p));
		let mut notices = Vec::new();
		for address in addresses {
			let key = address.clone().unwrap_or_default();
			self.answers
				.entry(key.clone())
				.or_default()
				.push(text.into());
			if !self.pieces.iter().any(|p| p.asker == address) {
				self.waiting.remove(&key);
				notices.push(Notice {
					recipient: address,
					messages: self.answers.remove(&key).unwrap_or_default(),
				});
			}
		}
		notices.extend(self.wake(doc));
		Ok(notices)
	}

	fn wake(&mut self, doc: &Topology) -> Vec<Notice> {
		let edges = routes(doc);
		let mut notices = vec![];
		for p in &doc.participants {
			let id = p.id();
			if self.waiting.contains(id)
				|| !self
					.pieces
					.iter()
					.any(|p| p.holder == id && !p.message.is_empty())
			{
				continue;
			}
			let parents: BTreeSet<_> = edges
				.iter()
				.filter(|e| e.to == id && !matches!(e.class, Class::Back(_)))
				.map(|e| &e.from)
				.collect();
			if parents.len() > 1
				&& self
					.pieces
					.iter()
					.any(|piece| piece.holder != id && can_reach(&edges, piece, id))
			{
				continue;
			}
			let messages = self
				.pieces
				.iter_mut()
				.filter(|p| p.holder == id && !p.message.is_empty())
				.map(|p| std::mem::take(&mut p.message))
				.collect();
			notices.push(Notice {
				recipient: Some(id.into()),
				messages,
			});
		}
		notices
	}
}

struct Route {
	from: String,
	to: String,
	source: String,
	class: Class,
}

impl Route {
	fn enabled(&self, piece: &Piece) -> bool {
		match self.class {
			Class::Ordinary => true,
			Class::Peer => false,
			Class::Back(limit) | Class::RingStart(limit) => {
				piece.rounds.get(&self.source).copied().unwrap_or_default() < limit
			}
		}
	}
}

fn routes(doc: &Topology) -> Vec<Route> {
	let mut check = Check::default();
	check
		.kinds
		.extend(doc.participants.iter().map(|p| (p.id(), p.kind())));
	expand(doc, &mut check)
		.edges()
		.filter(|e| e.traffic == Traffic::Pass)
		.map(|e| Route {
			from: e.pair[0].into(),
			to: e.pair[1].into(),
			class: e.class,
			source: e.source.to_string(),
		})
		.collect()
}

fn can_reach(edges: &[Route], piece: &Piece, join: &str) -> bool {
	let mut todo = vec![piece.holder.as_str()];
	let mut seen = BTreeSet::new();
	while let Some(from) = todo.pop() {
		if !seen.insert(from) {
			continue;
		}
		for e in edges
			.iter()
			.filter(|e| e.from == from && !matches!(e.class, Class::Back(_)) && e.enabled(piece))
		{
			if e.to == join {
				return true;
			}
			todo.push(&e.to);
		}
	}
	false
}

pub fn note_recipients(
	link: &super::Thread,
	from: &str,
	named: &[String],
) -> Result<Vec<String>, &'static str> {
	if !link.writers.iter().any(|id| id == from)
		|| named.iter().any(|id| !link.participants.contains(id))
	{
		return Err("The sender or recipient is outside the Thread.");
	}
	let recipients = match &link.wake {
		None | Some(Wake::All) => &link.participants[..],
		Some(Wake::Named) => named,
		Some(Wake::Moderator(id)) if id != from => std::slice::from_ref(id),
		Some(Wake::Moderator(_)) => named,
	};
	Ok(recipients
		.iter()
		.filter(|id| id.as_str() != from)
		.cloned()
		.collect::<BTreeSet<_>>()
		.into_iter()
		.collect())
}

/// These operations can delegate beyond a conducted team's written pairs.
pub fn prohibited_tool(name: &str) -> bool {
	name.starts_with("subnode_")
		|| matches!(
			name,
			"delete_subnode"
				| "task_create"
				| "task_delegate"
				| "task_assign"
				| "workspace_message"
				| "thread_message"
		)
}

pub const TOOLS: &[&str] = &[
	"ask",
	"pass",
	"work_return",
	"write_note",
	"topology_request",
];

pub fn tools(doc: &Topology, id: &str) -> Vec<&'static str> {
	let mut names = vec!["work_return", "topology_request"];
	for (name, available) in [
		(
			"ask",
			doc.threads
				.iter()
				.any(|l| l.ask.iter().any(|[a, _]| a == id)),
		),
		(
			"pass",
			doc.threads
				.iter()
				.any(|l| l.pass.iter().any(|[a, _]| a == id)),
		),
		(
			"write_note",
			doc.threads
				.iter()
				.any(|l| l.writers.iter().any(|w| w == id)),
		),
	] {
		if available {
			names.push(name);
		}
	}
	names
}
