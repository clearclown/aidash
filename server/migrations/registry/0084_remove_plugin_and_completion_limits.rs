// reinhardt-migration-source: 1
// Raw SQL is DDL only: PostgreSQL validation function bodies have no typed operation.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0084_remove_plugin_and_completion_limits", "registry")
		.add_dependency("registry", "0083_keyless_openai_compatible")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0084_remove_plugin_and_completion_limits.sql").into(),
			reverse_sql: Some(
				include_str!("sql/backward/0084_remove_plugin_and_completion_limits.sql").into(),
			),
		})
}
