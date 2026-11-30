//! Upload, immutable mounts, parser dispatch and receipt recovery share current authority.
use crate::{
	Error, Result,
	ports::capabilities::references::{ReferenceRepository, ReferenceScope},
};
use aidash_domain::{
	capabilities::{
		ReferenceAttachment,
		operations::{FileScope, MountedFile as FileEntry},
		records::Record,
		references::{
			EXTRACTION_SUFFIX, REFERENCE_SET_ROOT,
			lifecycle::{
				self, Added, FromUpload, Readability, Reference, Upload, finish_extraction,
			},
		},
	},
	registry::AgentConfig,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use serde_json::{Value, json};
use uuid::Uuid;
/// Loads a Reference record. Only a write needs the row exclusively. A read
/// stays shared so a person opening a file never waits for a step that holds a
/// copy of it, and a step never waits on its own outer transaction.
async fn load(scope: &mut dyn ReferenceScope, id: Uuid, shared: bool) -> Result<Record> {
	if shared {
		scope
			.load_many(&[id])
			.await?
			.into_iter()
			.next()
			.ok_or_else(|| Error::NotFound("resource unavailable".into()))
	} else {
		scope.load(id).await
	}
}
fn unusable(record: &Record) -> bool {
	matches!(record.state.as_str(), "revoked" | "expired")
}
pub async fn get(scope: &mut dyn ReferenceScope, id: Uuid, action: &str) -> Result<Record> {
	let record = load(scope, id, action == "reference.read").await?;
	if record.owner != scope.principal() || unusable(&record) {
		return Err(Error::NotFound("reference unavailable".into()));
	}
	scope
		.require(id, &record.owner, action)
		.await
		.map_err(|_| Error::NotFound("reference unavailable".into()))?;
	Ok(record)
}
/// The record of a Reference its caller may revoke. Unlike `get`, this does not
/// require the caller to be the uploader: the Tenant's policy decides who holds
/// `reference.delete` on it (#826), so a file stays stoppable after its uploader
/// leaves. Anyone the policy refuses gets the same `NotFound` as for a missing
/// file, so they cannot learn that it exists. Reading stays with the uploader.
async fn revocable(scope: &mut dyn ReferenceScope, id: Uuid, shared: bool) -> Result<Record> {
	let record = load(scope, id, shared).await?;
	if unusable(&record) {
		return Err(Error::NotFound("reference unavailable".into()));
	}
	scope
		.require(id, &record.owner, "reference.delete")
		.await
		.map_err(|_| Error::NotFound("reference unavailable".into()))?;
	Ok(record)
}
/// What a person about to revoke needs to know: the revision to send back and
/// the state. It is the record, so the caller must pick those fields; it never
/// carries content, and it needs `reference.delete`, not `reference.read`.
pub async fn revocation(scope: &mut dyn ReferenceScope, id: Uuid) -> Result<Record> {
	revocable(scope, id, true).await
}
pub async fn inspect(scope: &mut dyn ReferenceScope, id: Uuid) -> Result<Reference> {
	Ok(lifecycle::view(&get(scope, id, "reference.read").await?)?)
}
/// Make a finished upload (tus 1.0, ADR 0168) a Reference file. The upload's
/// bytes become the original as they are, without a second copy; a subject's
/// file with the same content is returned instead of a duplicate. Taking the
/// same upload again answers with the Reference it became.
pub async fn from_upload(scope: &mut dyn ReferenceScope, input: FromUpload) -> Result<Added> {
	if !scope.limits()?.admission {
		return Err(Error::Conflict("CAPABILITIES_DISABLED".into()));
	}
	scope.require_upload().await?;
	let file = scope.uploaded(input.upload_id).await?;
	let path = input.path.unwrap_or_else(|| file.filename.clone());
	// The Source refuses a path its extraction could collide with, so refuse it
	// here rather than add a file that no Source can bind.
	if !aidash_domain::capabilities::references::valid_path(&path) {
		return Err(Error::Invalid("INVALID_PATH".into()));
	}
	let added = |reference: Reference, reused: bool| Added {
		attachment: ReferenceAttachment {
			reference_id: reference.reference_id,
			digest: reference.digest.clone(),
			path: path.clone(),
		},
		reference,
		reused,
	};
	if let Some(claim) = &file.claim {
		let id = serde_json::from_value::<Uuid>(claim["reference_id"].clone())
			.map_err(|_| Error::Conflict("UPLOAD_CLAIMED".into()))?;
		let reused = claim["reused"] == true;
		return Ok(added(inspect(scope, id).await?, reused));
	}
	if let Some(existing) = scope.find_existing(&file.digest).await? {
		scope
			.claim_upload(
				file.id,
				&json!({"reference_id": existing.id, "reused": true}),
			)
			.await?;
		return Ok(added(lifecycle::view(&existing)?, true));
	}
	let media_type = if lifecycle::is_reference_media_type(&file.media_type) {
		file.media_type.clone()
	} else {
		lifecycle::sniffed_media_type(&file.prefix).to_owned()
	};
	let upload = Upload {
		idempotency_key: file.id,
		name: file.filename.clone(),
		media_type,
		size: file.size,
		digest: file.digest.clone(),
	};
	lifecycle::validate_upload(&upload)?;
	let id = Uuid::new_v4();
	let (file_id, digest) = scope
		.adopt_upload(file.id, &json!({"reference_id": id, "reused": false}))
		.await?;
	let mut record = scope
		.insert(
			id,
			"uploading",
			json!({"input":upload,"identity":scope.identity(),"uploaded_bytes":upload.size}),
			None,
		)
		.await?;
	let original = FileEntry {
		file_id,
		path: upload.name,
		digest,
		size: upload.size,
		media_type: upload.media_type,
		scope: FileScope::References,
		provenance: json!({"kind":"reference","id":id}),
	};
	let complete = file.prefix.len() as u64 == file.size;
	settle(&mut record, &original, &file.prefix, complete);
	scope.update(&mut record).await?;
	Ok(added(lifecycle::view(&record)?, false))
}
/// Text is ready at once. Only a file the parser must open waits for a Pod.
/// The type is judged by the file's first bytes, so a file of any size is
/// never read whole into memory to decide it.
fn settle(record: &mut Record, original: &FileEntry, prefix: &[u8], complete: bool) {
	record.data["original"] = json!(original);
	record.expires_at = None;
	match lifecycle::readability_of_prefix(prefix, complete) {
		Readability::Parser => {
			record.data["operation_id"] = json!(Uuid::new_v4());
			record.state = "extracting".into();
		}
		Readability::Text => {
			record.data["plain_text"] = json!(true);
			record.data["extraction_state"] = json!("ready");
			record.state = "ready".into();
		}
		Readability::Unsupported => {
			record.data["extraction_state"] = json!("unsupported");
			record.state = "ready".into();
		}
	}
}
pub async fn revoke(scope: &mut dyn ReferenceScope, id: Uuid, revision: i64) -> Result<()> {
	let mut record = revocable(scope, id, false).await?;
	if record.revision != revision {
		return Err(Error::Conflict("REFERENCE_CHANGED".into()));
	}
	record.state = "revoked".into();
	record.expires_at = Some(Utc::now());
	scope.update(&mut record).await
}
/// Revoking one file refuses new Runs of every Agent version that binds it,
/// and the error names the file's path, so a Run never starts with part of
/// its Reference set missing (ADR 0114). Run start checks this; the file tools
/// then read the set through [`bound_files`].
pub async fn require_bound(scope: &mut dyn ReferenceScope, config: &AgentConfig) -> Result<()> {
	if config.reference_attachments.is_empty() {
		return Ok(());
	}
	let ids = config
		.reference_attachments
		.iter()
		.map(|attachment| attachment.reference_id)
		.collect::<Vec<_>>();
	let records = scope
		.load_many(&ids)
		.await?
		.into_iter()
		.map(|record| (record.id, record))
		.collect::<std::collections::BTreeMap<_, _>>();
	for attachment in &config.reference_attachments {
		let record = records
			.get(&attachment.reference_id)
			.filter(|record| !matches!(record.state.as_str(), "revoked" | "expired"))
			.ok_or_else(|| {
				Error::NotFound(format!("reference unavailable: {}", attachment.path))
			})?;
		if record.state != "ready" {
			return Err(Error::Conflict("REFERENCE_NOT_READY".into()));
		}
	}
	Ok(())
}
/// A Run reads the Reference files its Agent version binds. Run admission has
/// already established that this person may run that version, whose Sources are
/// approved, so neither the uploader nor a `reference.read` grant is asked for
/// here (ADR 0114). Only a revoked or removed file stops it.
pub async fn bound_files(
	scope: &mut dyn ReferenceScope,
	config: &AgentConfig,
) -> Result<Vec<FileEntry>> {
	let limits = scope.limits()?;
	if config.reference_attachments.len() > limits.reference_files
		|| (!config.reference_attachments.is_empty() && !config.core_capabilities.files)
	{
		return Err(Error::Invalid("REFERENCE_SET_LIMIT".into()));
	}
	let mut files = Vec::new();
	let mut text = 0;
	let ids = config
		.reference_attachments
		.iter()
		.map(|attachment| attachment.reference_id)
		.collect::<Vec<_>>();
	if ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len() {
		return Err(Error::Invalid("DUPLICATE_REFERENCE".into()));
	}
	let records = scope
		.load_many(&ids)
		.await?
		.into_iter()
		.map(|record| (record.id, record))
		.collect::<std::collections::BTreeMap<_, _>>();
	for attachment in &config.reference_attachments {
		let Some(record) = records
			.get(&attachment.reference_id)
			.filter(|record| record.state == "ready")
		else {
			continue;
		};
		let mut original: FileEntry = serde_json::from_value(record.data["original"].clone())?;
		if original.size > limits.reference_bytes {
			return Err(Error::Invalid("REFERENCE_SET_LIMIT".into()));
		}
		if original.digest != attachment.digest {
			return Err(Error::Conflict("REFERENCE_CHANGED".into()));
		}
		text += lifecycle::text_bytes(&record.data);
		let path = format!("{REFERENCE_SET_ROOT}/{}", attachment.path);
		if let Some(mut extracted) =
			serde_json::from_value::<Option<FileEntry>>(record.data["extraction"].clone())?
		{
			extracted.path = format!("{path}{EXTRACTION_SUFFIX}");
			files.push(extracted);
		}
		original.path = path;
		files.push(original);
	}
	if text > limits.reference_text_bytes as u64 {
		return Err(Error::Invalid("REFERENCE_SET_LIMIT".into()));
	}
	if aidash_domain::capabilities::operations::has_input_path_collision(&files) {
		return Err(Error::Invalid("REFERENCE_PATH_COLLISION".into()));
	}
	Ok(files)
}
pub async fn drive(repository: &dyn ReferenceRepository, id: Uuid) -> Result<()> {
	let snapshot = repository.snapshot(id).await?;
	let mut scope = repository.begin(&snapshot).await?;
	let limits = scope.limits()?;
	let result=Box::pin(async {
        let mut record=get(&mut *scope,id,"reference.upload").await?;
        if record.state!="extracting" {return Ok(());}
        let original:FileEntry=serde_json::from_value(record.data["original"].clone())?;
        let operation:Uuid=serde_json::from_value(record.data["operation_id"].clone())?;
        let path=format!("/v1/operations/{operation}");
        let digest=aidash_domain::registry::rules::digest(&json!(["extract/1",id,original]));
        if !limits.admission && record.data["instance"].is_null() {
            // No dispatch intent was committed, so rollback can stop this
            // upload without contacting or starting an execution environment.
            record.state="ready".into();record.expires_at=None;
            record.data["extraction_state"]=json!("admission_disabled");
            return scope.update(&mut record).await;
        }
        // JSON can expand each text byte to six escaped bytes. Pin the budget
        // with the dispatch intent so a lost reply never changes its request.
        let text_budget=lifecycle::text_budget(&record,limits.reference_file_text_bytes,limits.output_bytes);
        if limits.admission && text_budget<4 && record.data["instance"].is_null() {
            record.state="ready".into();record.expires_at=None;
            record.data["extraction_state"]=json!("output_limit");
            return scope.update(&mut record).await;
        }
        let health=if limits.admission {
            match scope.verified_health().await {
                Ok(health)=>health,
                Err(_)=>{
                    // Keep the original and retry after whoever runs the Deployment repairs the
                    // deployment; never start a parser under different limits.
                    record.data["extraction_state"]=json!("runtime_unavailable");
                    return scope.update(&mut record).await;
                }
            }
        } else { scope.request("GET","/v1/health",None).await? };
        let image=limits.runner_image.as_deref().ok_or(Error::Forbidden)?;
        if health["verified"]!=true||health["image"]!=image {return Err(Error::Conflict("EXTRACTOR_UNAVAILABLE".into()));}
        if record.data["instance"].is_null() {
            // The admission intent survives a lost HTTP reply. Retrying this
            // immutable operation identity only observes or resumes that parser.
            record.data["instance"]=health["instance"].clone();
            record.data["dispatch_pending"]=json!(true);
            record.data["text_budget"]=json!(text_budget);
            return scope.update(&mut record).await;
        }
        if record.data["instance"]!=health["instance"] {record.state="failed".into();record.data["extraction_state"]=json!("runtime_lost");return scope.update(&mut record).await;}
        let observed=if !limits.admission {
            // An intent may have reached the runner before a lost reply.
            // Cancel by its immutable identity; never submit or stage anew.
            scope.request("POST",&format!("{path}/cancel"),None).await?
        } else if record.data["dispatch_pending"]==true {
            scope.request("POST","/v1/operations",Some(json!({"operation_id":operation,"area_id":id,"epoch":1,"digest":digest,"kind":"shell","code":format!("python -I /opt/aidash/extract.py {} {} {}",text_budget,limits.reference_pages,limits.reference_bytes),"seconds":limits.operation_seconds,"files":[{"file_id":original.file_id,"path":"original","scope":"references","size":original.size,"digest":original.digest}]}))).await?
        } else {scope.request("GET",&path,None).await?};
        match observed["status"].as_str() {
            Some("awaiting_files")=>{
                let mut offset=0;
                while offset<original.size {
                    let bytes=scope.read_chunk(&original,offset).await?;
                    scope.request("POST",&format!("{path}/inputs/{}?offset={offset}",original.file_id),Some(json!({"data":STANDARD.encode(&bytes)}))).await?;
                    offset+=bytes.len() as u64;
                }
                scope.request("POST",&format!("{path}/start"),None).await?;
                record.data["dispatch_pending"]=json!(false);
            }
            Some("completed") if observed["termination_confirmed"]==true=>{
                if observed["truncated"]==true {
                    finish_extraction(&mut record,"output_limit",&digest);
                    return scope.update(&mut record).await;
                }
                if !limits.admission {
                    finish_extraction(&mut record,"admission_disabled",&digest);
                    return scope.update(&mut record).await;
                }
                let bytes=STANDARD.decode(observed["stdout"].as_str().ok_or(Error::Forbidden)?).map_err(|_|Error::Invalid("EXTRACTION_RESULT".into()))?;
                let maximum=(limits.reference_file_text_bytes*6+lifecycle::OUTPUT_OVERHEAD as usize).min(limits.output_bytes as usize);
                if bytes.len()>maximum {
                    finish_extraction(&mut record,"output_limit",&digest);
                    return scope.update(&mut record).await;
                }
                let extracted:Value=match serde_json::from_slice(&bytes) {
                    Ok(value)=>value,
                    Err(_)=>{
                        finish_extraction(&mut record,"extraction_failed",&digest);
                        return scope.update(&mut record).await;
                    }
                };
                let (Some(text),Some(state))=(extracted["text"].as_str(),extracted["state"].as_str()) else {
                    finish_extraction(&mut record,"extraction_failed",&digest);
                    return scope.update(&mut record).await;
                };
                if text.len()>limits.reference_file_text_bytes || !lifecycle::extraction_state_supported(state) {
                    finish_extraction(&mut record,"output_limit",&digest);
                    return scope.update(&mut record).await;
                }
                if !text.is_empty() {
                    let (file_id,digest)=scope.put("reference_extraction",text.as_bytes()).await?;
                    record.data["extraction"]=json!(FileEntry{file_id,path:"extracted.txt".into(),size:text.len() as u64,digest,media_type:"text/plain; charset=utf-8".into(),scope:FileScope::References,provenance:json!({"kind":"reference","id":id,"locations":"page or sheet/cell labels in the extracted text"})});
                }
                let pages:Vec<u32>=serde_json::from_value(extracted["pages_without_text"].clone()).unwrap_or_default();
                record.data["pages_without_text"]=json!(pages);
                record.data["page_count"]=extracted["page_count"].clone();
                finish_extraction(&mut record,state,&digest);
            }
            Some("failed"|"cancelled") if observed["termination_confirmed"]==true=>{
                finish_extraction(&mut record,if limits.admission {"extraction_failed"} else {"admission_disabled"},&digest);
            }
            Some("uncertain"|"absent")=>{record.state="ready".into();record.expires_at=None;record.data["extraction_state"]=json!(if limits.admission {"extraction_failed"} else {"admission_disabled"});}
            Some("accepted"|"starting"|"running"|"finishing"|"cancelling")=>{record.data["dispatch_pending"]=json!(false);}
            _=>return Err(Error::Conflict("EXTRACTION_STATE_UNAVAILABLE".into())),
        }
        scope.update(&mut record).await
    }).await;
	scope.finish(result).await
}
#[derive(Default)]
pub struct Cursor {
	active: Uuid,
	receipt: Uuid,
}
pub async fn sweep(repository: &dyn ReferenceRepository, cursor: &mut Cursor) -> Result<()> {
	let ids = repository.active(cursor.active).await?;
	if ids.is_empty() {
		cursor.active = Uuid::nil();
	}
	for id in ids {
		cursor.active = id;
		if let Err(error) = Box::pin(drive(repository, id)).await {
			tracing::warn!(%id,%error,"reference extraction pending");
		}
	}
	let receipts = repository.receipts(cursor.receipt).await?;
	cursor.receipt = lifecycle::next_receipt_cursor(&receipts);
	for (id, data) in receipts {
		// One unreadable row must not hold back the rest of the batch.
		let operation: Uuid = match serde_json::from_value(data["operation_id"].clone()) {
			Ok(operation) => operation,
			Err(error) => {
				metrics::counter!(
					"aidash_background_service_failures_total",
					"service" => "capabilities.references"
				)
				.increment(1);
				tracing::warn!(%id,%error,"skipping a reference receipt that cannot be read");
				continue;
			}
		};
		if repository
			.request(
				"POST",
				&format!("/v1/operations/{operation}/ack"),
				Some(json!({"digest":data["runner_digest"]})),
			)
			.await
			.is_ok()
		{
			repository.acknowledge(id).await?;
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests;
