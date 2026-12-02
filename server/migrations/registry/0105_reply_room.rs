// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0105_reply_room", "registry")
		.add_dependency("registry", "0104_reference_document_text_state")
		.add_operation(Operation::DropColumn {
			table: "agent_test_limits".into(),
			column: "max_output_tokens".into(),
			old_definition: Some(
				ColumnDefinition::new("max_output_tokens", FieldType::Integer)
					.with_not_null(true)
					.with_default(Some("2048".into())),
			),
		})
		.add_operation(Operation::DropColumn {
			table: "agent_test_limits".into(),
			column: "max_total_tokens".into(),
			old_definition: Some(
				ColumnDefinition::new("max_total_tokens", FieldType::Integer)
					.with_not_null(true)
					.with_default(Some("32768".into())),
			),
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "registry".into(),
			constraint: Constraint::Check {
				name: "registry_model_output_spec".into(),
				expression: "kind <> 'model' OR (NOT ((metadata -> 'config') ? 'max_output_tokens') AND COALESCE(metadata #> '{config,provider_max_output_tokens}', 'null'::jsonb) <> 'null'::jsonb)".into(),
			},
		})
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0105_reply_room.sql").into(),
			reverse_sql: Some(include_str!("sql/forward/0082_thread_source_scope.sql").into()),
		})
		.atomic(true)
}
