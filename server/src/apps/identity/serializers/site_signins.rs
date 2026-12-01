//! Saved Site Sign-in request shapes (ADR 0164). Responses are the application
//! `Summary` and `Deletion`; none carries a value.
use serde::Deserialize;

/// A Tenant Administrator deletes one person's sign-ins with `subject`, or
/// everyone's without it.
#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "SiteSigninAdministrationQuery")]
pub struct AdministerQuery {
	#[serde(default)]
	pub subject: Option<String>,
}
