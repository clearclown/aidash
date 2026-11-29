// reinhardt-migration-source: 1
// MCP clients sign in to `/mcp` through the Deployment's own authorization
// server on Dedicated and Self-hosted Deployments (#1207, ADR 0166). An MCP
// session is a native `dashboard_sessions` row like a Desktop session;
// `mcp_sessions` names the client holding it, `mcp_refresh_credentials` keeps
// its rotating refresh tokens, and `mcp_authorization_requests` holds an
// authorization from the client's request to the code exchange.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0118_mcp_client_sign_in", "identity")
		.add_dependency("identity", "0115_suspension_resume_refusal")
		.atomic(true)
		.add_operation(Operation::CreateTable {
			name: "mcp_authorization_requests".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_primary_key(true)
					.with_not_null(true),
				ColumnDefinition::new("client_id", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("client_name", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("redirect_uri", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("challenge", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("resource", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("origin", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("browser_session_id", FieldType::Uuid).with_not_null(false),
				ColumnDefinition::new("code_hash", FieldType::Binary)
					.with_not_null(false)
					.with_unique(true),
				ColumnDefinition::new("expires_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![Constraint::ForeignKey {
				name: "mcp_authorization_requests_browser_session_id_fkey".into(),
				columns: vec!["browser_session_id".into()],
				referenced_table: "dashboard_sessions".into(),
				referenced_columns: vec!["id".into()],
				on_delete: ForeignKeyAction::Cascade,
				on_update: ForeignKeyAction::NoAction,
				deferrable: None,
			}],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "mcp_sessions".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_primary_key(true)
					.with_not_null(true),
				ColumnDefinition::new("session_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("client_id", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("client_name", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("created_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![Constraint::ForeignKey {
                name: "mcp_sessions_session_id_fkey".into(),
                columns: vec!["session_id".into()],
                referenced_table: "dashboard_sessions".into(),
                referenced_columns: vec!["id".into()],
                on_delete: ForeignKeyAction::Cascade,
                on_update: ForeignKeyAction::NoAction,
                deferrable: None,
            }],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "mcp_refresh_credentials".into(),
			columns: vec![
				ColumnDefinition::new("token_hash", FieldType::Binary)
					.with_primary_key(true)
					.with_not_null(true),
				ColumnDefinition::new("session_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("successor_hash", FieldType::Binary).with_not_null(false),
				ColumnDefinition::new("created_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![Constraint::ForeignKey {
                name: "mcp_refresh_credentials_session_id_fkey".into(),
                columns: vec!["session_id".into()],
                referenced_table: "dashboard_sessions".into(),
                referenced_columns: vec!["id".into()],
                on_delete: ForeignKeyAction::Cascade,
                on_update: ForeignKeyAction::NoAction,
                deferrable: None,
            }],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		// The person's client list and revocation look sessions up by id.
		.add_operation(Operation::CreateIndex {
			table: "mcp_refresh_credentials".into(),
			columns: vec!["session_id".into()],
			unique: false,
			index_type: None,
			where_clause: None,
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
}
