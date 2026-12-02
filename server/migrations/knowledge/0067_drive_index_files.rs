// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

/// The index state of each Drive file's content under an embedding model, so a
/// file that waits for a Runner or is not indexed says why (#1168).
pub(super) fn migration() -> Migration {
	Migration::new("0067_drive_index_files", "knowledge")
		.atomic(true)
		.database_only(true)
		.add_dependency("knowledge", "0066_drive_index_state")
		.add_operation(Operation::CreateTable {
			name: "drive_index_files".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid).with_not_null(true).with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("embedding_key", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("reason", FieldType::Text).with_not_null(false),
			],
			constraints: vec![
				// Every Tenant-owned table references the Tenant root.
				Constraint::ForeignKey { name: "drive_index_files_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::Unique { name: "drive_index_files_content_key".into(), columns: vec!["tenant".into(), "digest".into(), "embedding_key".into()] },
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		// Reinhardt has no operations for forced PostgreSQL row-level security.
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0067_drive_index_files.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0067_drive_index_files.sql").into()),
		})
}
