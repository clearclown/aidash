// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0063_deletion_marks", "knowledge")
		.add_dependency("knowledge", "0062_thread_index_fallback")
		.add_operation(Operation::AddColumn {
			table: "memory_units".into(),
			column: ColumnDefinition::new("deletion_marks", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_units".into(),
			column: ColumnDefinition::new("removed_by", FieldType::Text),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_units".into(),
			column: ColumnDefinition::new("deleted_quote", FieldType::Text),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_run_reads".into(),
			column: ColumnDefinition::new("source_references", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_run_read_gates".into(),
			column: ColumnDefinition::new("deletion_notices", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_remote_read_gates".into(),
			column: ColumnDefinition::new("deletion_notices", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_run_reads".into(),
			column: ColumnDefinition::new("deletion_causes", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_remote_reads".into(),
			column: ColumnDefinition::new("deletion_causes", FieldType::Jsonb),
			mysql_options: None,
		})
		.atomic(true)
}
