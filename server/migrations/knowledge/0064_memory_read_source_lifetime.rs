// reinhardt-migration-source: 1
// A Run owns the references it read, independently of the Unit's physical
// lifetime. The delivery transaction still locks the Unit before recording it.
// The logical migration state removed this foreign key in knowledge/0023.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0064_memory_read_source_lifetime", "knowledge")
		.add_dependency("knowledge", "0063_deletion_marks")
		.database_only(true)
		.add_operation(Operation::DropConstraintDefinition {
			table: "memory_run_reads".into(),
			constraint: Constraint::ForeignKey {
				name: "memory_read_unit".into(),
				columns: vec!["tenant".into(), "unit_id".into()],
				referenced_table: "memory_units".into(),
				referenced_columns: vec!["tenant".into(), "id".into()],
				on_delete: ForeignKeyAction::Restrict,
				on_update: ForeignKeyAction::Restrict,
				deferrable: None,
			},
		})
		.atomic(true)
}
