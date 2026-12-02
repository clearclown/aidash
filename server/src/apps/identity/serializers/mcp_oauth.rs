//! Wire forms of the MCP client authorization server (#1207).
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// `GET /oauth/authorize` (RFC 6749 section 4.1.1, PKCE, RFC 8707).
#[derive(Deserialize, JsonSchema)]
pub(crate) struct AuthorizeQuery {
	pub response_type: String,
	pub client_id: String,
	pub redirect_uri: String,
	pub code_challenge: String,
	pub code_challenge_method: Option<String>,
	pub state: Option<String>,
	pub resource: Option<String>,
	/// Accepted and ignored: a token always carries the person's authority.
	#[allow(dead_code)]
	pub scope: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct ConsentQuery {
	pub request: Uuid,
}

#[derive(Deserialize, JsonSchema)]
pub(crate) struct Consent {
	pub request: Uuid,
	pub csrf: String,
	/// `allow` or `deny`.
	pub decision: String,
}

/// `POST /oauth/token`, form-encoded.
#[derive(Deserialize, JsonSchema)]
pub(crate) struct TokenRequest {
	pub grant_type: String,
	pub code: Option<String>,
	pub code_verifier: Option<String>,
	pub redirect_uri: Option<String>,
	pub client_id: Option<String>,
	pub refresh_token: Option<String>,
	pub resource: Option<String>,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct Tokens {
	pub access_token: String,
	pub token_type: &'static str,
	pub expires_in: i64,
	pub refresh_token: String,
}

impl Tokens {
	pub(crate) fn bearer(access_token: String, refresh_token: String, expires_in: i64) -> Self {
		Self {
			access_token,
			token_type: "Bearer",
			expires_in,
			refresh_token,
		}
	}
}

/// `POST /oauth/revoke`, form-encoded (RFC 7009).
#[derive(Deserialize, JsonSchema)]
pub(crate) struct RevocationRequest {
	pub token: String,
	#[allow(dead_code)]
	pub token_type_hint: Option<String>,
	#[allow(dead_code)]
	pub client_id: Option<String>,
}

/// `GET /.well-known/oauth-authorization-server` (RFC 8414).
#[derive(Serialize, JsonSchema)]
pub(crate) struct AuthorizationServerMetadata {
	pub issuer: String,
	pub authorization_endpoint: String,
	pub token_endpoint: String,
	pub revocation_endpoint: String,
	pub response_types_supported: Vec<String>,
	pub response_modes_supported: Vec<String>,
	pub grant_types_supported: Vec<String>,
	pub code_challenge_methods_supported: Vec<String>,
	pub token_endpoint_auth_methods_supported: Vec<String>,
	pub revocation_endpoint_auth_methods_supported: Vec<String>,
	pub client_id_metadata_document_supported: bool,
	pub authorization_response_iss_parameter_supported: bool,
}

/// `GET /.well-known/oauth-protected-resource/mcp` (RFC 9728).
#[derive(Serialize, JsonSchema)]
pub(crate) struct ProtectedResourceMetadata {
	pub resource: String,
	pub authorization_servers: Vec<String>,
	pub bearer_methods_supported: Vec<String>,
	pub resource_name: String,
}

/// The client that holds an MCP session.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub(crate) struct McpClient {
	pub client_id: String,
	pub client_name: String,
}

crate::native_record!(McpClient {
	client_id,
	client_name
});

/// One MCP client in the person's list (`GET /api/mcp-clients`).
#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub(crate) struct AuthorizedClient {
	/// Pass to `DELETE /api/mcp-clients/{id}` to revoke it.
	pub id: Uuid,
	pub client_id: String,
	pub client_name: String,
	pub created_at: DateTime<Utc>,
	pub last_used_at: DateTime<Utc>,
	pub expires_at: DateTime<Utc>,
}

crate::native_record!(AuthorizedClient {
	id,
	client_id,
	client_name,
	created_at,
	last_used_at,
	expires_at
});
