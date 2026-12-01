// reinhardt-migration-source: 1
// PostgreSQL row-level policies have no typed Reinhardt migration operation.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0125_site_signins_rls", "identity")
		.add_dependency("identity", "0124_site_signins")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0125_site_signins_rls.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0125_site_signins_rls.sql").into()),
		})
}
