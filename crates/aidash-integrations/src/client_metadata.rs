//! Fetches the Client ID Metadata Document an MCP client names as its
//! `client_id` (#1207). The URL comes from an unauthenticated request, so the
//! fetch follows the Keyless rule (ADR 0036): public addresses only unless the
//! Deployment permits the origin, no redirects, no proxy, a short deadline and
//! a size cap.
use crate::{Error, Result, keyless};
use aidash_domain::{identity::mcp_clients::MAX_DOCUMENT_BYTES, keyless::Destination};
use std::time::Duration;

/// How long the whole fetch may take.
pub const DEADLINE: Duration = Duration::from_secs(5);

/// Clients for metadata fetches; build once and share.
pub fn clients() -> Result<keyless::Clients> {
	let direct = reqwest::Client::builder()
		.timeout(DEADLINE)
		.connect_timeout(DEADLINE)
		.redirect(reqwest::redirect::Policy::none())
		.user_agent(crate::USER_AGENT)
		.build()
		.map_err(crate::http_error)?;
	keyless::Clients::new(direct, DEADLINE, DEADLINE)
}

/// Reads the document at `url`, which the caller has already checked with
/// `aidash_domain::identity::mcp_clients::client_id`, through the client that
/// `destination` allows. Refuses a non-200 answer and a body over 64 KiB.
pub async fn fetch(
	clients: &keyless::Clients,
	destination: Destination,
	url: &str,
) -> Result<Vec<u8>> {
	let client = clients.keyless(destination).map_err(|_| {
		Error::Invalid("client metadata document is at a non-public address".into())
	})?;
	let mut response = client
		.get(url)
		.header(reqwest::header::ACCEPT, "application/json")
		.send()
		.await
		.map_err(|error| {
			if keyless::refused(&error) {
				Error::Invalid("client metadata document is at a non-public address".into())
			} else {
				Error::Invalid("client metadata document could not be fetched".into())
			}
		})?;
	if response.status() != reqwest::StatusCode::OK {
		return Err(Error::Invalid(format!(
			"client metadata document answered HTTP {}",
			response.status().as_u16()
		)));
	}
	if response
		.content_length()
		.is_some_and(|length| length > MAX_DOCUMENT_BYTES as u64)
	{
		return Err(Error::Invalid(
			"client metadata document is larger than 64 KiB".into(),
		));
	}
	let mut body = Vec::new();
	while let Some(chunk) = response
		.chunk()
		.await
		.map_err(|_| Error::Invalid("client metadata document could not be read".into()))?
	{
		if body.len() + chunk.len() > MAX_DOCUMENT_BYTES {
			return Err(Error::Invalid(
				"client metadata document is larger than 64 KiB".into(),
			));
		}
		body.extend_from_slice(&chunk);
	}
	Ok(body)
}
