//! A fake Authentication Server behind the real mTLS gRPC client (Issue
//! #1127). It keeps one Account's state the way the Authentication Server
//! does (ADR 0132): suspending raises the suspension epoch, and restoring with
//! `resume_paused_work` marks that epoch resumable. Tests drive the product
//! through the real `aidash_integrations::authentication::Client`, so the
//! client's validity reuse (ADR 0130) and refusal rules are the product's own.
use aidash_integrations::authentication::{
	Client, Settings,
	proto::{
		self,
		authentication_validity_server::{AuthenticationValidity, AuthenticationValidityServer},
	},
};
use rcgen::{BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use reinhardt::grpc::{
	GrpcServerTlsConfig,
	tonic::{self, Request, Response, Status},
};
use std::sync::{
	Arc, Mutex,
	atomic::{AtomicUsize, Ordering},
};
use tokio_stream::wrappers::TcpListenerStream;
use uuid::Uuid;

pub const ISSUER: &str = "https://accounts.google.com";

#[derive(Default)]
pub struct Account {
	pub suspended: bool,
	pub suspension_epoch: u64,
	pub resumable: Vec<u64>,
	/// The server answers `unavailable` while this is set.
	pub unavailable: bool,
}

#[derive(Clone)]
pub struct Peer {
	pub source: Uuid,
	pub account_id: Uuid,
	pub session: Uuid,
	pub account: Arc<Mutex<Account>>,
	pub origin_calls: Arc<AtomicUsize>,
	pub interactive_calls: Arc<AtomicUsize>,
}

impl Peer {
	pub fn new(source: Uuid) -> Self {
		Self {
			source,
			account_id: Uuid::new_v4(),
			session: Uuid::new_v4(),
			account: Default::default(),
			origin_calls: Default::default(),
			interactive_calls: Default::default(),
		}
	}
	/// `SuspendAccount`: a new suspension epoch.
	pub fn suspend(&self) {
		let mut account = self.account.lock().unwrap();
		account.suspended = true;
		account.suspension_epoch += 1;
	}
	/// `RestoreAccount`: eligibility returns; with `resume_paused_work` the
	/// current suspension epoch becomes resumable.
	pub fn restore(&self, resume_paused_work: bool) {
		let mut account = self.account.lock().unwrap();
		if resume_paused_work && account.suspended {
			let epoch = account.suspension_epoch;
			if !account.resumable.contains(&epoch) {
				account.resumable.push(epoch);
			}
		}
		account.suspended = false;
	}
	pub fn set_unavailable(&self, unavailable: bool) {
		self.account.lock().unwrap().unavailable = unavailable;
	}
	pub fn origin_calls(&self) -> usize {
		self.origin_calls.load(Ordering::SeqCst)
	}
	pub fn interactive_calls(&self) -> usize {
		self.interactive_calls.load(Ordering::SeqCst)
	}
	fn validity(&self) -> proto::ValidityResponse {
		let account = self.account.lock().unwrap();
		let reason = if account.unavailable {
			"unavailable"
		} else if account.suspended {
			"account_suspended"
		} else {
			""
		};
		proto::ValidityResponse {
			active: reason.is_empty(),
			reason: reason.into(),
			source_identity_id: self.source.to_string(),
			account_id: self.account_id.to_string(),
			source_issuer: ISSUER.into(),
			source_subject: "suspension-fixture".into(),
			suspension_epoch: Some(account.suspension_epoch),
			source_disable_epoch: 0,
			resumable_suspension_epochs: account.resumable.clone(),
			usable_sign_in_method_count: None,
		}
	}
}

#[tonic::async_trait]
impl AuthenticationValidity for Peer {
	async fn validate_interactive(
		&self,
		request: Request<proto::ValidateInteractiveRequest>,
	) -> Result<Response<proto::ValidityResponse>, Status> {
		self.interactive_calls.fetch_add(1, Ordering::SeqCst);
		let request = request.into_inner();
		assert_eq!(request.external_identity_id, self.source.to_string());
		assert_eq!(request.product_session_id, self.session.to_string());
		Ok(Response::new(self.validity()))
	}
	async fn validate_origin(
		&self,
		request: Request<proto::ValidateOriginRequest>,
	) -> Result<Response<proto::ValidityResponse>, Status> {
		self.origin_calls.fetch_add(1, Ordering::SeqCst);
		assert_eq!(
			request.into_inner().external_identity_id,
			self.source.to_string()
		);
		Ok(Response::new(self.validity()))
	}
}

/// Stops the fake server when dropped.
pub struct Server(tokio::task::JoinHandle<Result<(), tonic::transport::Error>>);
impl Drop for Server {
	fn drop(&mut self) {
		self.0.abort();
	}
}

/// Serve `peer` over mTLS and return a real client for it that reuses a
/// successful check for `validity_cache_seconds`.
pub async fn serve(peer: &Peer, validity_cache_seconds: u64) -> (Client, Server) {
	let mut params = CertificateParams::default();
	params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
	let key = KeyPair::generate().unwrap();
	let ca = params.self_signed(&key).unwrap().pem();
	let issuer = Issuer::new(params, key);
	let leaf = |server| {
		let mut params = CertificateParams::new(vec!["authentication.internal".into()]).unwrap();
		params.extended_key_usages = vec![if server {
			ExtendedKeyUsagePurpose::ServerAuth
		} else {
			ExtendedKeyUsagePurpose::ClientAuth
		}];
		let key = KeyPair::generate().unwrap();
		(
			params.signed_by(&key, &issuer).unwrap().pem(),
			key.serialize_pem(),
		)
	};
	let (cert, key) = leaf(true);
	let mut server = GrpcServerTlsConfig::new(cert, key, ca.clone())
		.configure(tonic::transport::Server::builder())
		.unwrap();
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let endpoint = format!("https://{}", listener.local_addr().unwrap());
	let handle = tokio::spawn(
		server
			.add_service(AuthenticationValidityServer::new(peer.clone()))
			.serve_with_incoming(TcpListenerStream::new(listener)),
	);
	let (cert, key) = leaf(false);
	let client = Client::new(Settings {
		endpoint,
		server_domain: "authentication.internal".into(),
		ca_certificate: ca.into_bytes(),
		client_certificate: cert.into_bytes(),
		client_private_key: key.into_bytes(),
		product_client_id: "fixture".into(),
	})
	.unwrap()
	.with_validity_cache_seconds(validity_cache_seconds);
	(client, Server(handle))
}

/// Settings that admit identities of [`ISSUER`] through common sign-in.
pub fn issuers(
	validity_cache_seconds: u64,
) -> aidash_server::apps::identity::serializers::settings::CommonAuthSettings {
	aidash_server::apps::identity::serializers::settings::CommonAuthSettings {
		grpc_endpoint: "https://authentication.internal".into(),
		server_domain: "authentication.internal".into(),
		ca_certificate_file: "fixture-ca".into(),
		client_certificate_file: "fixture-client".into(),
		client_private_key_file: "fixture-key".into(),
		validity_cache_seconds,
		source_issuers: [(ISSUER.into(), String::new())].into(),
	}
}
