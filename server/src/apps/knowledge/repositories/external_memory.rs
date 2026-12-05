//! Canonical external source intake from an authenticated, completed read-only
//! invocation, limited to an explicitly selected Tool version and Connection.
use super::access::Lease;
use crate::{Error, Result, authorization::access::Access, database::native};
use aidash_domain::{
	Run,
	memory::{Evidence, enrollment::ExternalScope},
	registry::{EntityRef, Entry},
	semantic::indexing::content_digest,
	tool::{ToolConfig, providers::ToolDescriptor},
};
use chrono::{DateTime, Utc};
use reinhardt::query::{
	Alias, ColumnRef, Expr, ExprTrait, LockType, PostgresQueryBuilder, Query, QueryStatementBuilder,
};
use serde_json::Value;
use uuid::Uuid;

fn read_only_mcp(entry: &Entry) -> Result<(String, Option<Vec<String>>)> {
	let descriptor = serde_json::from_value::<ToolDescriptor>(entry.config.clone())?;
	match descriptor.transport {
		Some(ToolConfig::Mcp {
			endpoint,
			replay,
			secret: None,
			scopes,
			..
		}) if replay == "read_only" => Ok((endpoint, scopes)),
		_ => Err(Error::Invalid("select an OAuth read-only MCP Tool".into())),
	}
}

async fn require_connection(
	access: &mut Access,
	id: Uuid,
	endpoint: &str,
	declared_scopes: Option<&[String]>,
) -> Result<()> {
	let row = native::query(
		&Query::select()
			.columns(
				[
					"subject",
					"resource",
					"scopes",
					"refresh_expires_at",
					"access_expires_at",
				]
				.map(Alias::new),
			)
			.from(Alias::new("oauth_connections"))
			.and_where(Expr::col("tenant").eq(access.identity.tenant.as_str()))
			.and_where(Expr::col("id").eq(Expr::value(id)))
			.and_where(Expr::col("state").eq("active"))
			.lock(LockType::Share)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_optional(&mut *access.tx)
	.await?
	.ok_or(Error::Forbidden)?;
	let owner: String = row.try_get("subject")?;
	let access_until: Option<DateTime<Utc>> = row.try_get("access_expires_at")?;
	let refresh_until: Option<DateTime<Utc>> = row.try_get("refresh_expires_at")?;
	let granted_scopes: Vec<String> = row.try_get("scopes")?;
	let now = Utc::now();
	if owner != access.identity.subject
		|| (access_until.is_some_and(|until| until <= now)
			&& refresh_until.is_some_and(|until| until <= now))
		|| declared_scopes
			.is_some_and(|scopes| granted_scopes.iter().any(|scope| !scopes.contains(scope)))
	{
		return Err(Error::Forbidden);
	}
	let resource: String = row.try_get("resource")?;
	aidash_domain::oauth_connections::validate_destination(&resource, endpoint)?;
	Ok(())
}

pub(crate) async fn require_scope(access: &mut Access, scope: &ExternalScope) -> Result<()> {
	let entry =
		crate::apps::identity::services::catalog::entry(access, &scope.tool, "tool.invoke").await?;
	let (endpoint, scopes) = read_only_mcp(&entry)?;
	require_connection(access, scope.connection, &endpoint, scopes.as_deref()).await
}

pub(crate) async fn source(
	lease: &mut Lease<'_>,
	thread: Uuid,
	key: &str,
) -> Result<(Evidence, String)> {
	let invocation = native::query(
		&Query::select()
			.columns(["run_id", "tool", "result", "connection_id"].map(Alias::new))
			.from(Alias::new("invocations"))
			.and_where(Expr::col("idempotency_key").eq(key))
			.and_where(Expr::col("status").eq("COMPLETED"))
			.and_where(Expr::col("connection_id").is_not_null())
			.lock(LockType::Share)
			.to_string(PostgresQueryBuilder),
	)
	.fetch_optional(&mut **lease.tx())
	.await?
	.ok_or_else(|| Error::Conflict("memory external source removed".into()))?;
	let run_id: Uuid = invocation.try_get("run_id")?;
	let alias: String = invocation.try_get("tool")?;
	let result: Value = invocation.try_get("result")?;
	if result.is_null() || result.get("error").is_some_and(|error| !error.is_null()) {
		return Err(Error::Forbidden);
	}
	let run: Run = crate::database::query_as(
		&Query::select()
			.column(ColumnRef::Asterisk)
			.from(Alias::new("task_executions"))
			.and_where(Expr::col("id").eq(Expr::value(run_id)))
			.and_where(Expr::col("thread_id").eq(Expr::value(thread)))
			.to_string(PostgresQueryBuilder),
	)
	.fetch_one(&mut **lease.tx())
	.await?;
	let binding = run
		.context
		.binding_snapshot
		.as_ref()
		.and_then(|snapshot| {
			snapshot.bindings.iter().find(|binding| {
				binding.definition.kind == "tool"
					&& binding.excluded_reason.is_none()
					&& binding.alias.as_deref() == Some(alias.as_str())
			})
		})
		.ok_or(Error::Forbidden)?;
	let access = lease.access().ok_or(Error::Forbidden)?;
	if binding.identity.registry_deployment != access.node_id
		|| !Box::pin(access.run_visible(&run)).await?
	{
		return Err(Error::Forbidden);
	}
	let (endpoint, scopes) = read_only_mcp(&binding.definition)?;
	let scope = ExternalScope {
		tool: EntityRef {
			id: binding.identity.id.clone(),
			version: binding.identity.version.clone(),
		},
		connection: invocation.try_get("connection_id")?,
	};
	require_connection(access, scope.connection, &endpoint, scopes.as_deref()).await?;
	let current =
		crate::apps::identity::services::catalog::entry(access, &scope.tool, "tool.invoke").await?;
	if current.config != binding.definition.config {
		return Err(Error::Conflict(
			"memory external Tool version changed".into(),
		));
	}
	let text = serde_json::to_string(&result)?;
	Ok((
		Evidence::ExternalCall {
			run_id,
			key: key.to_owned(),
			scope,
			digest: content_digest(&text),
		},
		text,
	))
}
