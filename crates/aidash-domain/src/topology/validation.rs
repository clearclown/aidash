use super::{document::*, relations};
use schemars::JsonSchema;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_DOCUMENT_BYTES: usize = 256 * 1024;

/// A host advertises its vocabulary independently of document decoding.
pub struct Support<'a> {
	pub operators: &'a [Operator],
	pub participants: &'a [ParticipantKind],
}

pub const STAGE_ONE: Support<'static> = Support {
	operators: &[Operator::One],
	participants: &[ParticipantKind::Agent],
};

/// Stage 2 enables two-party Agent links for asking and passing.
pub const STAGE_TWO: Support<'static> = Support {
	operators: &[Operator::One, Operator::Star, Operator::Chain],
	..STAGE_ONE
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
	Form,
	EntryExit,
	Reachability,
	Carriers,
	Cycles,
	Expansion,
	PeopleAndNodes,
	Boards,
	SimplePassing,
	NamedEntities,
	Authority,
	Models,
}

#[derive(Debug, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Violation {
	pub rule: Rule,
	pub code: &'static str,
	pub path: String,
	pub message: String,
}

impl Violation {
	pub fn new(
		rule: Rule,
		code: &'static str,
		path: impl Into<String>,
		message: impl Into<String>,
	) -> Self {
		Self {
			rule,
			code,
			path: path.into(),
			message: message.into(),
		}
	}
}

/// Enforce the byte limit and decode the closed wire format, before a host
/// resolves the named entities. Violation paths use JSON Pointer.
pub fn decode(input: &str) -> Result<Topology, Vec<Violation>> {
	if input.len() > MAX_DOCUMENT_BYTES {
		return Err(vec![Violation::new(
			Rule::Form,
			"document_size",
			"",
			"Shorten the Topology document to at most 256 KiB of UTF-8 JSON.",
		)]);
	}
	serde_json::from_str(input).map_err(|e| super::form::errors(input, e))
}

/// Admission runs the static stages in decision 32 order. Report every
/// violation of the failing stage before interpreting its output.
pub fn parse(input: &str, host: &Support<'_>) -> Result<Topology, Vec<Violation>> {
	let doc = decode(input)?;
	let mut check = form(&doc, host);
	if check.errors.is_empty() {
		let expanded = compare(&doc, host, &mut check);
		if check.errors.is_empty() {
			structure(&doc, expanded.as_ref(), &mut check);
		}
	}
	let errors = check.errors;
	if errors.is_empty() {
		Ok(doc)
	} else {
		Err(errors)
	}
}

pub(super) struct Check<'a> {
	pub kinds: BTreeMap<&'a str, ParticipantKind>,
	pub errors: Vec<Violation>,
}

