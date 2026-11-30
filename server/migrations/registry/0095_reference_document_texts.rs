// reinhardt-migration-source: 1
// Extracted Reference Document text lives beside its knowledge row, so a Run
// that sends only the table of contents never reads it (#624, #1168).
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0095_reference_document_texts", "registry")
		.database_only(true)
		.add_dependency("registry", "0094_thread_target_kind_state")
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
		// Reinhardt has no row policy operations (reinhardt-web#6770).
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0095_reference_document_texts_row_level_security.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0095_reference_document_texts_row_level_security.sql").into()),
		})
		.atomic(true)
}
