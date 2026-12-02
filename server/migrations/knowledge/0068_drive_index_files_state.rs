// reinhardt-migration-source: 1
//! The ORM schema of `drive_index_files`; the table, its key and its Tenant
//! fence are installed by the database-only 0064.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0068_drive_index_files_state", "knowledge")
		.add_dependency("knowledge", "0067_drive_index_files")
		.state_only(true)
		.add_operation(Operation::CreateTable {
			name: "drive_index_files".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("embedding_key", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("reason", FieldType::Text).with_not_null(false),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
