// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0236_task_layer_fold_state", "execution")
        .add_dependency("execution", "0235_task_layer_fold")
        .atomic(true)
        .state_only(true)
        // The ORM represents each immutable version reference as a nullable UUID.
        // Keep the composite tenant and Space foreign keys in PostgreSQL.
		.add_operation(Operation::DropConstraintDefinition {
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
		.add_operation(Operation::DropConstraintDefinition {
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
		.add_operation(Operation::DropConstraintDefinition {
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
		.add_operation(Operation::DropConstraintDefinition {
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
