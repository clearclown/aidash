// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0240_completion_attachment_limits", "execution")
		.add_dependency("execution", "0239_merge_topology_and_task_layers")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "core_capacity_limits".into(),
			column: ColumnDefinition::new("completion_attachment_files", FieldType::BigInteger),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "core_capacity_limits".into(),
			column: ColumnDefinition::new("completion_attachment_bytes", FieldType::BigInteger),
			mysql_options: None,
		})
}
