//! Upload routes. `HEAD /api/uploads/{id}` reuses the GET endpoint.
use super::views;
use crate::apps::identity::services::boundary::AccessBoundary;
use reinhardt::UnifiedRouter;

pub fn url_patterns() -> UnifiedRouter {
	UnifiedRouter::new().server(|server| {
		server
			.endpoint(views::create)
			.with_route_middleware(AccessBoundary::authenticated().with_visibility())
			// Discovery names no upload, so it needs no credential.
			.handler_for_method("/api/uploads", http::Method::OPTIONS, views::Discovery)
			.with_route_middleware(AccessBoundary::public())
			.endpoint(views::status)
			.with_route_middleware(AccessBoundary::authenticated().with_visibility())
			.endpoint(views::status_head)
			.with_route_middleware(AccessBoundary::authenticated().with_visibility())
			.endpoint(views::append)
			.with_route_middleware(AccessBoundary::authenticated().with_visibility())
			.endpoint(views::terminate)
			.with_route_middleware(AccessBoundary::authenticated().with_visibility())
	})
}
