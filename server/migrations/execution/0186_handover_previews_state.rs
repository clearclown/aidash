// reinhardt-migration-source: 1
// Model state of 0185: the two Preview columns and the BROWSER_HANDOVER kind.
use reinhardt::db::migrations::prelude::*;

fn kinds(handover: bool) -> Vec<ModelEnumValue> {
	let mut values = vec![
		"APPROVAL_REQUIRED",
		"CONFIRMATION",
		"INFORMATION_REQUEST",
		"MCP_CONNECTION",
		"MCP_ELICITATION",
		"QUESTION",
		"SETTING_REQUEST",
	];
	if handover {
		values.insert(1, "BROWSER_HANDOVER");
	}
	values
		.into_iter()
		.map(|value| ModelEnumValue::String(value.into()))
		.collect()
}

fn domain(handover: bool) -> Constraint {
	Constraint::EnumDomain {
		name: "human_requests_kind_model_enum_check".into(),
		column: "kind".into(),
		domain: FieldDomain::Enum {
			repr: ModelEnumRepr::String,
			values: kinds(handover),
		},
	}
}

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
			constraint: domain(false),
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "human_requests".into(),
			constraint: domain(true),
		})
}
