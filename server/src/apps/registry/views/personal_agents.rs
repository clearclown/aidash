//! Native HTTP endpoints.
use crate::apps::registry::knowledge::PersonalAgents;
use crate::apps::registry::serializers::knowledge::PersonalAgent;
use crate::http::json::Json;
use reinhardt::Depends;
use reinhardt::Request;
use reinhardt::Response;
use reinhardt::http::ViewResult;
use reinhardt::{Path, get, post};

#[post(
	"/api/agents/personal",
	name = "personal-agent-create",
	auth = "protected"
)]
pub async fn create(
	#[inject] service: Depends<PersonalAgents>,
	#[inject] actor: crate::authorization::identity::Actor,
	request: Request,
	Json(input): Json<PersonalAgent>,
) -> ViewResult<Response> {
	crate::http::json(service.create(actor, request.headers, input).await)
}

#[get(
	"/api/agents/personal/{id}/{version}/documents",
	name = "personal-agent-documents",
	auth = "protected"
)]
pub async fn documents(
	#[inject] service: Depends<PersonalAgents>,
	#[inject] actor: crate::authorization::identity::Actor,
	Path((id, version)): Path<(String, String)>,
) -> ViewResult<Response> {
	crate::http::json(service.documents(actor, &id, &version).await)
}

#[post(
	"/api/agents/personal/{id}/{version}/documents/{document}/cancel",
	name = "personal-agent-document-cancel",
	auth = "protected"
)]
pub async fn cancel_document(
	#[inject] service: Depends<PersonalAgents>,
	#[inject] actor: crate::authorization::identity::Actor,
	request: Request,
) -> ViewResult<Response> {
	let (id, version, document) = document_path(&request)?;
	crate::http::json(
		service
			.cancel_document(actor, &id, &version, document)
			.await,
	)
}

#[post(
	"/api/agents/personal/{id}/{version}/documents/{document}/retry",
	name = "personal-agent-document-retry",
	auth = "protected"
)]
pub async fn retry_document(
	#[inject] service: Depends<PersonalAgents>,
	#[inject] actor: crate::authorization::identity::Actor,
	request: Request,
) -> ViewResult<Response> {
	let (id, version, document) = document_path(&request)?;
	crate::http::json(service.retry_document(actor, &id, &version, document).await)
}

/// The agent, version and document position of a document route; the
/// framework's `Path` extracts at most two segments.
fn document_path(request: &Request) -> Result<(String, String, usize), reinhardt::Error> {
	let segment = |name: &str| {
		request
			.path_params
			.get(name)
			.map(str::to_owned)
			.ok_or_else(|| reinhardt::Error::Validation(format!("missing {name} path")))
	};
	let document = segment("document")?
		.parse()
		.map_err(|_| reinhardt::Error::Validation("invalid document path".into()))?;
	Ok((segment("id")?, segment("version")?, document))
}
