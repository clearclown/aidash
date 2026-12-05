//! Send one captured exchange to the Aidash execution history endpoint.

use std::{sync::Mutex, time::Duration};

use reqwest::{Client, StatusCode, Url};
use serde::Serialize;
use uuid::Uuid;

use crate::{ExternalAgentRecord, TurnEvent};

const MAX_REPORT_BYTES: usize = 4 * 1024 * 1024;
const MAX_REPORT_RECORDS: usize = 4096;
const REPORT_ENVELOPE_BYTES: usize = br#"{"records":[]}"#.len();

#[derive(Default)]
pub struct CapturedHistory {
	state: Mutex<Capture>,
}

#[derive(Default)]
struct Capture {
	records: Vec<ExternalAgentRecord>,
	bytes: usize,
	too_large: bool,
}

impl CapturedHistory {
	/// Use this as the exchange observer, forwarding the remaining lifecycle
	/// events to the caller's normal progress handler.
	pub fn observe(&self, event: TurnEvent, progress: impl FnOnce(TurnEvent)) {
		let TurnEvent::ExternalAgent(record) = event else {
			progress(event);
			return;
		};
		let mut capture = self.state.lock().expect("ACP history capture");
		if capture.too_large {
			return;
		}
		let mut encoded = Vec::new();
		let size = record.write_json_line(&mut encoded).map(|()| encoded.len());
		match size {
			Ok(size)
				if capture.records.len() < MAX_REPORT_RECORDS
					&& capture.bytes.saturating_add(size)
						<= MAX_REPORT_BYTES - REPORT_ENVELOPE_BYTES =>
			{
				capture.bytes += size;
				capture.records.push(record);
			}
			_ => capture.too_large = true,
		}
	}
}

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
	#[error("ACP history requires an HTTPS Aidash origin or HTTP loopback origin")]
	InvalidOrigin,
	#[error("ACP history is too large")]
	TooLarge,
	#[error("the ACP exchange has no records")]
	Empty,
	#[error("could not deliver ACP history")]
	Transport(#[source] reqwest::Error),
	#[error("Aidash rejected ACP history with status {0}")]
	Rejected(StatusCode),
}

pub struct Reporter {
	origin: Url,
	client: Client,
}

impl Reporter {
	pub fn new(origin: Url) -> Result<Self, HistoryError> {
		let loopback = matches!(origin.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
		if (origin.scheme() != "https" && !(origin.scheme() == "http" && loopback))
			|| origin.host().is_none()
			|| !origin.username().is_empty()
			|| origin.password().is_some()
			|| origin.path() != "/"
			|| origin.query().is_some()
			|| origin.fragment().is_some()
		{
			return Err(HistoryError::InvalidOrigin);
		}
		let client = Client::builder()
			.redirect(reqwest::redirect::Policy::none())
			.no_proxy()
			.timeout(Duration::from_secs(30))
			.build()
			.map_err(|error| HistoryError::Transport(error.without_url()))?;
		Ok(Self { origin, client })
	}

	/// Complete capture before sending, including when the ACP exchange ended in
	/// an error. Reusing the exchange UUID retries the same immutable report.
	pub async fn save(
		&self,
		bearer: &str,
		run: Uuid,
		exchange: Uuid,
		history: &CapturedHistory,
	) -> Result<(), HistoryError> {
		#[derive(Serialize)]
		struct Report<'a> {
			records: Vec<&'a ExternalAgentRecord>,
		}
		let url = self
			.origin
			.join(&format!(
				"/api/executions/{run}/external-agent-history/{exchange}"
			))
			.map_err(|_| HistoryError::InvalidOrigin)?;
		let request = {
			let state = history.state.lock().expect("ACP history capture");
			if state.too_large {
				return Err(HistoryError::TooLarge);
			}
			if state.records.is_empty() {
				return Err(HistoryError::Empty);
			}
			let mut records: Vec<_> = state.records.iter().collect();
			records.sort_unstable_by_key(|record| record.sequence);
			self.client
				.put(url)
				.bearer_auth(bearer)
				.json(&Report { records })
		};
		let response = request
			.send()
			.await
			.map_err(|error| HistoryError::Transport(error.without_url()))?;
		if !response.status().is_success() {
			return Err(HistoryError::Rejected(response.status()));
		}
		Ok(())
	}
}
