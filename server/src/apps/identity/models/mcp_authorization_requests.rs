//! Pending MCP client authorization requests (#1207): from the client's
//! authorization request through the person's consent to the code exchange.
use reinhardt::db::associations::ForeignKeyField;
use reinhardt::model;
use serde::{Deserialize, Serialize};
#[model(app_label = "identity", table_name = "mcp_authorization_requests")]
#[derive(Serialize, Deserialize)]
pub struct McpAuthorizationRequest {
	#[field(primary_key = true)]
	pub id: uuid::Uuid,
	/// The HTTPS URL of the client's metadata document.
	#[field(field_type = "text")]
	pub client_id: String,
	#[field(field_type = "text")]
	pub client_name: String,
	#[field(field_type = "text")]
	pub redirect_uri: String,
	/// The client's opaque `state`, returned unchanged with the code.
	#[field(field_type = "text", null = true)]
	pub state: Option<String>,
	/// The S256 PKCE challenge.
	#[field(field_type = "text")]
	pub challenge: String,
	/// The `/mcp` resource URL the token will be bound to.
	#[field(field_type = "text")]
	pub resource: String,
	#[field(field_type = "text")]
	pub origin: String,
	#[rel(
		foreign_key,
		db_constraint = "mcp_authorization_requests_browser_session_id_fkey",
		db_index = false,
		null = true,
		on_delete = Cascade
	)]
	pub browser_session: ForeignKeyField<crate::apps::identity::models::DashboardSession>,
	#[field(null = true, unique = true)]
	pub code_hash: Option<Vec<u8>>,
	#[field]
	pub expires_at: chrono::DateTime<chrono::Utc>,
}
