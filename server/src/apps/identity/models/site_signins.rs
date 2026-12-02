//! Saved Site Sign-in metadata (ADR 0164); the values are in the Secret Store.
use chrono::{DateTime, Utc};
use reinhardt::model;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// One person's sign-in to one site in one Tenant.
#[model(
	app_label = "identity",
	table_name = "site_signins",
	constraints = [unique(fields = ["tenant", "subject", "domain"], name = "site_signins_owner_domain_key")]
)]
#[derive(Serialize, Deserialize)]
pub struct SiteSignin {
	#[field(primary_key = true)]
	pub id: Uuid,
	#[field(field_type = "text")]
	pub tenant: String,
	/// The person the sign-in belongs to.
	#[field(field_type = "text")]
	pub subject: String,
	/// The site: a registrable domain.
	#[field(field_type = "text")]
	pub domain: String,
	#[field(field_type = "text")]
	pub secret_resource: String,
	#[field(field_type = "text")]
	pub pinned_version: String,
	/// Encoded size of the stored value, for the per-person cap.
	#[field]
	pub size_bytes: i64,
	#[field]
	pub saved_at: DateTime<Utc>,
}
