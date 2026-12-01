//! The MCP client each MCP session was issued to (#1207). The session itself
//! is a native `dashboard_sessions` row like a Desktop session; this record
//! says which client holds it, so the person can see and revoke it.
use reinhardt::db::associations::ForeignKeyField;
use reinhardt::model;
use serde::{Deserialize, Serialize};
#[model(app_label = "identity", table_name = "mcp_sessions")]
#[derive(Serialize, Deserialize)]
pub struct McpSession {
	/// Equal to the session's id, so a session has at most one record.
	#[field(primary_key = true)]
	pub id: uuid::Uuid,
	#[rel(
		foreign_key,
		db_constraint = "mcp_sessions_session_id_fkey",
		db_index = false,
		on_delete = Cascade
	)]
	pub session: ForeignKeyField<crate::apps::identity::models::DashboardSession>,
	/// The HTTPS URL of the client's metadata document.
	#[field(field_type = "text")]
	pub client_id: String,
	#[field(field_type = "text")]
	pub client_name: String,
	#[field]
	pub created_at: chrono::DateTime<chrono::Utc>,
}
