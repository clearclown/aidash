// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0220_drive_read_dependencies", "execution")
		.add_dependency("execution", "0208_dependency_outages_state")
		.atomic(true)
		.database_only(true)
		.add_operation(Operation::CreateTable {
			name: "drive_read_dependencies".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid).with_not_null(true).with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("run_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("drive_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("version", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("path", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("prefix", FieldType::Boolean).with_not_null(true),
				ColumnDefinition::new("observation_hash", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("members", FieldType::Jsonb).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "drive_read_dependencies_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::Unique { name: "drive_read_dependencies_key".into(), columns: vec!["tenant".into(), "run_id".into(), "observation_hash".into()] },
				Constraint::ForeignKey { name: "drive_read_dependencies_run_id_fk".into(), columns: vec!["tenant".into(), "run_id".into()], referenced_table: "task_executions".into(), referenced_columns: vec!["tenant".into(), "id".into()], on_delete: ForeignKeyAction::Cascade, on_update: ForeignKeyAction::NoAction, deferrable: None },
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "drive_snapshot_pins".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid).with_not_null(true).with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("run_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("drive_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("version", FieldType::BigInteger).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "drive_snapshot_pins_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::Unique { name: "drive_snapshot_pins_key".into(), columns: vec!["tenant".into(), "run_id".into(), "drive_id".into()] },
				Constraint::ForeignKey { name: "drive_snapshot_pins_drive_id_fk".into(), columns: vec!["tenant".into(), "drive_id".into()], referenced_table: "drives".into(), referenced_columns: vec!["tenant".into(), "id".into()], on_delete: ForeignKeyAction::Cascade, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::ForeignKey { name: "drive_snapshot_pins_run_id_fk".into(), columns: vec!["tenant".into(), "run_id".into()], referenced_table: "task_executions".into(), referenced_columns: vec!["tenant".into(), "id".into()], on_delete: ForeignKeyAction::Cascade, on_update: ForeignKeyAction::NoAction, deferrable: None },
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "drive_csv_keys".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid).with_not_null(true).with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("drive_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("path", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("key_column", FieldType::Text).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "drive_csv_keys_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::Unique { name: "drive_csv_keys_key".into(), columns: vec!["tenant".into(), "drive_id".into(), "path".into()] },
				Constraint::ForeignKey { name: "drive_csv_keys_drive_id_fk".into(), columns: vec!["tenant".into(), "drive_id".into()], referenced_table: "drives".into(), referenced_columns: vec!["tenant".into(), "id".into()], on_delete: ForeignKeyAction::Cascade, on_update: ForeignKeyAction::NoAction, deferrable: None },
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		// Reinhardt has no operation for forced PostgreSQL row-level security.
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0220_drive_read_dependencies.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0220_drive_read_dependencies.sql").into()),
		})
}
