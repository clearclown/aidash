// reinhardt-migration-source: 1
// Provider tools require a pinned wire API, which Registry validation already
// admits. Catalog-derived edits to an existing CHECK have no typed Reinhardt
// operation; only that DDL lives in SQL assets. The value check is typed.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0083_model_wire_api", "registry")
		.add_dependency("registry", "0082_thread_source_scope")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0083_model_wire_api.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0083_model_wire_api.sql").into()),
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "registry".into(),
			constraint: Constraint::Check {
				name: "registry_model_wire_api".into(),
				expression: "kind <> 'model' OR COALESCE(metadata #> '{config,wire_api}', 'null'::jsonb) IN ('null'::jsonb, '\"chat\"'::jsonb, '\"responses\"'::jsonb)".into(),
			},
		})
}
