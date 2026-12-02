// reinhardt-migration-source: 1
//! Admit the `drive_copy` tool and its default binding (#1168 decision 21).
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0204_drive_copy_contract", "execution")
		.add_dependency("execution", "0203_tus_upload_model_state")
		.database_only(true)
		.atomic(true)
		// Reinhardt has no typed operation for PostgreSQL validation function bodies.
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0204_drive_copy_contract.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0204_drive_copy_contract.sql").into()),
		})
}
