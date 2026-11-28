//! Preview persistence and the gateway's authority (ADR 0068).
//!
//! A Preview's subdomain and a ticket's digest are globally unique random
//! values, so the gateway resolves them in Deployment Scope before it opens
//! the viewer's Tenant Scope. Everything after that resolution is the same
//! authority check the Working Area download runs.
use crate::{
	Error as NativeError, Result as NativeResult,
	apps::execution::capabilities::{
		models::CoreLivePreviews,
		serializers::contracts::FileEntry,
		services::{retention, service, sessions},
	},
	apps::identity::services::identity::SubjectIdentity,
	authorization::access::Access,
	store::Store,
};
use aidash_application::ports::authorization::ExecutionGrantRepository as _;
use aidash_application::preview::{
	self as application, Exchange, FileVersion, HandoverScreen, Page, Preview, TicketIssue,
};
use aidash_application::tenancy::{DeploymentScopeReason, TenancyScope};
use aidash_domain::capabilities::retention::RetainedFile;
use aidash_domain::preview::{
	PreviewKind, PreviewLabel, PreviewSecret, Session, label_of,
	live::{State as LiveState, StopReason},
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reinhardt::db::orm::Model;
use reinhardt::query::{
	Alias, Expr, ExprTrait as _, IntoValue as _, OnConflict, PostgresQueryBuilder, Query,
	QueryStatementBuilder as _,
};
use uuid::Uuid;

const PREVIEW_SCOPE: DeploymentScopeReason = DeploymentScopeReason::PreviewGateway;

struct ResolvedRecord {
	id: Uuid,
	tenant: String,
	kind: String,
	area_id: Option<Uuid>,
	file_id: Option<Uuid>,
	live_preview_id: Option<Uuid>,
	handover_request_id: Option<Uuid>,
	target_port: Option<i32>,
	pod_host: Option<String>,
}
crate::native_record!(ResolvedRecord {
	id,
	tenant,
	kind,
	area_id,
	file_id,
	live_preview_id,
	handover_request_id,
	target_port,
	pod_host
});

/// The Pod address the Runner reported, if it is one the gateway may connect to:
/// a unicast address that is not loopback, link-local (metadata) or unspecified.
pub(crate) fn usable_pod_address(address: &str) -> Option<std::net::IpAddr> {
	use std::net::IpAddr;
	let address: IpAddr = address.trim().parse().ok()?;
	let usable = match address {
		IpAddr::V4(address) => {
			!(address.is_unspecified()
				|| address.is_loopback()
				|| address.is_link_local()
				|| address.is_multicast()
				|| address.is_broadcast())
		}
		IpAddr::V6(address) => {
			!(address.is_unspecified()
				|| address.is_loopback()
				|| address.is_multicast()
				|| (address.segments()[0] & 0xffc0) == 0xfe80
				|| address.to_ipv4_mapped().is_some())
		}
	};
	usable.then_some(address)
}

/// A `BROWSER_HANDOVER` human request as the screen's checks read it.
struct HandoverRequestRow {
	run_id: Uuid,
	kind: String,
	prompt: String,
	created_at: DateTime<Utc>,
	answered: bool,
}
crate::native_record!(HandoverRequestRow {
	run_id,
	kind,
	prompt,
	created_at,
	answered
});

async fn handover_request(
	access: &mut Access,
	request: Uuid,
) -> NativeResult<Option<HandoverRequestRow>> {
	let row: Option<HandoverRequestRow> = crate::database::native::query_as(
		&Query::select()
			.columns(["run_id", "kind", "prompt", "created_at"].map(Alias::new))
			.expr_as(Expr::cust("response IS NOT NULL"), Alias::new("answered"))
			.from(Alias::new("human_requests"))
			.and_where(Expr::col(Alias::new("id")).eq(Expr::value(request)))
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.columns(&["run_id", "kind", "prompt", "created_at", "answered"])
	.fetch_optional(&mut **access.tx)
	.await?;
	Ok(row.filter(|row| row.kind == aidash_domain::browser::HANDOVER_REQUEST_KIND))
}

/// The person at the root of the Run's chain: the only one a Browser Handover
/// screen opens for (ADR 0163). A Run without a durable local grant has none.
async fn root_person(store: &Store, run: Uuid, tenant: &str) -> NativeResult<Option<String>> {
	let grant = crate::apps::identity::repositories::execution::Grants { store }
		.grant(run)
		.await?;
	Ok(grant
		.filter(|grant| grant.tenant == tenant)
		.map(|grant| grant.root_subject))
}

pub(crate) struct PeerRunAdmission {
	pub node: String,
	pub task_id: Uuid,
	pub tenant: String,
	pub credential_id: Uuid,
	pub description: serde_json::Value,
}
crate::native_record!(PeerRunAdmission {
	node,
	task_id,
	tenant,
	credential_id,
	description
});

struct ConsumedTicket {
	preview_id: Uuid,
	subject: String,
	credential_id: Uuid,
	origin: String,
	peer_sender: Option<String>,
	peer_receiver: Option<String>,
	peer_subject: Option<String>,
	peer_run_id: Option<Uuid>,
}
crate::native_record!(ConsumedTicket {
	preview_id,
	subject,
	credential_id,
	origin,
	peer_sender,
	peer_receiver,
	peer_subject,
	peer_run_id
});

struct PreviewSessionRow {
	id: Uuid,
	subject: String,
	credential_id: Uuid,
	origin: String,
	expires_at: DateTime<Utc>,
	peer_sender: Option<String>,
	peer_receiver: Option<String>,
	peer_subject: Option<String>,
	peer_run_id: Option<Uuid>,
}
crate::native_record!(PreviewSessionRow {
	id,
	subject,
	credential_id,
	origin,
	expires_at,
	peer_sender,
	peer_receiver,
	peer_subject,
	peer_run_id
});

pub(crate) async fn peer_run_admission(
	access: &mut Access,
	run_id: Uuid,
	source: &str,
) -> NativeResult<PeerRunAdmission> {
	crate::database::native::query_as(
		&Query::select()
			.columns(["node", "task_id", "tenant", "credential_id", "description"].map(Alias::new))
			.from(Alias::new("authorization_remote_admissions"))
			.and_where(Expr::col("id").eq(Expr::value(run_id)))
			.and_where(Expr::col("source_node").eq(Expr::value(source)))
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.columns(&["node", "task_id", "tenant", "credential_id", "description"])
	.fetch_optional(&mut **access.tx)
	.await?
	.ok_or(NativeError::Forbidden)
}

/// The ticket use case's authority and transaction.
pub(crate) struct Scope<'a> {
	pub access: &'a mut Access,
	pub store: &'a Store,
	pub domain: Option<&'a str>,
	pub public_port: Option<u16>,
	pub origin: &'a str,
	pub peer: Option<application::Peer>,
}

impl Scope<'_> {
	async fn authorize_file_native(
		&mut self,
		area_id: Uuid,
		file_id: Uuid,
	) -> NativeResult<FileVersion> {
		let area = sessions::load(self.access, area_id).await?;
		// The current manifest pins today's File version; a superseded version
		// opens only while a hold keeps its manifest (ADR 0095).
		let current = service::files(&area)?
			.into_iter()
			.find(|entry| entry.file_id == file_id);
		let entry = match current {
			Some(entry) => entry,
			None => {
				let retained =
					retention::retained_manifest(self.store, self.access, area_id, file_id)
						.await?
						.ok_or_else(|| NativeError::NotFound("file unavailable".into()))?;
				let file = retained
					.into_iter()
					.find(|file| file.file_id == file_id)
					.ok_or_else(|| NativeError::NotFound("file unavailable".into()))?;
				retained_entry(self.access, area_id, &file).await?
			}
		};
		Ok(FileVersion {
			area_id,
			file_id,
			path: entry.path,
			media_type: entry.media_type,
		})
	}

	async fn preview_native(&mut self, kind: &PreviewKind) -> NativeResult<Preview> {
		let PreviewKind::File { area_id, file_id } = kind else {
			return Err(NativeError::Invalid(
				"Live previews are not available yet".into(),
			));
		};
		if let Some(existing) = preview_of_file(self.access, *file_id).await? {
			return Ok(Preview {
				id: existing.id,
				label: existing.label,
				kind: kind.clone(),
			});
		}
		for _ in 0..4 {
			let label = PreviewLabel::generate()?;
			let query = Query::insert()
				.into_table(Alias::new("core_previews"))
				.columns(
					[
						"id",
						"tenant",
						"kind",
						"area_id",
						"file_id",
						"label",
						"created_by",
					]
					.map(Alias::new),
				)
				.values(vec![
					Uuid::new_v4().into(),
					self.access.identity.tenant.clone().into(),
					"file".into(),
					(*area_id).into_value(),
					(*file_id).into_value(),
					label.as_str().to_owned().into(),
					self.access.identity.subject.clone().into(),
				])
				.map_err(NativeError::Invalid)?
				.on_conflict(
					OnConflict::column(Alias::new("file_id"))
						.do_nothing()
						.to_owned(),
				)
				.to_string(PostgresQueryBuilder);
			crate::database::native::query(&query)
				.execute(&mut **self.access.tx)
				.await?;
			if let Some(existing) = preview_of_file(self.access, *file_id).await? {
				return Ok(Preview {
					id: existing.id,
					label: existing.label,
					kind: kind.clone(),
				});
			}
		}
		Err(NativeError::External(
			"preview label could not be allocated".into(),
		))
	}

	/// Check that the request is an open Browser Handover the caller may open
	/// the screen of, and return its parsed prompt. The caller is the person at
	/// the root of the Run's chain; the prompt names that Run.
	pub(crate) async fn check_handover(
		&mut self,
		request: Uuid,
	) -> NativeResult<crate::apps::execution::services::human_interaction::HandoverScreen> {
		let row = handover_request(self.access, request)
			.await?
			.ok_or_else(|| NativeError::NotFound("handover unavailable".into()))?;
		let tenant = self.access.identity.tenant.clone();
		if root_person(self.store, row.run_id, &tenant)
			.await?
			.as_deref()
			!= Some(self.access.identity.subject.as_str())
		{
			return Err(NativeError::Forbidden);
		}
		if row.answered {
			return Err(NativeError::Conflict("BROWSER_HANDOVER_ANSWERED".into()));
		}
		if Utc::now()
			>= row.created_at + chrono::Duration::seconds(aidash_domain::browser::HANDOVER_SECONDS)
		{
			return Err(NativeError::Conflict("BROWSER_HANDOVER_EXPIRED".into()));
		}
		let screen =
			crate::apps::execution::services::human_interaction::handover_screen(&row.prompt)?;
		if screen.run_id != row.run_id.to_string() {
			return Err(NativeError::Forbidden);
		}
		Ok(screen)
	}

	/// The screen of an open Browser Handover. It records one Preview row per
	/// request with the Pod address the server resolved; the row opens nothing
	/// without a ticket and a session that passes the gateway's recheck.
	async fn handover_screen_native(
		&mut self,
		request: Uuid,
		port: u16,
		pod_host: &str,
	) -> NativeResult<HandoverScreen> {
		let screen = self.check_handover(request).await?;
		let stored = match preview_of_handover(self.access, request).await? {
			Some(stored) => stored,
			None => insert_handover_preview(self.access, request, port, pod_host).await?,
		};
		// Pod addresses change when a Pod restarts: each ticket refreshes it.
		crate::database::native::query(
			&Query::update()
				.table(Alias::new("core_previews"))
				.value(Alias::new("pod_host"), pod_host.to_owned())
				.value(Alias::new("target_port"), i32::from(port))
				.and_where(Expr::col(Alias::new("id")).eq(Expr::value(stored.id)))
				.to_string(PostgresQueryBuilder),
		)
		.execute(&mut **self.access.tx)
		.await?;
		Ok(HandoverScreen {
			preview: Preview {
				id: stored.id,
				label: stored.label,
				kind: PreviewKind::Handover {
					request_id: request,
				},
			},
			landing: aidash_domain::preview::handover_landing(&screen.screen_token),
		})
	}

	async fn ticket_native(&mut self, ticket: TicketIssue) -> NativeResult<()> {
		let peer = ticket.peer.as_ref();
		let query = Query::insert()
			.into_table(Alias::new("core_preview_tickets"))
			.columns(
				[
					"id",
					"tenant",
					"preview_id",
					"subject",
					"credential_id",
					"peer_sender",
					"peer_receiver",
					"peer_subject",
					"peer_run_id",
					"origin",
					"digest",
					"expires_at",
				]
				.map(Alias::new),
			)
			.values(vec![
				Uuid::new_v4().into(),
				self.access.identity.tenant.clone().into(),
				ticket.preview_id.into(),
				ticket.subject.into(),
				ticket.credential_id.into(),
				peer.map(|peer| peer.sender.clone()).into_value(),
				peer.map(|peer| peer.receiver.clone()).into_value(),
				peer.map(|peer| peer.subject.clone()).into_value(),
				peer.map(|peer| peer.run_id).into_value(),
				ticket.origin.into(),
				ticket.digest.into(),
				ticket.expires_at.into(),
			])
			.map_err(NativeError::Invalid)?
			.to_string(PostgresQueryBuilder);
		crate::database::native::query(&query)
			.execute(&mut **self.access.tx)
			.await?;
		Ok(())
	}
}

#[async_trait]
impl application::Scope for Scope<'_> {
	fn preview_domain(&self) -> Option<&str> {
		self.domain
	}
	fn public_port(&self) -> Option<u16> {
		self.public_port
	}
	fn origin(&self) -> &str {
		self.origin
	}
	fn subject(&self) -> &str {
		&self.access.identity.subject
	}
	fn credential_id(&self) -> Uuid {
		self.access.identity.credential_id
	}
	fn peer(&self) -> Option<&application::Peer> {
		self.peer.as_ref()
	}
	async fn authorize_file(
		&mut self,
		area_id: Uuid,
		file_id: Uuid,
	) -> aidash_application::Result<FileVersion> {
		self.authorize_file_native(area_id, file_id)
			.await
			.map_err(Into::into)
	}
	async fn preview(&mut self, kind: &PreviewKind) -> aidash_application::Result<Preview> {
		self.preview_native(kind).await.map_err(Into::into)
	}
	async fn ticket(&mut self, ticket: TicketIssue) -> aidash_application::Result<()> {
		self.ticket_native(ticket).await.map_err(Into::into)
	}
	async fn authorize_area(&mut self, area_id: Uuid) -> aidash_application::Result<()> {
		sessions::load(self.access, area_id)
			.await
			.map(drop)
			.map_err(Into::into)
	}
	async fn handover_screen(
		&mut self,
		request: Uuid,
		port: u16,
		pod_host: &str,
	) -> aidash_application::Result<HandoverScreen> {
		self.handover_screen_native(request, port, pod_host)
			.await
			.map_err(Into::into)
	}
	async fn live_preview(&mut self, id: Uuid) -> aidash_application::Result<Preview> {
		let row = CoreLivePreviews::objects()
			.filter(CoreLivePreviews::field_id().eq(id))
			.all_with_executor(&mut **self.access.tx)
			.await
			.map_err(reinhardt::core::exception::Error::from)
			.map_err(NativeError::from)?
			.pop()
			.ok_or_else(|| NativeError::NotFound("live preview unavailable".into()))?;
		let live = super::live_previews::domain(row)?;
		if !matches!(live.state, LiveState::Running | LiveState::Stale) {
			return Err(NativeError::NotFound("live preview unavailable".into()).into());
		}
		self.authorize_area(live.area_id)
			.await
			.map_err(|error| match error {
				aidash_application::Error::Forbidden | aidash_application::Error::NotFound(_) => {
					aidash_application::Error::NotFound("live preview unavailable".into())
				}
				error => error,
			})?;
		let preview = match preview_of_live(self.access, id).await? {
			Some(preview) => preview,
			None => insert_live_preview(self.access, id, live.tenant.clone()).await?,
		};
		Ok(Preview {
			id: preview.id,
			label: preview.label,
			kind: PreviewKind::Live {
				live_preview_id: id,
			},
		})
	}
}

