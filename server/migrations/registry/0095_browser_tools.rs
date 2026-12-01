// reinhardt-migration-source: 1
// Raw SQL is DDL only: PostgreSQL validation function bodies have no typed operation.
// Admit the Agent Browser's built-in tools (#1181, ADR 0163).
use reinhardt::db::migrations::prelude::*;
pub(super) fn migration() -> Migration {
	Migration::new("0095_browser_tools", "registry")
		.add_dependency("registry", "0087_configurator_scratch_tool")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0095_browser_tools.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0095_browser_tools.sql").into()),
		})
}
