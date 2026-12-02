// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0132_conductor_model", "identity")
		.add_dependency("identity", "0131_thread_card_defaults")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "tenants".into(),
			column: ColumnDefinition::new("conductor_model", FieldType::Jsonb),
			mysql_options: None,
		})
		.add_operation(Operation::DropConstraintDefinition {
			table: "authorization_execution".into(),
			constraint: Constraint::Check {
				name: "authorization_execution_subject_chain_check".into(),
				expression: "((cardinality(subject_chain) >= 2) AND (cardinality(subject_chain) <= 32))".into(),
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "authorization_execution".into(),
			constraint: Constraint::Check {
				name: "authorization_execution_subject_chain_check".into(),
				expression: "cardinality(subject_chain) BETWEEN 2 AND 32 OR subject_chain = ARRAY[root_subject]".into(),
			},
		})
		.add_operation(Operation::DropConstraintDefinition {
			table: "authorization_task_origins".into(),
			constraint: Constraint::Check {
				name: "authorization_task_origins_subject_chain_check".into(),
				expression: "((cardinality(subject_chain) >= 2) AND (cardinality(subject_chain) <= 32))".into(),
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "authorization_task_origins".into(),
			constraint: Constraint::Check {
				name: "authorization_task_origins_subject_chain_check".into(),
				expression: "cardinality(subject_chain) BETWEEN 2 AND 32 OR subject_chain = ARRAY[root_subject]".into(),
			},
		})
}
