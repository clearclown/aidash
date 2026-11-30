// reinhardt-migration-source: 1
//! Admit the `drive_copy` tool and its default binding (#1168 decision 21).
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0185_drive_copy_contract", "execution")
		.add_dependency("execution", "0184_retire_area_holds")
		.database_only(true)
		.atomic(true)
		// Reinhardt has no typed operation for PostgreSQL validation function bodies.
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0185_drive_copy_contract.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0185_drive_copy_contract.sql").into()),
		})
}