impl Check<'_> {
	pub fn error(
		&mut self,
		rule: Rule,
		code: &'static str,
		path: impl Into<String>,
		message: impl Into<String>,
	) {
		self.errors.push(Violation::new(rule, code, path, message));
	}
	fn unsupported(&mut self, name: &str, allowed: impl Iterator<Item = &'static str>, path: &str) {
		let supported = allowed.collect::<Vec<_>>().join(", ");
		self.error(
			Rule::Form,
			"not_supported_yet",
			path,
			format!("{name} is not supported yet. This host supports [{supported}]."),
		);
	}
	fn why(&mut self, why: &str, path: String) {
		if why.trim().is_empty() || why.chars().count() > 500 {
			self.error(
				Rule::Form,
				"why_length",
				path,
				"Give a reason in 1 to 500 characters, including some non-whitespace text.",
			);
		}
	}
	fn reference(&mut self, name: &str, path: String) {
		if !self.kinds.contains_key(name) {
			self.error(
				Rule::Form,
				"unknown_participant",
				path,
				format!("No Participant has ID {name:?}. Use a declared Participant ID."),
			);
		}
	}
	fn names(&mut self, names: &[String], path: &str) {
		for (i, name) in names.iter().enumerate() {
			self.reference(name, format!("{path}/{i}"));
		}
	}
	fn pairs(&mut self, pairs: &[Pair], path: &str) {
		for (i, pair) in pairs.iter().enumerate() {
			self.names(pair, &format!("{path}/{i}"));
		}
	}
	fn rounds(&mut self, count: u64, path: String) {
		if count == 0 {
			self.error(
				Rule::Form,
				"round_count",
				path,
				"Use an integer number of rounds of at least 1.",
			);
		}
	}
	fn wake(&mut self, wake: &Wake, path: &str) {
		if let Wake::Moderator(id) = wake {
			self.reference(id, format!("{path}/moderator"));
		}
	}
	fn shape(&mut self, shape: &Shape, path: &str, host: &Support<'_>) {
		self.why(shape.why(), format!("{path}/why"));
		let op = shape.operator();
		if !host.operators.contains(&op) {
			self.unsupported(op.name(), host.operators.iter().map(|op| op.name()), path);
		}
		match shape {
			Shape::One { one, .. } => self.reference(one, format!("{path}/one")),
			Shape::Chain { chain, .. } => {
				let path = format!("{path}/chain");
				self.names(chain, &path);
				if chain.is_empty() {
					self.error(
						Rule::Form,
						"empty_chain",
						path,
						"Name the stages of the chain in order so it has a first and last Participant.",
					);
				}
			}
			Shape::Star { star, .. } => {
				self.reference(&star.hub, format!("{path}/star/hub"));
				self.names(&star.spokes, &format!("{path}/star/spokes"));
			}
			Shape::Tree { tree, .. } => {
				self.reference(&tree.root, format!("{path}/tree/root"));
				for (parent, children) in &tree.children {
					let escaped = parent.replace('~', "~0").replace('/', "~1");
					let p = format!("{path}/tree/children/{escaped}");
					self.reference(parent, p.clone());
					self.names(children, &p);
				}
			}
			Shape::Ring { ring, .. } => {
				self.names(&ring.order, &format!("{path}/ring/order"));
				self.rounds(ring.rounds, format!("{path}/ring/rounds"));
			}
			Shape::Mesh { mesh, .. } => {
				self.names(&mesh.members, &format!("{path}/mesh/members"));
				if let Some(pairs) = &mesh.pairs {
					self.pairs(pairs, &format!("{path}/mesh/pairs"));
				}
			}
			Shape::Board { board, .. } => {
				self.names(&board.members, &format!("{path}/board/members"));
				self.wake(&board.wake, &format!("{path}/board/wake"));
			}
			Shape::Series { series, .. }
			| Shape::Parallel {
				parallel: series, ..
			} => {
				if series.len() < 2 {
					self.error(
						Rule::Form,
						"composition_arity",
						format!("{path}/{}", op.name()),
						"List at least two parts in this composition.",
					);
				}
				let key = op.name();
				for (i, child) in series.iter().enumerate() {
					self.shape(child, &format!("{path}/{key}/{i}"), host);
				}
			}
			Shape::Overlay { overlay, .. } => {
				for (i, child) in overlay.iter().enumerate() {
					self.shape(child, &format!("{path}/overlay/{i}"), host);
				}
			}
			Shape::Substitute { substitute, .. } => {
				self.shape(&substitute.r#in, &format!("{path}/substitute/in"), host);
				self.reference(&substitute.replace, format!("{path}/substitute/replace"));
				self.shape(&substitute.with, &format!("{path}/substitute/with"), host);
			}
			Shape::Loop { r#loop: body, .. } => {
				self.rounds(body.rounds, format!("{path}/loop/rounds"));
				self.shape(&body.body, &format!("{path}/loop/body"), host);
			}
		}
	}
}

/// Collect every static diagnostic on a typed document, including independent
/// violations in different stages. Use `parse` for staged admission.
pub fn validate(doc: &Topology, host: &Support<'_>) -> Vec<Violation> {
	let mut c = form(doc, host);
	let expanded = compare(doc, host, &mut c);
	structure(doc, expanded.as_ref(), &mut c);
	c.errors
}

