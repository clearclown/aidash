// reinhardt-migration-source: 1
// Mirror the Reference Document text and extraction tables in the ORM model state.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0096_reference_document_text_state", "registry")
		.add_dependency("registry", "0095_reference_document_texts")
		.add_operation(Operation::CreateTable {
			name: "agent_knowledge_texts".into(),
			columns: vec![
				ColumnDefinition::new("agent_id", FieldType::Text)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("agent_version", FieldType::Text)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("bytes", FieldType::Binary).with_not_null(true),
				ColumnDefinition::new("document_index", FieldType::Integer)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("sha256", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("size", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text)
					.with_not_null(true)
					.with_primary_key(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "agent_knowledge_extractions".into(),
			columns: vec![
				ColumnDefinition::new("agent_id", FieldType::Text)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("agent_version", FieldType::Text)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("claimed_until", FieldType::TimestampTz).with_not_null(false),
				ColumnDefinition::new("details", FieldType::Jsonb).with_not_null(true),
				ColumnDefinition::new("document_index", FieldType::Integer)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("media_type", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("object_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("original_sha256", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("original_size", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("reason", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("retry_at", FieldType::TimestampTz).with_not_null(false),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("text_sha256", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("text_size", FieldType::BigInteger).with_not_null(false),
				ColumnDefinition::new("updated_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("waits", FieldType::Integer).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.state_only(true)
		.atomic(true)
}
