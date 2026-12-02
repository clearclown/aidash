// reinhardt-migration-source: 1
// Browser Handover screens (ADR 0163): a Preview row of kind `handover` names
// its human request and the Pod port the gateway forwards to, and the human
// request kind list gains BROWSER_HANDOVER. 0186 records the model state.
// The migration source parser reads constraint expressions as string literals.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0185_handover_previews", "execution")
		.add_dependency("execution", "0172_artifact_file_retention")
		.atomic(true)
		.database_only(true)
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
		// The Pod's address as the Runner last reported it; each ticket refreshes it.
		.add_operation(Operation::AddColumn {
			table: "core_previews".into(),
			column: ColumnDefinition::new("pod_host", FieldType::Text),
			mysql_options: None,
		})
		// One screen row per request, reused by every ticket of that request.
		.add_operation(Operation::CreateIndex {
			table: "core_previews".into(),
			columns: vec!["handover_request_id".into()],
			unique: true,
			index_type: Some(IndexType::BTree),
			where_clause: None,
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
		.add_operation(Operation::DropConstraintDefinition {
			table: "core_previews".into(),
			constraint: Constraint::Check {
				name: "core_previews_viewable".into(),
				expression: "(kind = 'file' AND area_id IS NOT NULL AND file_id IS NOT NULL AND live_preview_id IS NULL) OR (kind = 'live' AND live_preview_id IS NOT NULL AND area_id IS NULL AND file_id IS NULL)".into(),
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "core_previews".into(),
			constraint: Constraint::Check {
				name: "core_previews_viewable".into(),
				expression: "(kind = 'file' AND area_id IS NOT NULL AND file_id IS NOT NULL AND live_preview_id IS NULL AND handover_request_id IS NULL) OR (kind = 'live' AND live_preview_id IS NOT NULL AND area_id IS NULL AND file_id IS NULL AND handover_request_id IS NULL) OR (kind = 'handover' AND handover_request_id IS NOT NULL AND target_port IS NOT NULL AND pod_host IS NOT NULL AND area_id IS NULL AND file_id IS NULL AND live_preview_id IS NULL)".into(),
			},
		})
		.add_operation(Operation::DropConstraintDefinition {
			table: "human_requests".into(),
			constraint: Constraint::Check {
				name: "human_requests_kind_check".into(),
				expression: "kind IN ('QUESTION','APPROVAL_REQUIRED','CONFIRMATION','INFORMATION_REQUEST','MCP_ELICITATION','MCP_CONNECTION','SETTING_REQUEST')".into(),
			},
		})
		.add_operation(Operation::AddConstraintDefinition {
			table: "human_requests".into(),
			constraint: Constraint::Check {
				name: "human_requests_kind_check".into(),
				expression: "kind IN ('QUESTION','APPROVAL_REQUIRED','CONFIRMATION','INFORMATION_REQUEST','MCP_ELICITATION','MCP_CONNECTION','SETTING_REQUEST','BROWSER_HANDOVER')".into(),
			},
		})
}