fn form<'a>(doc: &'a Topology, host: &Support<'_>) -> Check<'a> {
	let mut c = Check {
		kinds: BTreeMap::new(),
		errors: vec![],
	};
	let mut ids = BTreeSet::new();
	for (i, p) in doc.participants.iter().enumerate() {
		let path = format!("/participants/{i}");
		if !ids.insert(p.id()) {
			c.error(
				Rule::Form,
				"duplicate_id",
				format!("{path}/id"),
				"Give each Participant and Thread a unique ID.",
			);
		}
		c.kinds.insert(p.id(), p.kind());
		if !host.participants.contains(&p.kind()) {
			c.unsupported(
				p.kind().name(),
				host.participants.iter().map(|kind| kind.name()),
				&path,
			);
		}
		if p.role().chars().count() > 2000 {
			c.error(
				Rule::Form,
				"role_length",
				format!("{path}/role"),
				"Shorten this role to at most 2,000 characters.",
			);
		}
		c.why(p.why(), format!("{path}/why"));
	}
	c.why(&doc.why_entry_exit, "/why_entry_exit".into());
	c.shape(&doc.shape, "/shape", host);
	c.names(&doc.entry_points, "/entry_points");
	c.names(&doc.exit_points, "/exit_points");
	for (i, t) in doc.threads.iter().enumerate() {
		let path = format!("/threads/{i}");
		if !ids.insert(&t.id) {
			c.error(
				Rule::Form,
				"duplicate_id",
				format!("{path}/id"),
				"Give each Participant and Thread a unique ID.",
			);
		}
		let members: BTreeSet<_> = t.participants.iter().collect();
		if members.len() < 2 && t.wake.is_none() {
			c.error(
				Rule::Form,
				"thread_size",
				format!("{path}/participants"),
				"Name two distinct Participants, or use a board with at least three.",
			);
		}
		for (j, p) in t.writers.iter().enumerate() {
			if !members.contains(p) {
				c.error(
					Rule::Form,
					"outside_thread",
					format!("{path}/writers/{j}"),
					"Choose a writer from this Thread's Participants.",
				);
			}
		}
		for (key, pairs) in [("ask", &t.ask), ("pass", &t.pass)] {
			for (j, [from, to]) in pairs.iter().enumerate() {
				let p = format!("{path}/{key}/{j}");
				for (k, id) in [from, to].into_iter().enumerate() {
					if !members.contains(id) {
						c.error(
							Rule::Form,
							"outside_thread",
							format!("{p}/{k}"),
							"Choose both endpoints from this Thread's Participants.",
						);
					}
				}
			}
		}
		c.why(&t.why, format!("{path}/why"));
		c.names(&t.participants, &format!("{path}/participants"));
		c.names(&t.writers, &format!("{path}/writers"));
		c.pairs(&t.ask, &format!("{path}/ask"));
		c.pairs(&t.pass, &format!("{path}/pass"));
		if let Some(wake) = &t.wake {
			c.wake(wake, &format!("{path}/wake"));
		}
	}
	c
}
fn structure(doc: &Topology, expanded: Option<&Expansion>, c: &mut Check<'_>) {
	for (key, points) in [
		("entry_points", &doc.entry_points),
		("exit_points", &doc.exit_points),
	] {
		let path = format!("/{key}");
		if points.is_empty() {
			c.error(
				Rule::EntryExit,
				"empty_points",
				&path,
				"Name at least one work Participant here.",
			);
		}
		for (i, p) in points.iter().enumerate() {
			if c.kinds.get(p.as_str()) == Some(&ParticipantKind::Person) {
				c.error(
					Rule::EntryExit,
					"person_point",
					format!("{path}/{i}"),
					"Choose an Agent or Node. People receive only questions and approvals.",
				);
			}
		}
	}
	if let Some(expansion) = expanded {
		relations::ask_joins(
			doc,
			expansion.links.iter().flat_map(|t| t.pass.iter().copied()),
			expansion
				.links
				.iter()
				.flat_map(|t| t.ask.iter().map(|&pair| (pair, "/shape"))),
			c,
		);
	}
	relations::check(doc, c);
}
fn compare<'a>(doc: &'a Topology, host: &Support<'_>, c: &mut Check<'_>) -> Option<Expansion<'a>> {
	if let Some(expansion) = expand(&doc.shape, c, "/shape") {
		expansion.compare(doc, c);
		return Some(expansion);
	} else if host.operators.contains(&doc.shape.operator()) {
		c.error(Rule::Expansion, "no_expansion", "/shape", "This validator cannot expand the named structure yet. Choose a shape with an implemented expansion.");
	}
	None
}

