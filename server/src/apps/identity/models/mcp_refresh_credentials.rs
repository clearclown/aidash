//! Rotating refresh tokens of MCP client sessions (#1207). Each token names
//! its successor once used, so a replayed token is told apart from a lost
//! response.
use reinhardt::db::associations::ForeignKeyField;
use reinhardt::model;
use serde::{Deserialize, Serialize};
#[model(app_label = "identity", table_name = "mcp_refresh_credentials")]
#[derive(Serialize, Deserialize)]
pub struct McpRefreshCredential {
	#[field(primary_key = true)]
	pub token_hash: super::byte_key::ByteKey,
	#[rel(
		foreign_key,
		db_constraint = "mcp_refresh_credentials_session_id_fkey",
		db_index = false,
		on_delete = Cascade
	)]
	pub session: ForeignKeyField<crate::apps::identity::models::DashboardSession>,
	#[field(null = true)]
	pub successor_hash: Option<Vec<u8>>,
	#[field]
	pub created_at: chrono::DateTime<chrono::Utc>,
}
