//! Tenant opt-in observation is independent of approval settlement and Run leases.
mod journal;
mod repository;
mod views;
mod worker;
pub(crate) use repository::{enqueue_capability, enqueue_generation, label};
pub(crate) use views::{register, routes};
pub(crate) use worker::{provider_scope, run};

/// One pass of the approval observer, for integration tests outside this
/// crate. Production runs the same pass every 750 ms in the `observation`
/// service of `RuntimeTasks`, which tests cannot start without the other
/// background services. `true` when it settled an observation.
#[doc(hidden)]
pub async fn observe_once_for_test(runtime: &crate::federation::Federation) -> crate::Result<bool> {
	worker::process_one(runtime).await
}
#[cfg(test)]
mod tests;