// IDs and explanations identify and describe a Thread; they do not change
// what work can flow over it.
#[derive(Eq, PartialEq, Ord, PartialOrd, Serialize)]
struct Link<'a> {
	#[serde(rename = "participants")]
	members: BTreeSet<&'a String>,
	writers: BTreeSet<&'a String>,
	ask: BTreeSet<[&'a str; 2]>,
	pass: BTreeSet<[&'a str; 2]>,
	#[serde(skip_serializing_if = "Option::is_none")]
	wake: Option<&'a Wake>,
}
impl<'a> From<&'a Thread> for Link<'a> {
	fn from(t: &'a Thread) -> Self {
		Self {
			members: t.participants.iter().collect(),
			writers: t.writers.iter().collect(),
			ask: t
				.ask
				.iter()
				.map(|[a, b]| [a.as_str(), b.as_str()])
				.collect(),
			pass: t
				.pass
				.iter()
				.map(|[a, b]| [a.as_str(), b.as_str()])
				.collect(),
			wake: t.wake.as_ref(),
		}
	}
}
struct Expansion<'a> {
	links: BTreeSet<Link<'a>>,
	entries: BTreeSet<&'a String>,
	exits: BTreeSet<&'a String>,
}

// Only ring, loop and overlay introduce rule 9 obligations. These base
// shapes have no declared back pair. All their work pairs go through the
// ordinary cycle check in rule 5.
fn expand<'a>(shape: &'a Shape, c: &mut Check<'_>, path: &str) -> Option<Expansion<'a>> {
	let link = |from: &'a String, to: &'a String| {
		let members = BTreeSet::from([from, to]);
		Link {
			writers: members.clone(),
			members,
			ask: BTreeSet::new(),
			pass: BTreeSet::new(),
			wake: None,
		}
	};
	match shape {
		Shape::One { one, .. } => Some(Expansion {
			links: BTreeSet::new(),
			entries: [one].into(),
			exits: [one].into(),
		}),
		Shape::Star { star, .. } => {
			let links = star
				.spokes
				.iter()
				.map(|spoke| {
					let mut thread = link(&star.hub, spoke);
					if c.kinds.get(spoke.as_str()) != Some(&ParticipantKind::Person) {
						thread.ask.insert([star.hub.as_str(), spoke.as_str()]);
					}
					thread
				})
				.collect();
			Some(Expansion {
				links,
				entries: [&star.hub].into(),
				exits: [&star.hub].into(),
			})
		}
		Shape::Chain { chain, .. } => {
			let links = chain
				.windows(2)
				.map(|pair| {
					let mut thread = link(&pair[0], &pair[1]);
					if c.kinds.get(pair[1].as_str()) != Some(&ParticipantKind::Person) {
						thread.pass.insert([pair[0].as_str(), pair[1].as_str()]);
					}
					thread
				})
				.collect();
			Some(Expansion {
				links,
				entries: chain.first().into_iter().collect(),
				exits: chain.last().into_iter().collect(),
			})
		}
		Shape::Series { series: parts, .. }
		| Shape::Parallel {
			parallel: parts, ..
		} => {
			let mut e = Expansion {
				links: BTreeSet::new(),
				entries: BTreeSet::new(),
				exits: BTreeSet::new(),
			};
			let mut members = BTreeSet::new();
			for (i, part) in parts.iter().enumerate() {
				let child_path = format!("{path}/{}/{i}", shape.operator().name());
				let child = expand(part, c, &child_path)?;
				if matches!(shape, Shape::Series { .. }) {
					if i == 0 {
						e.entries = child.entries.clone();
					}
					if e.exits.len().saturating_mul(child.entries.len()) > MAX_DOCUMENT_BYTES / 7 {
						c.error(
							Rule::Form,
							"expanded_document_size",
							path,
							"Reduce the series boundary so its explicit pass pairs fit in 256 KiB.",
						);
						return None;
					}
					for a in &e.exits {
						for b in &child.entries {
							let mut t = link(a, b);
							if c.kinds.get(b.as_str()) != Some(&ParticipantKind::Person) {
								t.pass.insert([a.as_str(), b.as_str()]);
							}
							e.links.insert(t);
						}
					}
					e.exits = child.exits;
				} else {
					let ids = child.members();
					if !members.is_disjoint(&ids) {
						c.error(
							Rule::Form,
							"parallel_overlap",
							child_path,
							"Use disjoint Participants in parallel parts.",
						);
					}
					members.extend(ids);
					e.entries.extend(child.entries);
					e.exits.extend(child.exits);
				}
				e.links.extend(child.links);
			}
			Some(e)
		}
		Shape::Overlay { overlay, .. } => {
			let mut base = expand(&overlay[0], c, &format!("{path}/overlay/0"))?;
			let top = expand(&overlay[1], c, &format!("{path}/overlay/1"))?;
			if !top.members().is_subset(&base.members()) {
				c.error(
					Rule::SimplePassing,
					"overlay_member",
					path,
					"Use only Participants of the base in an overlay.",
				);
			}
			if top.links.iter().any(|t| !t.pass.is_empty()) {
				c.error(
					Rule::SimplePassing,
					"overlay_pass",
					path,
					"Use only ask pairs and boards in the overlay.",
				);
			}
			base.links.extend(top.links);
			Some(base)
		}
		_ => None,
	}
}
impl<'a> Expansion<'a> {
	fn members(&self) -> BTreeSet<&'a String> {
		self.entries
			.iter()
			.chain(&self.exits)
			.chain(self.links.iter().flat_map(|t| &t.members))
			.copied()
			.collect()
	}
	fn compare(&self, doc: &Topology, c: &mut Check<'_>) {
		let links: BTreeSet<_> = doc.threads.iter().map(Link::from).collect();
		for (i, t) in doc.threads.iter().enumerate() {
			if !self.links.contains(&Link::from(t)) {
				c.error(Rule::Expansion,"unexpected_thread",format!("/threads/{i}"),format!("Thread {:?} is absent from this shape's expansion. Remove it or choose the shape that includes it.",t.id));
			}
		}
		for missing in self.links.difference(&links) {
			let fields = serde_json::to_string(missing).expect("Thread fields serialize as JSON");
			c.error(
				Rule::Expansion,
				"missing_thread",
				"/threads",
				format!(
					"Add a Thread with a unique id, a why, and these fields (omit wake when absent): {fields}"
				),
			);
		}
		for (key, points, expected) in [
			("entry_points", &doc.entry_points, &self.entries),
			("exit_points", &doc.exit_points, &self.exits),
		] {
			if points.iter().collect::<BTreeSet<_>>() != *expected {
				c.error(
					Rule::Expansion,
					"different_points",
					format!("/{key}"),
					format!("Set {key} to the shape's Participants {expected:?}."),
				);
			}
		}
	}
}

