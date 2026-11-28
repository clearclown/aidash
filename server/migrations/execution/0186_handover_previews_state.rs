// reinhardt-migration-source: 1
// Model state of 0185: the two Preview columns and the BROWSER_HANDOVER kind.
use reinhardt::db::migrations::prelude::*;

// The migration source parser reads each constraint as a literal.
pub(super) fn migration() -> Migration {
	Migration::new("0186_handover_previews_state", "execution")
		.add_dependency("execution", "0185_handover_previews")
		.atomic(true)
		.state_only(true)
		.add_operation(Operation::AddColumn {
			table: "core_previews".into(),
			column: ColumnDefinition::new("handover_request_id", FieldType::Uuid),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "core_previews".into(),
			column: ColumnDefinition::new("target_port", FieldType::Integer),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "core_previews".into(),
			column: ColumnDefinition::new("pod_host", FieldType::Text),
			mysql_options: None,
		})
		.add_operation(Operation::DropConstraintDefinition {
			table: "human_requests".into(),
			constraint: Constraint::EnumDomain {
				name: "human_requests_kind_model_enum_check".into(),
				column: "kind".into(),
				domain: FieldDomain::Enum {
					repr: ModelEnumRepr::String,
					values: vec![
						ModelEnumValue::String("APPROVAL_REQUIRED".into()),
						ModelEnumValue::String("CONFIRMATION".into()),
						ModelEnumValue::String("INFORMATION_REQUEST".into()),
						ModelEnumValue::String("MCP_CONNECTION".into()),
						ModelEnumValue::String("MCP_ELICITATION".into()),
						ModelEnumValue::String("QUESTION".into()),
						ModelEnumValue::String("SETTING_REQUEST".into()),
					],
				},
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "human_requests".into(),
			constraint: Constraint::EnumDomain {
				name: "human_requests_kind_model_enum_check".into(),
				column: "kind".into(),
				domain: FieldDomain::Enum {
					repr: ModelEnumRepr::String,
					values: vec![
						ModelEnumValue::String("APPROVAL_REQUIRED".into()),
						ModelEnumValue::String("BROWSER_HANDOVER".into()),
						ModelEnumValue::String("CONFIRMATION".into()),
						ModelEnumValue::String("INFORMATION_REQUEST".into()),
						ModelEnumValue::String("MCP_CONNECTION".into()),
						ModelEnumValue::String("MCP_ELICITATION".into()),
						ModelEnumValue::String("QUESTION".into()),
						ModelEnumValue::String("SETTING_REQUEST".into()),
					],
				},
			},
		})
}
