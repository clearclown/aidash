//! Extracted Reference Document text, private to the owning knowledge row and
//! kept apart from it so a table of contents never loads it (#624).
use reinhardt::model;
use serde::{Deserialize, Serialize};

#[model(app_label = "registry", table_name = "agent_knowledge_texts")]
#[derive(Serialize, Deserialize)]
pub struct AgentKnowledgeText {
	#[field(primary_key = true, field_type = "text")]
	pub tenant: String,
	#[field(primary_key = true, field_type = "text", db_column = "agent_id")]
	pub agent_key: String,
	#[field(primary_key = true, field_type = "text")]
	pub agent_version: String,
	#[field(primary_key = true, auto_increment = false)]
	pub document_index: i32,
	#[field]
	pub size: i64,
	#[field(field_type = "text")]
	pub sha256: String,
	#[field]
	pub bytes: Vec<u8>,
}
