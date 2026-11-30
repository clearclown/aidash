//! Fixed values that outlived `ContentLimits` (#1168 decision 11).

/// The Reference file caps `ContentLimits` used to carry. They stay fixed only
/// until #1168 removes them from the Reference code (decision 5); delete this
/// module with that change.
pub(crate) mod reference_caps {
	pub(crate) const BYTES: u64 = 10 << 20;
	pub(crate) const FILES: usize = aidash_domain::capabilities::references::MAX_REFERENCE_FILES;
	pub(crate) const PAGES: usize = 200;
	/// The text of a whole Reference set.
	pub(crate) const TEXT_BYTES: usize = 32 << 20;
	/// The extracted text of one PDF or Excel file.
	pub(crate) const FILE_TEXT_BYTES: usize = 1 << 20;
}

#[cfg(test)]
#[path = "../tests/services_limits_tests.rs"]
mod tests;
