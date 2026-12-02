// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	let mut migration = Migration::new("0132_conductor_model", "identity")
		.add_dependency("identity", "0131_thread_card_defaults")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "tenants".into(),
			column: ColumnDefinition::new("conductor_model", FieldType::Jsonb),
			mysql_options: None,
		});
	// A local Conductor's execution, and work originating from it, carry only
	// the requester. Ordinary executions still pin their terminating Agent.
	for (table, name) in [
		(
			"authorization_execution",
			"authorization_execution_subject_chain_check",
		),
		(
			"authorization_task_origins",
			"authorization_task_origins_subject_chain_check",
		),
	] {
		migration = migration.add_operation(Operation::DropConstraintDefinition {
			table:table.into(),constraint:Constraint::Check{name:name.into(),expression:"((cardinality(subject_chain) >= 2) AND (cardinality(subject_chain) <= 32))".into()}
		}).add_operation(Operation::AddConstraintDefinition {
			table:table.into(),constraint:Constraint::Check{name:name.into(),expression:"cardinality(subject_chain) BETWEEN 2 AND 32 OR subject_chain = ARRAY[root_subject]".into()}
		});
	}
	migration
}
