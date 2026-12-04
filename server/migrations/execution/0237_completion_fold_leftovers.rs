// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;
pub(super) fn migration() -> Migration {
	Migration::new("0237_completion_fold_leftovers", "execution")
		.add_dependency("execution", "0236_task_layer_fold_state")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("retained_version_id", FieldType::Uuid),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("retained_bytes", FieldType::BigInteger),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("result_parked", FieldType::Boolean),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("completion_sequence", FieldType::BigInteger),
			mysql_options: None,
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "execution_task_layers".into(),
			constraint: Constraint::ForeignKey {
				name: "task_layer_retained_version_fk".into(),
				columns: vec![
					"tenant".into(),
					"scratch_space_id".into(),
					"retained_version_id".into(),
				],
				referenced_table: "execution_space_base_versions".into(),
				referenced_columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
				on_delete: ForeignKeyAction::NoAction,
				on_update: ForeignKeyAction::NoAction,
				deferrable: None,
			},
		})
		.add_operation(Operation::DropConstraintDefinition {
			table: "execution_task_layers".into(),
			constraint: Constraint::Check {
				name: "execution_task_layers_valid".into(),
				expression: "storage_bytes > 0 AND task_generation > 0".into(),
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "execution_task_layers".into(),
			constraint: Constraint::Check {
				name: "execution_task_layers_valid".into(),
				expression: "storage_bytes >= 0 AND task_generation > 0 AND (retained_bytes IS NULL OR retained_bytes >= 0)".into(),
			},
		})
}
