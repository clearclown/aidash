// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;
pub(super) fn migration() -> Migration {
	Migration::new("0235_task_layer_fold", "execution")
		.add_dependency("execution", "0226_task_execution_pod_state")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("space_ancestor_id", FieldType::Uuid),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("result_version_id", FieldType::Uuid),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("last_stint_id", FieldType::Uuid),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("cleanup_receipt", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("patch_version_id", FieldType::Uuid),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("boot_patch", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("inherited_version_id", FieldType::Uuid),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("inherited_snapshot", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("pruned_generation", FieldType::BigInteger),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("prune_retry_at", FieldType::TimestampTz),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "execution_task_layers".into(),
			column: ColumnDefinition::new("stint_notices", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "execution_task_layers".into(),
			constraint: Constraint::ForeignKey {
				name: "task_layer_space_ancestor_fk".into(),
				columns: vec![
					"tenant".into(),
					"scratch_space_id".into(),
					"space_ancestor_id".into(),
				],
				referenced_table: "execution_space_base_versions".into(),
				referenced_columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
				on_delete: ForeignKeyAction::NoAction,
				on_update: ForeignKeyAction::NoAction,
				deferrable: None,
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "execution_task_layers".into(),
			constraint: Constraint::ForeignKey {
				name: "task_layer_result_version_fk".into(),
				columns: vec![
					"tenant".into(),
					"scratch_space_id".into(),
					"result_version_id".into(),
				],
				referenced_table: "execution_space_base_versions".into(),
				referenced_columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
				on_delete: ForeignKeyAction::NoAction,
				on_update: ForeignKeyAction::NoAction,
				deferrable: None,
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "execution_task_layers".into(),
			constraint: Constraint::ForeignKey {
				name: "task_layer_patch_version_fk".into(),
				columns: vec![
					"tenant".into(),
					"scratch_space_id".into(),
					"patch_version_id".into(),
				],
				referenced_table: "execution_space_base_versions".into(),
				referenced_columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
				on_delete: ForeignKeyAction::NoAction,
				on_update: ForeignKeyAction::NoAction,
				deferrable: None,
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "execution_task_layers".into(),
			constraint: Constraint::ForeignKey {
				name: "task_layer_inherited_version_fk".into(),
				columns: vec![
					"tenant".into(),
					"scratch_space_id".into(),
					"inherited_version_id".into(),
				],
				referenced_table: "execution_space_base_versions".into(),
				referenced_columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
				on_delete: ForeignKeyAction::NoAction,
				on_update: ForeignKeyAction::NoAction,
				deferrable: None,
			},
		})
}
