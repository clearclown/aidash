// reinhardt-migration-source: 1
// Extracted Reference Document text lives beside its knowledge row, so a Run
// that sends only the table of contents never reads it (#624, #1168).
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0103_reference_document_texts", "registry")
		.database_only(true)
		.add_dependency("registry", "0102_thread_target_kind_state")
		.add_dependency("identity", "0028_tenancy_policy_functions")
		.add_operation(Operation::CreateTable {
			name: "agent_knowledge_texts".into(),
			columns: vec![
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("agent_id", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("agent_version", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("document_index", FieldType::Integer).with_not_null(true),
				ColumnDefinition::new("size", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("sha256", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("bytes", FieldType::Bytea).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "agent_knowledge_texts_tenant_root_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::PrimaryKey { name: "agent_knowledge_texts_pkey".into(), columns: vec!["tenant".into(), "agent_id".into(), "agent_version".into(), "document_index".into()] },
				Constraint::ForeignKey { name: "agent_knowledge_texts_parent_fkey".into(), columns: vec!["tenant".into(), "agent_id".into(), "agent_version".into()], referenced_table: "agent_knowledge".into(), referenced_columns: vec!["tenant".into(), "agent_id".into(), "agent_version".into()], on_delete: ForeignKeyAction::Cascade, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::Check { name: "agent_knowledge_texts_metadata".into(), expression: "document_index >= 0 AND size = octet_length(bytes) AND sha256 ~ '^[0-9a-f]{64}$'".into() },
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		// A Reference Document sent as an upload: its original and the state of
		// its extraction (#1168 decisions 7, 16).
		.add_operation(Operation::CreateTable {
			name: "agent_knowledge_extractions".into(),
			columns: vec![
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("agent_id", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("agent_version", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("document_index", FieldType::Integer).with_not_null(true),
				ColumnDefinition::new("object_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("original_sha256", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("original_size", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("media_type", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("reason", FieldType::Text),
				ColumnDefinition::new("details", FieldType::Jsonb).with_not_null(true),
				ColumnDefinition::new("text_size", FieldType::BigInteger),
				ColumnDefinition::new("text_sha256", FieldType::Text),
				ColumnDefinition::new("claimed_until", FieldType::TimestampTz),
				ColumnDefinition::new("waits", FieldType::Integer).with_not_null(true),
				ColumnDefinition::new("retry_at", FieldType::TimestampTz),
				ColumnDefinition::new("updated_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "agent_knowledge_extractions_tenant_root_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::PrimaryKey { name: "agent_knowledge_extractions_pkey".into(), columns: vec!["tenant".into(), "agent_id".into(), "agent_version".into(), "document_index".into()] },
				Constraint::ForeignKey { name: "agent_knowledge_extractions_parent_fkey".into(), columns: vec!["tenant".into(), "agent_id".into(), "agent_version".into()], referenced_table: "agent_knowledge".into(), referenced_columns: vec!["tenant".into(), "agent_id".into(), "agent_version".into()], on_delete: ForeignKeyAction::Cascade, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::Check { name: "agent_knowledge_extractions_metadata".into(), expression: "document_index >= 0 AND original_size > 0 AND original_sha256 ~ '^[0-9a-f]{64}$' AND state IN ('extracting', 'ready', 'failed', 'cancelled') AND waits >= 0 AND (text_sha256 IS NULL OR text_sha256 ~ '^[0-9a-f]{64}$') AND (text_size IS NULL OR text_size >= 0)".into() },
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		// Reclamation looks an object up by id; the worker finds work by state.
		.add_operation(Operation::CreateIndex {
			table: "agent_knowledge_extractions".into(),
			columns: vec!["object_id".into()],
			unique: false,
			index_type: Some(IndexType::BTree),
			where_clause: None,
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
		// Reinhardt has no row policy operations (reinhardt-web#6770).
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0103_reference_document_texts_row_level_security.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0103_reference_document_texts_row_level_security.sql").into()),
		})
		.atomic(true)
}
