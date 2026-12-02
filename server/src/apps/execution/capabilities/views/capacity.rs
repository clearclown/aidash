//! Deployment Administrators' capacity limits: Tenant storage and the Scratch
//! Space ceiling, for the Deployment and per Tenant (#1168 decisions 1–4).
use crate::{
	apps::execution::{
		capabilities::serializers::capacity::{CapacityLimitsInput, CapacityLimitsRemoved},
		repositories::capacity_limits,
	},
	authorization::identity::Actor,
	capabilities::endpoints::CapabilitiesManagement,
	http::json::Json,
};
use reinhardt::{Depends, Path, Response, delete, get, http::ViewResult, put};

#[get("/api/capacity-limits", name = "capacity-limits", auth = "protected")]
pub async fn list(
	#[inject] service: Depends<CapabilitiesManagement>,
	#[inject] actor: Actor,
) -> ViewResult<Response> {
	crate::http::json(capacity_limits::list(&service.runtime.store, &actor).await)
}

#[put(
	"/api/capacity-limits/deployment",
	name = "capacity-limits-deployment",
	auth = "protected"
)]
pub async fn set_deployment(
	#[inject] service: Depends<CapabilitiesManagement>,
	#[inject] actor: Actor,
	Json(input): Json<CapacityLimitsInput>,
) -> ViewResult<Response> {
	crate::http::json(capacity_limits::set(&service.runtime.store, &actor, None, input).await)
}

#[put(
	"/api/capacity-limits/tenants/{tenant}",
	name = "capacity-limits-tenant",
	auth = "protected"
)]
pub async fn set_tenant(
	#[inject] service: Depends<CapabilitiesManagement>,
	#[inject] actor: Actor,
	Path(tenant): Path<String>,
	Json(input): Json<CapacityLimitsInput>,
) -> ViewResult<Response> {
	crate::http::json(
		capacity_limits::set(&service.runtime.store, &actor, Some(&tenant), input).await,
	)
}

#[delete(
	"/api/capacity-limits/tenants/{tenant}",
	name = "capacity-limits-tenant-remove",
	auth = "protected"
)]
pub async fn remove_tenant(
	#[inject] service: Depends<CapabilitiesManagement>,
	#[inject] actor: Actor,
	Path(tenant): Path<String>,
) -> ViewResult<Response> {
	crate::http::json(
		capacity_limits::remove(&service.runtime.store, &actor, &tenant)
			.await
			.map(|()| CapacityLimitsRemoved { removed: true }),
	)
}
