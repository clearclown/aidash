// reinhardt-migration-source: 1
// Preserve consent history on reversal.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0119_model_approval_scope", "identity")
		.add_dependency("identity", "0118_mcp_client_sign_in")
		.atomic(true)
		.database_only(true)
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0119_model_approval_scope.sql").to_owned(),
			reverse_sql: Some("SELECT 1;\n".to_owned()),
		})
}