struct StoredPreview {
	id: Uuid,
	label: PreviewLabel,
}

async fn preview_of_file(access: &mut Access, file: Uuid) -> NativeResult<Option<StoredPreview>> {
	let row: Option<(Uuid, String)> = crate::database::native::query_as(
		&Query::select()
			.columns([Alias::new("id"), Alias::new("label")])
			.from(Alias::new("core_previews"))
			.and_where(Expr::col(Alias::new("kind")).eq(Expr::value("file")))
			.and_where(Expr::col(Alias::new("file_id")).eq(Expr::value(file)))
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.columns(&["id", "label"])
	.fetch_optional(&mut **access.tx)
	.await?;
	match row {
		Some((id, label)) => Ok(Some(StoredPreview {
			id,
			label: PreviewLabel::parse(label)?,
		})),
		None => Ok(None),
	}
}

/// The Preview row of a Live preview, one random subdomain for its lifetime.
async fn preview_of_live(access: &mut Access, live: Uuid) -> NativeResult<Option<StoredPreview>> {
	let row: Option<(Uuid, String)> = crate::database::native::query_as(
		&Query::select()
			.columns([Alias::new("id"), Alias::new("label")])
			.from(Alias::new("core_previews"))
			.and_where(Expr::col(Alias::new("kind")).eq(Expr::value("live")))
			.and_where(Expr::col(Alias::new("live_preview_id")).eq(Expr::value(live)))
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.columns(&["id", "label"])
	.fetch_optional(&mut **access.tx)
	.await?;
	match row {
		Some((id, label)) => Ok(Some(StoredPreview {
			id,
			label: PreviewLabel::parse(label)?,
		})),
		None => Ok(None),
	}
}

/// The Preview row of a Browser Handover, one random subdomain per request.
async fn preview_of_handover(
	access: &mut Access,
	request: Uuid,
) -> NativeResult<Option<StoredPreview>> {
	let row: Option<(Uuid, String)> = crate::database::native::query_as(
		&Query::select()
			.columns([Alias::new("id"), Alias::new("label")])
			.from(Alias::new("core_previews"))
			.and_where(
				Expr::col(Alias::new("kind"))
					.eq(Expr::value(aidash_domain::preview::HANDOVER_KIND)),
			)
			.and_where(Expr::col(Alias::new("handover_request_id")).eq(Expr::value(request)))
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.columns(&["id", "label"])
	.fetch_optional(&mut **access.tx)
	.await?;
	match row {
		Some((id, label)) => Ok(Some(StoredPreview {
			id,
			label: PreviewLabel::parse(label)?,
		})),
		None => Ok(None),
	}
}

async fn insert_handover_preview(
	access: &mut Access,
	request: Uuid,
	port: u16,
	pod_host: &str,
) -> NativeResult<StoredPreview> {
	for _ in 0..4 {
		let label = PreviewLabel::generate()?;
		let query = Query::insert()
			.into_table(Alias::new("core_previews"))
			.columns(
				[
					"id",
					"tenant",
					"kind",
					"handover_request_id",
					"target_port",
					"pod_host",
					"label",
					"created_by",
				]
				.map(Alias::new),
			)
			.values(vec![
				Uuid::new_v4().into(),
				access.identity.tenant.clone().into(),
				aidash_domain::preview::HANDOVER_KIND.into(),
				request.into_value(),
				i32::from(port).into(),
				pod_host.to_owned().into(),
				label.as_str().to_owned().into(),
				access.identity.subject.clone().into(),
			])
			.map_err(NativeError::Invalid)?
			.on_conflict(
				OnConflict::column(Alias::new("handover_request_id"))
					.do_nothing()
					.to_owned(),
			)
			.to_string(PostgresQueryBuilder);
		crate::database::native::query(&query)
			.execute(&mut **access.tx)
			.await?;
		if let Some(existing) = preview_of_handover(access, request).await? {
			return Ok(existing);
		}
	}
	Err(NativeError::External(
		"preview label could not be allocated".into(),
	))
}

async fn insert_live_preview(
	access: &mut Access,
	live: Uuid,
	_tenant: String,
) -> NativeResult<StoredPreview> {
	for _ in 0..4 {
		let label = PreviewLabel::generate()?;
		let query = Query::insert()
			.into_table(Alias::new("core_previews"))
			.columns(
				[
					"id",
					"tenant",
					"kind",
					"live_preview_id",
					"label",
					"created_by",
				]
				.map(Alias::new),
			)
			.values(vec![
				Uuid::new_v4().into(),
				access.identity.tenant.clone().into(),
				"live".into(),
				live.into_value(),
				label.as_str().to_owned().into(),
				access.identity.subject.clone().into(),
			])
			.map_err(NativeError::Invalid)?
			.on_conflict(
				OnConflict::column(Alias::new("live_preview_id"))
					.do_nothing()
					.to_owned(),
			)
			.to_string(PostgresQueryBuilder);
		crate::database::native::query(&query)
			.execute(&mut **access.tx)
			.await?;
		if let Some(existing) = preview_of_live(access, live).await? {
			return Ok(existing);
		}
	}
	Err(NativeError::External(
		"preview label could not be allocated".into(),
	))
}

/// The gateway: a separate listener holding only the pool and the domain.
pub(crate) struct Gateway {
	pub store: Store,
	pub domain: String,
	pub runtime: Option<crate::federation::Federation>,
}

struct Resolved {
	tenant: String,
	preview_id: Uuid,
	kind: String,
	area_id: Option<Uuid>,
	file_id: Option<Uuid>,
	live_preview_id: Option<Uuid>,
	handover_request_id: Option<Uuid>,
	target_port: Option<u16>,
	pod_host: Option<String>,
}

impl Gateway {
	async fn viewer_access(
		&self,
		tenant: &str,
		subject: String,
		credential_id: Uuid,
		origin: &str,
		peer: (Option<String>, Option<String>, Option<String>, Option<Uuid>),
	) -> NativeResult<Access> {
		let (sender, receiver, source_subject, run_id) = match peer {
			(None, None, None, None) => {
				return Access::begin(
					&self.store,
					&SubjectIdentity {
						http_session: None,
						credential_id,
						tenant: tenant.to_owned(),
						subject,
					},
				)
				.await;
			}
			(Some(sender), Some(receiver), Some(source_subject), Some(run_id)) => {
				(sender, receiver, source_subject, run_id)
			}
			_ => return Err(NativeError::Forbidden),
		};
		let f = self.runtime.as_ref().ok_or(NativeError::Forbidden)?;
		let receiver = aidash_domain::nodes::NodeAddress::parse(&receiver)?;
		let mut access = crate::apps::identity::services::peer::mapped_access(
			f,
			&receiver.node,
			&sender,
			&source_subject,
		)
		.await?;
		access.set_node(receiver.node.clone());
		if receiver.deployment != f.config.deployment
			|| access.identity.tenant != tenant
			|| access.identity.subject != subject
			|| access.identity.credential_id != credential_id
		{
			return Err(NativeError::Forbidden);
		}
		let sender_node = aidash_domain::nodes::NodeAddress::parse(&sender)?;
		let registration = crate::apps::identity::repositories::node_registrations::get_locked(
			&mut **access.tx,
			tenant,
			receiver.node.as_str(),
			&sender_node,
			true,
		)
		.await?
		.ok_or(NativeError::Forbidden)?;
		let expected_origin = if sender_node.deployment == f.config.deployment {
			f.config.dashboard_origin.as_str()
		} else {
			registration
				.dashboard_origin
				.as_deref()
				.ok_or(NativeError::Forbidden)?
		};
		if !registration.enabled
			|| aidash_domain::preview::origin(expected_origin)?
				!= aidash_domain::preview::origin(origin)?
		{
			return Err(NativeError::Forbidden);
		}
		let record = peer_run_admission(&mut access, run_id, &sender).await?;
		let description: aidash_domain::federation::execution::Description =
			serde_json::from_value(record.description)?;
		if record.node != receiver.node.as_str()
			|| record.tenant != tenant
			|| record.credential_id != credential_id
			|| description.source_subject != source_subject
			|| description.source_node != sender
			|| description.target_node != receiver.to_string()
			|| description.expires_at <= Utc::now()
		{
			return Err(NativeError::Forbidden);
		}
		let persisted =
			crate::apps::execution::models::Run::read_in(&mut **access.tx, run_id, None)
				.await?
				.ok_or(NativeError::Forbidden)?;
		// A delegated Run is fenced by its immutable admission; H does not
		// create a local execution grant for it. The File or Live Working Area
		// read below still checks current mapped-subject policy on every view.
		if persisted.node != receiver.node
			|| persisted.home_node != sender
			|| persisted.task_id != record.task_id
			|| persisted.thread_id != description.task.thread_id
		{
			return Err(NativeError::Forbidden);
		}
		Ok(access)
	}

	async fn resolve(&self, host: &str) -> NativeResult<Resolved> {
		let label = label_of(host, &self.domain).ok_or(NativeError::Forbidden)?;
		let label = PreviewLabel::parse(label)?;
		let row: Option<ResolvedRecord> = crate::database::native::query_as(
			&Query::select()
				.columns([
					Alias::new("id"),
					Alias::new("tenant"),
					Alias::new("kind"),
					Alias::new("area_id"),
					Alias::new("file_id"),
					Alias::new("live_preview_id"),
					Alias::new("handover_request_id"),
					Alias::new("target_port"),
					Alias::new("pod_host"),
				])
				.from(Alias::new("core_previews"))
				.and_where(Expr::col(Alias::new("label")).eq(Expr::value(label.as_str())))
				.limit(1)
				.to_string(PostgresQueryBuilder),
		)
		.columns(&[
			"id",
			"tenant",
			"kind",
			"area_id",
			"file_id",
			"live_preview_id",
			"handover_request_id",
			"target_port",
			"pod_host",
		])
		.fetch_optional(
			self.store
				.pool
				.in_scope(&TenancyScope::Deployment(PREVIEW_SCOPE)),
		)
		.await?;
		let row = row.ok_or(NativeError::Forbidden)?;
		Ok(Resolved {
			tenant: row.tenant,
			preview_id: row.id,
			kind: row.kind,
			area_id: row.area_id,
			file_id: row.file_id,
			live_preview_id: row.live_preview_id,
			handover_request_id: row.handover_request_id,
			target_port: row.target_port.and_then(|port| u16::try_from(port).ok()),
			pod_host: row.pod_host,
		})
	}

	async fn exchange_native(&self, host: &str, ticket: &str) -> NativeResult<Exchange> {
		let preview = self.resolve(host).await?;
		let secret = PreviewSecret::parse(ticket)?;
		let mut tenant = self
			.store
			.pool
			.begin(&TenancyScope::tenant(&preview.tenant)?)
			.await?;
		let consumed: Option<ConsumedTicket> = crate::database::native::query_as(
			&Query::update()
				.table(Alias::new("core_preview_tickets"))
				.value_expr(Alias::new("used_at"), Expr::cust("now()"))
				.and_where(Expr::col(Alias::new("digest")).eq(Expr::value(secret.digest())))
				.and_where(Expr::col(Alias::new("preview_id")).eq(Expr::value(preview.preview_id)))
				.and_where(Expr::col(Alias::new("used_at")).is_null())
				.and_where(Expr::cust("expires_at > now()"))
				.returning([
					Alias::new("preview_id"),
					Alias::new("subject"),
					Alias::new("credential_id"),
					Alias::new("origin"),
					Alias::new("peer_sender"),
					Alias::new("peer_receiver"),
					Alias::new("peer_subject"),
					Alias::new("peer_run_id"),
				])
				.to_string(PostgresQueryBuilder),
		)
		.columns(&[
			"preview_id",
			"subject",
			"credential_id",
			"origin",
			"peer_sender",
			"peer_receiver",
			"peer_subject",
			"peer_run_id",
		])
		.fetch_optional(&mut *tenant)
		.await?;
		let Some(ConsumedTicket {
			preview_id,
			subject,
			credential_id,
			origin,
			peer_sender: sender,
			peer_receiver: receiver,
			peer_subject: source,
			peer_run_id: run_id,
		}) = consumed
		else {
			tenant.rollback().await?;
			return Err(NativeError::Forbidden);
		};
		if preview_id != preview.preview_id {
			tenant.rollback().await?;
			return Err(NativeError::Forbidden);
		}
		let session = PreviewSecret::generate()?;
		let expires_at = Utc::now()
			+ chrono::TimeDelta::try_seconds(aidash_domain::preview::SESSION_SECONDS)
				.expect("Preview session lifetime fits");
		let insert = Query::insert()
			.into_table(Alias::new("core_preview_sessions"))
			.columns(
				[
					"id",
					"tenant",
					"preview_id",
					"subject",
					"credential_id",
					"peer_sender",
					"peer_receiver",
					"peer_subject",
					"peer_run_id",
					"origin",
					"digest",
					"expires_at",
				]
				.map(Alias::new),
			)
			.values(vec![
				Uuid::new_v4().into(),
				preview.tenant.clone().into(),
				preview.preview_id.into(),
				subject.into(),
				credential_id.into(),
				sender.into_value(),
				receiver.into_value(),
				source.into_value(),
				run_id.into_value(),
				origin.into(),
				session.digest().into(),
				expires_at.into(),
			])
			.map_err(NativeError::Invalid)?
			.to_string(PostgresQueryBuilder);
		crate::database::native::query(&insert)
			.execute(&mut *tenant)
			.await?;
		tenant.commit().await?;
		Ok(Exchange {
			cookie: session,
			max_age: aidash_domain::preview::SESSION_SECONDS,
		})
	}

	async fn view_native(&self, host: &str, cookie: &str, path: &str) -> NativeResult<Page> {
		let preview = self.resolve(host).await?;
		if preview.kind != "file" {
			return Err(NativeError::NotFound("preview unavailable".into()));
		}
		let (Some(area_id), Some(file_id)) = (preview.area_id, preview.file_id) else {
			return Err(NativeError::NotFound("preview unavailable".into()));
		};
		let secret = PreviewSecret::parse(cookie)?;
		let session: Option<PreviewSessionRow> = crate::database::native::query_as(
			&Query::select()
				.columns([
					Alias::new("id"),
					Alias::new("subject"),
					Alias::new("credential_id"),
					Alias::new("origin"),
					Alias::new("expires_at"),
					Alias::new("peer_sender"),
					Alias::new("peer_receiver"),
					Alias::new("peer_subject"),
					Alias::new("peer_run_id"),
				])
				.from(Alias::new("core_preview_sessions"))
				.and_where(Expr::col(Alias::new("preview_id")).eq(Expr::value(preview.preview_id)))
				.and_where(Expr::col(Alias::new("digest")).eq(Expr::value(secret.digest())))
				.and_where(Expr::cust("expires_at > CURRENT_TIMESTAMP"))
				.limit(1)
				.to_string(PostgresQueryBuilder),
		)
		.columns(&[
			"id",
			"subject",
			"credential_id",
			"origin",
			"expires_at",
			"peer_sender",
			"peer_receiver",
			"peer_subject",
			"peer_run_id",
		])
		.fetch_optional(
			self.store
				.pool
				.in_scope(&TenancyScope::tenant(&preview.tenant)?),
		)
		.await?;
		let Some(PreviewSessionRow {
			id: session_id,
			subject,
			credential_id,
			origin,
			expires_at,
			peer_sender: sender,
			peer_receiver: receiver,
			peer_subject: source,
			peer_run_id: run_id,
		}) = session
		else {
			return Err(NativeError::Forbidden);
		};
		if (Session { expires_at }).accept(Utc::now()).is_err() {
			return Err(NativeError::Forbidden);
		}
		crate::database::authority_change::enter(&self.store.pool, &preview.tenant).await;
		// The cookie is not authority: re-run the download decision under the
		// stored credential, so a revoked subject stops at the next request.
		let mut access = self
			.viewer_access(
				&preview.tenant,
				subject,
				credential_id,
				&origin,
				(sender, receiver, source, run_id),
			)
			.await?;
		let result = async {
			let area = sessions::load(&mut access, area_id).await?;
			let current = super::super::capabilities::services::operations::pod_files(&area)?;
			let current_root = current
				.iter()
				.find(|entry| entry.file_id == file_id)
				.cloned();
			let (files, root) = match current_root {
				Some(root) => (current, root),
				None => {
					let retained =
						retention::retained_manifest(&self.store, &mut access, area_id, file_id)
							.await?
							.ok_or_else(|| NativeError::NotFound("file unavailable".into()))?;
					let mut files = Vec::with_capacity(retained.len());
					for file in &retained {
						files.push(retained_entry(&mut access, area_id, file).await?);
					}
					let root = files
						.iter()
						.find(|entry| entry.file_id == file_id)
						.cloned()
						.ok_or_else(|| NativeError::NotFound("file unavailable".into()))?;
					(files, root)
				}
			};
			let root_type = application::file_media_type(&root.path, &root.media_type);
			let root_kind = application::media_type(root_type);
			let wanted = relative_path(path)?;
			let entry = if wanted.is_empty() {
				root.clone()
			} else if matches!(root_kind, "text/html" | "application/xhtml+xml") {
				files
					.iter()
					.find(|entry| entry.path == wanted)
					.cloned()
					.ok_or_else(|| NativeError::NotFound("file unavailable".into()))?
			} else {
				return Err(NativeError::NotFound("file unavailable".into()));
			};
			if entry.size > application::MAX_PAGE_BYTES {
				return Err(NativeError::Conflict("FILE_VERSION_TOO_LARGE".into()));
			}
			let bytes = read_all(&self.store, &mut access, &entry).await?;
			let media_type = if entry.file_id == root.file_id {
				match root_kind {
					"text/html" | "application/xhtml+xml" => "text/html; charset=utf-8".to_owned(),
					"application/pdf" => "application/pdf".to_owned(),
					_ => root_type.to_owned(),
				}
			} else {
				application::file_media_type(&entry.path, &entry.media_type).to_owned()
			};
			let content_disposition = (entry.file_id == root.file_id
				&& root_kind == "application/pdf")
				.then(|| "inline".to_owned());
			Ok(Page {
				tenant: preview.tenant.clone(),
				session: session_id,
				frame_ancestor: origin,
				media_type,
				content_disposition,
				bytes,
			})
		}
		.await;
		access.finish(result).await
	}

	async fn served_native(&self, tenant: &str, session: Uuid, bytes: u64) -> NativeResult<()> {
		if bytes == 0 {
			return Ok(());
		}
		let query = Query::update()
			.table(Alias::new("core_preview_sessions"))
			.value_expr(
				Alias::new("served_bytes"),
				Expr::cust_with_values("served_bytes + ?", [bytes as i64]),
			)
			.value_expr(Alias::new("last_seen_at"), Expr::cust("now()"))
			.and_where(Expr::col(Alias::new("id")).eq(Expr::value(session)))
			.to_string(PostgresQueryBuilder);
		crate::database::native::query(&query)
			.execute(self.store.pool.in_scope(&TenancyScope::tenant(tenant)?))
			.await?;
		Ok(())
	}
}

impl Gateway {
	async fn live_native(
		&self,
		host: &str,
		cookie: &str,
		activity: bool,
	) -> NativeResult<Option<application::Proxy>> {
		let resolved = match self.resolve(host).await {
			Ok(resolved) => resolved,
			Err(NativeError::Forbidden) => return Ok(None),
			Err(error) => return Err(error),
		};
		if resolved.kind == aidash_domain::preview::HANDOVER_KIND {
			return self.handover_native(resolved, cookie).await.map(Some);
		}
		if resolved.kind != "live" {
			return Ok(None);
		}
		let live_id = resolved
			.live_preview_id
			.ok_or_else(|| NativeError::NotFound("preview unavailable".into()))?;
		let secret = PreviewSecret::parse(cookie)?;
		let session: Option<PreviewSessionRow> = crate::database::native::query_as(
			&Query::select()
				.columns([
					Alias::new("id"),
					Alias::new("subject"),
					Alias::new("credential_id"),
					Alias::new("origin"),
					Alias::new("expires_at"),
					Alias::new("peer_sender"),
					Alias::new("peer_receiver"),
					Alias::new("peer_subject"),
					Alias::new("peer_run_id"),
				])
				.from(Alias::new("core_preview_sessions"))
				.and_where(Expr::col(Alias::new("preview_id")).eq(Expr::value(resolved.preview_id)))
				.and_where(Expr::col(Alias::new("digest")).eq(Expr::value(secret.digest())))
				.and_where(Expr::cust("expires_at > CURRENT_TIMESTAMP"))
				.limit(1)
				.to_string(PostgresQueryBuilder),
		)
		.columns(&[
			"id",
			"subject",
			"credential_id",
			"origin",
			"expires_at",
			"peer_sender",
			"peer_receiver",
			"peer_subject",
			"peer_run_id",
		])
		.fetch_optional(
			self.store
				.pool
				.in_scope(&TenancyScope::tenant(&resolved.tenant)?),
		)
		.await?;
		let Some(PreviewSessionRow {
			id: session_id,
			subject,
			credential_id,
			origin,
			expires_at,
			peer_sender: sender,
			peer_receiver: receiver,
			peer_subject: source,
			peer_run_id: run_id,
		}) = session
		else {
			return Err(NativeError::Forbidden);
		};
		if (Session { expires_at }).accept(Utc::now()).is_err() {
			return Err(NativeError::Forbidden);
		}
		crate::database::authority_change::enter(&self.store.pool, &resolved.tenant).await;
		let mut access = self
			.viewer_access(
				&resolved.tenant,
				subject,
				credential_id,
				&origin,
				(sender, receiver, source, run_id),
			)
			.await?;
		let now = Utc::now();
		let outcome: NativeResult<aidash_domain::preview::live::LivePreview> = async {
			let row = CoreLivePreviews::objects()
				.filter(CoreLivePreviews::field_id().eq(live_id))
				.select_for_update()
				.all_with_executor(&mut **access.tx)
				.await
				.map_err(reinhardt::core::exception::Error::from)?
				.pop()
				.ok_or(NativeError::Forbidden)?;
			let mut live = super::live_previews::domain(row)?;
			if !matches!(live.state, LiveState::Running | LiveState::Stale) {
				return Err(NativeError::Forbidden);
			}
			if let Some(reason) = live.expired(now) {
				live.stopping(reason);
				CoreLivePreviews::objects()
					.save_with_executor(&mut **access.tx, &super::live_previews::to_row(&live))
					.await
					.map_err(reinhardt::core::exception::Error::from)?;
				return Err(NativeError::Conflict("PREVIEW_EXPIRED".into()));
			}
			// A Node on the Run's chain did not answer its Read Recheck: hold
			// the responses back until a check is confirmed (ADR 0129).
			if live.unconfirmed_since.is_some() {
				return Err(NativeError::Conflict("PREVIEW_UNAVAILABLE".into()));
			}
			// The cookie is not authority: the same Working Area read decides.
			if let Err(error) = sessions::load(&mut access, live.area_id).await {
				live.stopping(StopReason::RunAuthorityRevoked);
				CoreLivePreviews::objects()
					.save_with_executor(&mut **access.tx, &super::live_previews::to_row(&live))
					.await
					.map_err(reinhardt::core::exception::Error::from)?;
				return Err(error);
			}
			if activity && now - live.last_request_at >= chrono::Duration::seconds(60) {
				live.last_request_at = now;
				CoreLivePreviews::objects()
					.save_with_executor(&mut **access.tx, &super::live_previews::to_row(&live))
					.await
					.map_err(reinhardt::core::exception::Error::from)?;
			}
			Ok(live)
		}
		.await;
		let live = access.finish(outcome).await?;
		let pod_host = live
			.pod_host
			.clone()
			.ok_or_else(|| NativeError::NotFound("preview unavailable".into()))?;
		Ok(Some(application::Proxy {
			preview_id: live.id,
			tenant: live.tenant,
			session: session_id,
			frame_ancestor: origin,
			upstream: format!("{pod_host}:{}", live.port),
			screen_token: None,
		}))
	}
}

impl Gateway {
	/// A request to a Browser Handover screen: the session must still belong
	/// to the person at the root of the Run's chain, and the request must
	/// still be open. The Pod address and port never reach the browser.
	async fn handover_native(
		&self,
		resolved: Resolved,
		cookie: &str,
	) -> NativeResult<application::Proxy> {
		let request_id = resolved
			.handover_request_id
			.ok_or_else(|| NativeError::NotFound("preview unavailable".into()))?;
		let port = resolved
			.target_port
			.ok_or_else(|| NativeError::NotFound("preview unavailable".into()))?;
		let secret = PreviewSecret::parse(cookie)?;
		let session: Option<PreviewSessionRow> = crate::database::native::query_as(
			&Query::select()
				.columns([
					Alias::new("id"),
					Alias::new("subject"),
					Alias::new("credential_id"),
					Alias::new("origin"),
					Alias::new("expires_at"),
					Alias::new("peer_sender"),
					Alias::new("peer_receiver"),
					Alias::new("peer_subject"),
					Alias::new("peer_run_id"),
				])
				.from(Alias::new("core_preview_sessions"))
				.and_where(Expr::col(Alias::new("preview_id")).eq(Expr::value(resolved.preview_id)))
				.and_where(Expr::col(Alias::new("digest")).eq(Expr::value(secret.digest())))
				.and_where(Expr::cust("expires_at > CURRENT_TIMESTAMP"))
				.limit(1)
				.to_string(PostgresQueryBuilder),
		)
		.columns(&[
			"id",
			"subject",
			"credential_id",
			"origin",
			"expires_at",
			"peer_sender",
			"peer_receiver",
			"peer_subject",
			"peer_run_id",
		])
		.fetch_optional(
			self.store
				.pool
				.in_scope(&TenancyScope::tenant(&resolved.tenant)?),
		)
		.await?;
		let Some(PreviewSessionRow {
			id: session_id,
			subject,
			credential_id,
			origin,
			expires_at,
			peer_sender: sender,
			peer_receiver: receiver,
			peer_subject: source,
			peer_run_id: run_id,
		}) = session
		else {
			return Err(NativeError::Forbidden);
		};
		if (Session { expires_at }).accept(Utc::now()).is_err() {
			return Err(NativeError::Forbidden);
		}
		crate::database::authority_change::enter(&self.store.pool, &resolved.tenant).await;
		let mut access = self
			.viewer_access(
				&resolved.tenant,
				subject,
				credential_id,
				&origin,
				(sender, receiver, source, run_id),
			)
			.await?;
		let outcome: NativeResult<String> = async {
			// The cookie is not authority: the request must still be open and
			// the session's person must still be the Run's root person.
			let row = handover_request(&mut access, request_id)
				.await?
				.ok_or(NativeError::Forbidden)?;
			if root_person(&self.store, row.run_id, &resolved.tenant)
				.await?
				.as_deref() != Some(access.identity.subject.as_str())
			{
				return Err(NativeError::Forbidden);
			}
			if row.answered
				|| Utc::now()
					>= row.created_at
						+ chrono::Duration::seconds(aidash_domain::browser::HANDOVER_SECONDS)
			{
				return Err(NativeError::Conflict("PREVIEW_EXPIRED".into()));
			}
			let screen =
				crate::apps::execution::services::human_interaction::handover_screen(&row.prompt)?;
			Ok(screen.screen_token)
		}
		.await;
		let screen_token = access.finish(outcome).await?;
		// The address the server resolved when it issued the ticket.
		let pod_host: std::net::IpAddr = resolved
			.pod_host
			.as_deref()
			.and_then(|host| host.parse().ok())
			.ok_or_else(|| NativeError::NotFound("preview unavailable".into()))?;
		let upstream = match pod_host {
			std::net::IpAddr::V4(address) => format!("{address}:{port}"),
			std::net::IpAddr::V6(address) => format!("[{address}]:{port}"),
		};
		Ok(application::Proxy {
			preview_id: resolved.preview_id,
			tenant: resolved.tenant,
			session: session_id,
			frame_ancestor: origin,
			upstream,
			screen_token: Some(screen_token),
		})
	}
}

#[async_trait]
impl application::Authority for Gateway {
	async fn exchange(&self, host: &str, ticket: &str) -> aidash_application::Result<Exchange> {
		self.exchange_native(host, ticket).await.map_err(Into::into)
	}
	async fn view(&self, host: &str, cookie: &str, path: &str) -> aidash_application::Result<Page> {
		self.view_native(host, cookie, path)
			.await
			.map_err(Into::into)
	}
	async fn live(
		&self,
		host: &str,
		cookie: &str,
		activity: bool,
	) -> aidash_application::Result<Option<application::Proxy>> {
		self.live_native(host, cookie, activity)
			.await
			.map_err(Into::into)
	}
	async fn served(
		&self,
		tenant: &str,
		session: Uuid,
		bytes: u64,
	) -> aidash_application::Result<()> {
		self.served_native(tenant, session, bytes)
			.await
			.map_err(Into::into)
	}
}

/// The request path as a manifest-relative path; empty is the Preview's root.
fn relative_path(path: &str) -> NativeResult<String> {
	let path = path.split('?').next().unwrap_or(path);
	let decoded = percent_encoding::percent_decode_str(path)
		.decode_utf8()
		.map_err(|_| NativeError::Invalid("invalid preview path".into()))?;
	let relative = decoded.trim_start_matches('/');
	if relative.is_empty() {
		return Ok(String::new());
	}
	if relative.contains('\\')
		|| relative
			.split('/')
			.any(|part| part.is_empty() || matches!(part, "." | ".."))
	{
		return Err(NativeError::NotFound("file unavailable".into()));
	}
	Ok(relative.to_owned())
}

/// The immutable object behind a held manifest entry.
async fn retained_entry(
	access: &mut Access,
	area_id: Uuid,
	file: &RetainedFile,
) -> NativeResult<FileEntry> {
	let digest: Option<String> = crate::database::native::query_scalar(
		&Query::select()
			.column(Alias::new("digest"))
			.from(Alias::new("core_objects"))
			.and_where(Expr::col(Alias::new("id")).eq(Expr::value(file.file_id)))
			.and_where(Expr::col(Alias::new("tenant")).eq(Expr::value(&access.identity.tenant)))
			.and_where(Expr::col(Alias::new("area_id")).eq(Expr::value(area_id)))
			.and_where(Expr::col(Alias::new("kind")).is_in(["working", "superseded_working"]))
			.limit(1)
			.to_string(PostgresQueryBuilder),
	)
	.scalar_optional(&mut **access.tx)
	.await?;
	Ok(FileEntry {
		file_id: file.file_id,
		path: file.path.clone(),
		digest: digest.ok_or_else(|| NativeError::NotFound("file unavailable".into()))?,
		size: file.size,
		media_type: file.media_type.clone(),
		scope: crate::apps::execution::capabilities::serializers::contracts::FileScope::Working,
		provenance: serde_json::json!({"kind": "working", "area_id": area_id}),
	})
}

async fn read_all(store: &Store, access: &mut Access, entry: &FileEntry) -> NativeResult<Vec<u8>> {
	let mut bytes = Vec::with_capacity(entry.size.min(application::MAX_PAGE_BYTES) as usize);
	while (bytes.len() as u64) < entry.size {
		let chunk = store
			.capabilities
			.read_chunk(access, entry, bytes.len() as u64)
			.await?;
		if chunk.is_empty() {
			return Err(NativeError::Conflict("OBJECT_INTEGRITY".into()));
		}
		bytes.extend_from_slice(&chunk);
	}
	Ok(bytes)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_pod_address_is_a_unicast_address_the_gateway_may_reach() {
		assert!(usable_pod_address("10.1.2.3").is_some());
		assert!(usable_pod_address("fd00::7").is_some());
		for bad in [
			"127.0.0.1",
			"169.254.169.254",
			"0.0.0.0",
			"::1",
			"fe80::1",
			"pod.example",
			"",
		] {
			assert!(usable_pod_address(bad).is_none(), "{bad}");
		}
	}

	#[test]
	fn a_preview_path_is_relative_to_the_manifest() {
		assert_eq!(relative_path("/").unwrap(), "");
		assert_eq!(relative_path("/index.html").unwrap(), "index.html");
		assert_eq!(
			relative_path("/assets/app.js?v=1").unwrap(),
			"assets/app.js"
		);
		assert_eq!(relative_path("/a%20b.svg").unwrap(), "a b.svg");
	}

	#[test]
	fn a_preview_path_never_escapes_the_manifest() {
		for path in ["/../secret", "/a/../b", "/a//b", "/a\\b", "/%2e%2e/secret"] {
			assert!(relative_path(path).is_err(), "{path}");
		}
		assert!(relative_path("/%ff").is_err());
	}
}
