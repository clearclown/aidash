//! Test builds only (ADR 0006): loopback origins page reading may reach, and
//! the PDF child executable a newly built [`super::page::PageReader`] uses. Integration
//! tests serve pages from local fake servers, which the public-destination
//! checks refuse by design, and run as a test harness rather than as the
//! `aidash` binary the PDF child must be. Nothing here exists in a default
//! build.
use std::{
	path::PathBuf,
	sync::{OnceLock, RwLock},
};
use url::Url;

static ORIGINS: RwLock<Vec<(String, u16)>> = RwLock::new(Vec::new());
static PDF_CHILD: OnceLock<PathBuf> = OnceLock::new();

/// Let page reading in this process reach one loopback HTTP origin while the
/// guard is alive. The page reader still applies its redirect rules.
#[must_use]
pub fn permit_origin_of(url: &str) -> LoopbackOrigin {
	let url = Url::parse(url).expect("fixture URL");
	let host = url.host_str().expect("fixture host").to_owned();
	let port = url.port().expect("fixture port");
	assert_eq!(url.scheme(), "http", "fixture scheme");
	assert!(matches!(url.host(), Some(url::Host::Ipv4(ip)) if ip.is_loopback()));
	let mut origins = ORIGINS
		.write()
		.unwrap_or_else(|poisoned| poisoned.into_inner());
	let origin = (host, port);
	assert!(
		!origins.contains(&origin),
		"fixture origin already permitted"
	);
	origins.push(origin.clone());
	LoopbackOrigin(origin)
}

/// Keeps the mock server's origin allowed for the lifetime of the fixture.
pub struct LoopbackOrigin((String, u16));

impl Drop for LoopbackOrigin {
	fn drop(&mut self) {
		ORIGINS
			.write()
			.unwrap_or_else(|poisoned| poisoned.into_inner())
			.retain(|origin| origin != &self.0);
	}
}

/// Use the Aidash executable as the PDF child in this test process.
pub fn use_pdf_child(program: PathBuf) {
	PDF_CHILD.set(program).expect("PDF child already set");
}

pub(crate) fn permitted(host: &str, port: u16) -> bool {
	ORIGINS
		.read()
		.unwrap_or_else(|poisoned| poisoned.into_inner())
		.iter()
		.any(|(known, known_port)| known == host && *known_port == port)
}

pub(crate) fn pdf_child() -> Option<PathBuf> {
	PDF_CHILD.get().cloned()
}
