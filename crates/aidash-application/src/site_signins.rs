//! Saved Site Sign-ins (ADR 0164): a person's cookies and local storage from
//! the Agent Browser, kept per person and Tenant and loaded only into Runs
//! acting for that person.
use crate::Result;
use async_trait::async_trait;
use serde_json::Value;

/// The Agent Browser's view of Saved Site Sign-ins. `state` values are
/// Playwright storage states (`{"cookies": [...], "origins": [...]}`).
/// Implementations never log or journal a state.
#[async_trait]
pub trait SiteSignins: Send + Sync {
	/// The merged storage state of every site the person is signed in to in
	/// this Tenant, or `None` when there is none.
	async fn load(&self, tenant: &str, person: &str) -> Result<Option<Value>>;
	/// Saves what the browser holds now. `loaded` is what [`SiteSignins::load`]
	/// returned when the browser started, so cookies the site removed since
	/// then are removed; every other cookie is merged per (name, domain, path),
	/// the newest first (D16).
	async fn save(
		&self,
		tenant: &str,
		person: &str,
		loaded: Option<&Value>,
		current: &Value,
	) -> Result<()>;
}