#[cfg(test)]
#[test]
fn every_missing_thread_has_its_own_complete_repair() {
	use serde_json::{Value, json};
	let doc:Topology=serde_json::from_value(json!({"participants":[],"shape":{"one":"a","why":"x"},"threads":[],"entry_points":[],"exit_points":[],"why_entry_exit":"x"})).unwrap();
	let threads:Vec<Thread>=serde_json::from_value(json!([
        {"id":"a-b","participants":["a","b"],"writers":["b","a"],"ask":[["a","b"]],"pass":[],"why":"x"},
        {"id":"board","participants":["b","c","d"],"writers":["b"],"ask":[],"pass":[["b","d"]],"wake":{"moderator":"b"},"why":"x"}
    ])).unwrap();
	let links = threads.iter().map(Link::from).collect();
	let expected = Expansion {
		links,
		entries: BTreeSet::new(),
		exits: BTreeSet::new(),
	};
	let mut check = Check {
		kinds: BTreeMap::new(),
		errors: vec![],
	};
	expected.compare(&doc, &mut check);
	let repairs: Vec<Value> = check
		.errors
		.iter()
		.map(|v| {
			assert_eq!(
				(v.rule, v.code, v.path.as_str()),
				(Rule::Expansion, "missing_thread", "/threads")
			);
			serde_json::from_str(v.message.split_once(": ").unwrap().1).unwrap()
		})
		.collect();
	assert_eq!(
		repairs,
		vec![
			json!({"participants":["a","b"],"writers":["a","b"],"ask":[["a","b"]],"pass":[]}),
			json!({"participants":["b","c","d"],"writers":["b"],"ask":[],"pass":[["b","d"]],"wake":{"moderator":"b"}})
		]
	);
}
