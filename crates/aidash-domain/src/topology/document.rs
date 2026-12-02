use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{collections::BTreeMap, fmt};

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Topology {
	pub participants: Vec<Participant>,
	pub shape: Shape,
	pub threads: Vec<Thread>,
	pub entry_points: Vec<String>,
	pub exit_points: Vec<String>,
	#[schemars(length(min = 1, max = 500))]
	pub why_entry_exit: String,
}

// Keep each wire variant closed while giving callers a shared set of fields.
macro_rules! participants {
    ($($kind:ident($key:ident: $ty:ty)),+) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum ParticipantKind { $($kind),+ }

        impl ParticipantKind {
            pub fn name(self) -> &'static str {
                match self { $(Self::$kind => stringify!($key)),+ }
            }
        }

        #[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
        #[serde(untagged, deny_unknown_fields)]
        pub enum Participant {
            $($kind {
                $key: $ty,
                id: String,
                #[schemars(length(max = 2000))]
                role: String,
                #[schemars(length(min = 1, max = 500))]
                why: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                model: Option<String>,
                #[serde(default)]
                tools: Vec<String>,
                #[serde(default)]
                secrets: Vec<String>,
            }),+
        }

        impl Participant {
            pub fn id(&self) -> &str { match self { $(Self::$kind { id, .. } => id),+ } }
            pub fn why(&self) -> &str { match self { $(Self::$kind { why, .. } => why),+ } }
            pub fn role(&self) -> &str { match self { $(Self::$kind { role, .. } => role),+ } }
            pub fn kind(&self) -> ParticipantKind {
                match self { $(Self::$kind { .. } => ParticipantKind::$kind),+ }
            }
        }
    }
}

participants!(Agent(agent: String), Draft(draft: Draft), Person(person: String), Node(node: String));

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Draft {
	pub policy: String,
	pub instructions: String,
}

pub type Pair = [String; 2];

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Thread {
	pub id: String,
	pub participants: Vec<String>,
	pub writers: Vec<String>,
	pub ask: Vec<Pair>,
	pub pass: Vec<Pair>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub wake: Option<Wake>,
	#[schemars(length(min = 1, max = 500))]
	pub why: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Wake {
	Named,
	All,
	Moderator(String),
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Star {
	pub hub: String,
	pub spokes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tree {
	pub root: String,
	pub children: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct RoundCount(#[schemars(schema_with = "integer_schema")] Box<serde_json::value::RawValue>);

fn integer_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
	schemars::json_schema!({"type":"integer", "minimum":1})
}

impl<'de> Deserialize<'de> for RoundCount {
	fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		let raw = Box::<serde_json::value::RawValue>::deserialize(d)?;
		let digits = raw.get().strip_prefix('-').unwrap_or(raw.get());
		if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
			return Err(de::Error::custom(
				"use a whole number of rounds, at least 1",
			));
		}
		Ok(Self(raw))
	}
}

impl RoundCount {
	pub fn digits(&self) -> &str {
		self.0.get()
	}
	pub(super) fn positive(&self) -> bool {
		self.digits() != "0" && !self.digits().starts_with('-')
	}
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ring {
	pub order: Vec<String>,
	pub rounds: RoundCount,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Mesh {
	pub members: Vec<String>,
	pub pairs: Option<Vec<Pair>>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Board {
	pub members: Vec<String>,
	pub wake: Wake,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Substitute {
	pub r#in: Box<Shape>,
	pub replace: String,
	pub with: Box<Shape>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Loop {
	pub body: Box<Shape>,
	pub rounds: RoundCount,
}

// Read the operator and its reason in either order without buffering a
// subtree or dropping duplicate keys. Derive the schema from the same list.
macro_rules! shapes {
    ($($op:ident($key:ident: $ty:ty)),+) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum Operator { $($op),+ }

        impl Operator {
            pub fn name(self) -> &'static str {
                match self { $(Self::$op => stringify!($key).trim_start_matches("r#")),+ }
            }
        }

        #[derive(Clone, Debug, Serialize, JsonSchema)]
        #[serde(untagged, deny_unknown_fields)]
        pub enum Shape { $($op { $key: $ty, #[schemars(length(min = 1, max = 500))] why: String }),+ }
        impl Shape {
            pub fn operator(&self) -> Operator {
                match self { $(Self::$op { .. } => Operator::$op),+ }
            }
            pub fn why(&self) -> &str {
                match self { $(Self::$op { why, .. } => why),+ }
            }
        }
        impl<'de> Deserialize<'de> for Shape {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                struct Visitor;
                impl<'de> de::Visitor<'de> for Visitor {
                    type Value = Shape;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("one shape or composition and its why")
                    }
                    fn visit_map<M: de::MapAccess<'de>>(self, mut map: M) -> Result<Shape,M::Error> {
                        enum Body { $($op($ty)),+ }
                        let mut body = None;
                        let mut reason = None;
                        #[derive(Deserialize)]
                        #[serde(field_identifier, rename_all = "snake_case")]
                        enum Key { Why, $($op),+ }
                        while let Some(key) = map.next_key::<Key>()? {
                            match key {
                                Key::Why if reason.is_none() => reason = Some(map.next_value()?),
                                Key::Why => return Err(de::Error::duplicate_field("why")),
                                $(Key::$op if body.is_none() => body = Some(Body::$op(map.next_value()?)),)+
                                $(Key::$op)|+ => return Err(de::Error::custom("use exactly one shape or composition per object")),
                            }
                        }
                        let why = reason.ok_or_else(|| de::Error::missing_field("why"))?;
                        match body {
                            $(Some(Body::$op(value)) => Ok(Shape::$op { $key: value, why }),)+
                            None => Err(de::Error::custom("add a shape or composition beside why")),
                        }
                    }
                }
                d.deserialize_map(Visitor)
            }
        }
    }
}

shapes!(One(one: String), Chain(chain: Vec<String>), Star(star: Star), Tree(tree: Tree),
        Ring(ring: Ring), Mesh(mesh: Mesh), Board(board: Board), Series(series: [Box<Shape>; 2]),
        Parallel(parallel: [Box<Shape>; 2]), Substitute(substitute: Substitute),
        Loop(r#loop: Loop), Overlay(overlay: [Box<Shape>; 2]));
