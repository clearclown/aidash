//! Limits on the costs and capacity a Deployment pays for (ADR 0146 amendment,
//! #1168 decisions 1–4). Such a limit has no fixed number: it is a Deployment
//! setting with a per-Tenant override, only Deployment Administrators set it,
//! and unset means no limit.
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

/// How long one file search slice runs by default before it returns what it
/// found so far with a cursor (#1168 decision 10).
pub const DEFAULT_SEARCH_SECONDS: u64 = 5;
/// The longest slice a Deployment may set. It protects the Runner's file
/// call: the file helper is stopped after 30 s (`FILE_OPERATION_SECONDS` in
/// `runner/files_v2.py`) and its `kubectl exec` after 45 s, and a slice that
/// ran into either would be refused instead of answering. A slice checks the
/// clock between lines and files, so it ends within the line being read;
/// 20 s leaves 10 s of the helper's budget for that line, the walk to it and
/// the answer. A longer slice needs a longer helper budget, not a setting.
pub const MAX_SEARCH_SECONDS: u64 = 20;
/// How full the Local object store's own volume may become by default before
/// a write is refused with `object_storage_full` (#1168 decision 3).
pub const DEFAULT_OBJECT_STORAGE_FULL_PERCENT: u8 = 90;

/// The Deployment-wide values of `[deployment]` that bound capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeploymentCapacity {
	/// See [`DEFAULT_SEARCH_SECONDS`].
	pub search_seconds: u64,
	/// See [`DEFAULT_OBJECT_STORAGE_FULL_PERCENT`].
	pub object_storage_full_percent: u8,
	/// The Deployment's Scratch Space ceiling; `None` is no ceiling. A Tenant
	/// override or the Deployment row of [`CapacityLimits`] comes first.
	pub scratch_capacity_bytes: Option<u64>,
}

impl Default for DeploymentCapacity {
	fn default() -> Self {
		Self {
			search_seconds: DEFAULT_SEARCH_SECONDS,
			object_storage_full_percent: DEFAULT_OBJECT_STORAGE_FULL_PERCENT,
			scratch_capacity_bytes: None,
		}
	}
}

impl DeploymentCapacity {
	pub fn validate(&self) -> Result<()> {
		if !(1..=MAX_SEARCH_SECONDS).contains(&self.search_seconds) {
			return Err(Error::Invalid(format!(
				"file_search_seconds must be 1 to {MAX_SEARCH_SECONDS}: the Runner's file helper stops a call after 30 s"
			)));
		}
		if !(1..=100).contains(&self.object_storage_full_percent) {
			return Err(Error::Invalid(
				"object_storage_full_percent must be 1 to 100".into(),
			));
		}
		if self.scratch_capacity_bytes == Some(0) {
			return Err(Error::Invalid(
				"scratch_capacity_bytes must be positive when set; leave it unset for no ceiling"
					.into(),
			));
		}
		Ok(())
	}
}

/// The capacity limits Deployment Administrators set, for the whole
/// Deployment or for one Tenant. `None` leaves a limit unset.
#[derive(
	Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct CapacityLimits {
	/// Tenant storage: the bytes of capability objects (Reference files,
	/// extractions, Thread Attachments, unfinished uploads) a Tenant may keep.
	#[serde(default)]
	pub retained_bytes: Option<u64>,
	/// The largest Scratch Space capacity a Tenant may set.
	#[serde(default)]
	pub scratch_capacity_bytes: Option<u64>,
}

impl CapacityLimits {
	/// What applies to a Tenant: its own value, else the Deployment's, else
	/// none. `fallback` is the `[deployment]` file's value, used last.
	pub fn effective(tenant: &Self, deployment: &Self, fallback: &DeploymentCapacity) -> Self {
		Self {
			retained_bytes: tenant.retained_bytes.or(deployment.retained_bytes),
			scratch_capacity_bytes: tenant
				.scratch_capacity_bytes
				.or(deployment.scratch_capacity_bytes)
				.or(fallback.scratch_capacity_bytes),
		}
	}

	pub fn validate(&self) -> Result<()> {
		for (name, value) in [
			("retained_bytes", self.retained_bytes),
			("scratch_capacity_bytes", self.scratch_capacity_bytes),
		] {
			if value.is_some_and(|bytes| bytes == 0 || bytes > i64::MAX as u64) {
				return Err(Error::Invalid(format!(
					"{name} must be 1 to {} when set; leave it unset for no limit",
					i64::MAX
				)));
			}
		}
		Ok(())
	}
}

/// The `STORAGE_QUOTA` refusal, naming the usage the write would reach and the limit.
pub fn storage_quota(usage: u64, limit: u64) -> String {
	format!(
		"STORAGE_QUOTA: Tenant storage would reach {usage} bytes, over its limit of {limit} bytes"
	)
}

/// The `object_storage_full` refusal for Local object storage: the volume the
/// store lives on would pass the Deployment's percentage.
pub fn object_storage_full(volume: &str, used: u64, total: u64, percent: u8) -> String {
	format!(
		"object_storage_full: the object store volume {volume} would hold {used} of {total} bytes, over the Deployment's {percent} %"
	)
}

/// Whether writing `additional` bytes to a volume of `total` bytes with
/// `available` free would pass `percent` full.
pub fn passes_percent(total: u64, available: u64, additional: u64, percent: u8) -> bool {
	let used = total.saturating_sub(available).saturating_add(additional);
	u128::from(used) * 100 > u128::from(total) * u128::from(percent)
}

#[cfg(test)]
mod tests;
