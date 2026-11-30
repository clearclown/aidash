// reinhardt-migration-source: 1
// ModelConfig fields missing from registry_model_config (#1242): `wire_api`
// (ADR 0103), `reasoning_passback` (#942) and `provider_max_output_tokens`.
// Registry validation already admits them, so PostgreSQL refused such models
// with a CheckViolation. Extending the key allowlist of the CURRENT catalog
// definition is a catalog-driven CHECK edit with no typed Reinhardt operation,
// so only that DDL lives in SQL assets. The value checks are typed operations.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0087_model_config_keys", "registry")
		.add_dependency("registry", "0083_keyless_openai_compatible")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0087_model_config_keys.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0087_model_config_keys.sql").into()),
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "registry".into(),
			constraint: Constraint::Check {
				name: "registry_model_wire_api".into(),
				expression: "kind <> 'model' OR COALESCE(metadata #> '{config,wire_api}', 'null'::jsonb) IN ('null'::jsonb, '\"chat\"'::jsonb, '\"responses\"'::jsonb)".into(),
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "registry".into(),
			constraint: Constraint::Check {
				name: "registry_model_reasoning_passback".into(),
				expression: "kind <> 'model' OR COALESCE(jsonb_typeof(metadata #> '{config,reasoning_passback}'), 'null') IN ('null', 'boolean')".into(),
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "registry".into(),
			constraint: Constraint::Check {
				name: "registry_model_provider_max_output_tokens".into(),
				// CASE keeps the numeric cast behind the type and digit checks.
				expression: "kind <> 'model' OR CASE WHEN COALESCE(metadata #> '{config,provider_max_output_tokens}', 'null'::jsonb) = 'null'::jsonb THEN true WHEN jsonb_typeof(metadata #> '{config,provider_max_output_tokens}') = 'number' AND (metadata #>> '{config,provider_max_output_tokens}') ~ '^[1-9][0-9]{0,9}$' THEN (metadata #>> '{config,provider_max_output_tokens}')::numeric <= 4294967295 ELSE false END".into(),
			},
		})
}
