//! File tools on the Scratch Space go through the Runner's bounded `/v2`
//! file routes (#745): reading and searching never touch the Working Area,
//! `file_save` publishes a new revision from the Pod's bytes, a save that
//! does not fit is refused whole, and `file_copy` writes registered files back.
use super::*;

fn seed(p: &Pod) {
	let mut runner = p.runner.lock();
	runner
		.files
		.insert("notes/a.txt".into(), b"alpha\nbeta needle\n".to_vec());
	runner
		.files
		.insert("notes/b.txt".into(), b"gamma\n".to_vec());
}

async fn area(p: &Pod, run: Uuid) -> Value {
	let (status, area) = request(
		&p.app,
		&p.token,
		"GET",
		&format!("/api/executions/{run}/working-area"),
		Value::Null,
	)
	.await;
	assert_eq!(status, 200, "{area}");
	area
}

#[rstest::rstest]
#[tokio::test]
async fn scratch_file_tools_read_search_save_copy_and_remove_through_the_runner(
	#[future] pod: Pod,
) {
	// Arrange: the model reads, searches, saves, copies back and removes.
	let p = pod.await;
	seed(&p);
	let run = p.admit().await;
	let space = p.scratch_space(&run).await;
	p.runner.script([
		call("file_read", json!({"path":"notes/a.txt","max_bytes":8})),
		call(
			"file_search",
			json!({"query":"needle","mode":"literal","scope":"scratch"}),
		),
		call(
			"file_search",
			json!({"query":"notes/","mode":"path","scope":"scratch","glob":"*.txt"}),
		),
		call(
			"file_save",
			json!({"idempotency_key":Uuid::new_v4(),"paths":["notes"],"expected_revision":1}),
		),
		call(
			"file_copy",
			json!({"idempotency_key":Uuid::new_v4(),"paths":["notes/a.txt"],"destination":"copy"}),
		),
		call(
			"file_remove",
			json!({"idempotency_key":Uuid::new_v4(),"paths":["notes/b.txt"],"expected_revision":2}),
		),
	]);

	// Act
	let current = p.drive(run.id).await;

	// Assert: every tool answered from the Pod.
	let results = tool_results(&current);
	let read = result_of(&results, "file_read");
	assert_eq!(read["content"], "alpha\nbe", "{read}");
	assert_eq!(read["next_offset"], 8);
	assert_eq!(read["truncated"], true);
	let searches: Vec<&Value> = results
		.iter()
		.filter(|(name, _)| name == "file_search")
		.map(|(_, result)| result)
		.collect();
	assert_eq!(searches.len(), 2, "{results:?}");
	assert_eq!(
		searches[0]["matches"][0]["path"], "notes/a.txt",
		"{}",
		searches[0]
	);
	assert_eq!(searches[0]["matches"][0]["location"]["line"], 2);
	assert_eq!(searches[0]["matches"][0]["snippet"], "beta needle");
	let paths: Vec<&str> = searches[1]["matches"]
		.as_array()
		.unwrap()
		.iter()
		.map(|item| item["path"].as_str().unwrap())
		.collect();
	assert_eq!(paths, ["notes/a.txt", "notes/b.txt"], "{}", searches[1]);
	let saved = result_of(&results, "file_save");
	assert_eq!(saved["revision"], 2, "{saved}");
	assert_eq!(saved["saved"], json!(["notes/a.txt", "notes/b.txt"]));
	let copied = result_of(&results, "file_copy");
	assert_eq!(copied["copied"][0]["path"], "copy/notes/a.txt", "{copied}");
	let removed = result_of(&results, "file_remove");
	assert_eq!(removed["removed"], json!(["notes/b.txt"]), "{removed}");
	assert_eq!(removed["revision"], 3);
	// The Runner saw only bounded file routes for this Scratch Space.
	let reads = p.runner.bodies("/v2/files/read");
	assert!(
		reads
			.iter()
			.all(|body| body["scratch_space_id"] == space.to_string())
	);
	assert_eq!(reads[0]["limit"], 8);
	let writes = p.runner.bodies("/v2/files/write");
	assert_eq!(writes.len(), 1, "{writes:?}");
	assert_eq!(writes[0]["path"], "copy/notes/a.txt");
	assert_eq!(writes[0]["final"], true);
	assert_eq!(writes[0]["run_id"], run.id.to_string());
	assert_eq!(
		p.runner.lock().files["copy/notes/a.txt"],
		b"alpha\nbeta needle\n"
	);
	assert_eq!(p.runner.calls("/v2/commands/submit"), 0);
	// The Working Area holds the saved file at its digest, not the removed one.
	let area = area(&p, run.id).await;
	assert_eq!(area["revision"], 3);
	let manifest = area["manifest"].as_array().unwrap();
	assert_eq!(manifest.len(), 1, "{area}");
	assert_eq!(manifest[0]["path"], "notes/a.txt");
	assert_eq!(
		manifest[0]["digest"],
		aidash_server::capabilities::objects::digest(b"alpha\nbeta needle\n")
	);
	p.close().await;
}

#[derive(Debug, Clone, Copy)]
enum Unfit {
	TooManyFiles,
	InvalidPath,
	ChangedWhileSaving,
}

/// A save is decided before a byte is copied: a selection that does not fit,
/// names a path the Working Area cannot hold, or changes while it is read is
/// refused whole, and the revision stays.
#[rstest::rstest]
#[case::too_many_files(Unfit::TooManyFiles, "SAVE_LIMIT")]
#[case::invalid_path(Unfit::InvalidPath, "INVALID_PATH")]
#[case::changed_while_saving(Unfit::ChangedWhileSaving, "FILE_CHANGED")]
#[tokio::test]
async fn a_save_that_does_not_fit_saves_nothing(
	#[case] unfit: Unfit,
	#[case] code: &str,
	#[future] pod: Pod,
) {
	let p = pod.await;
	seed(&p);
	{
		let mut runner = p.runner.lock();
		match unfit {
			Unfit::TooManyFiles => runner.manifest_truncated = true,
			Unfit::InvalidPath => runner
				.manifest_extra
				.push(json!({"path":"notes/../../etc/passwd","size":3,"sha256":"00"})),
			Unfit::ChangedWhileSaving => runner.manifest_extra.push(json!({
				"path":"notes/b.txt","size":999,
				"sha256":aidash_server::capabilities::objects::digest(b"gamma\n"),
			})),
		}
	}
	let run = p.admit().await;
	p.runner.script([call(
		"file_save",
		json!({"idempotency_key":Uuid::new_v4(),"paths":["notes"],"expected_revision":1}),
	)]);

	let current = p.drive(run.id).await;

	let results = tool_results(&current);
	let saved = result_of(&results, "file_save");
	assert!(saved.to_string().contains(code), "{unfit:?}: {saved}");
	assert!(saved.to_string().contains("othing was saved"), "{saved}");
	let area = area(&p, run.id).await;
	assert_eq!(area["revision"], 1, "{area}");
	assert_eq!(area["manifest"], json!([]));
	p.close().await;
}

/// A Runner that refuses the copy's write leaves the Scratch Space as it was
/// and the tool says why; nothing is cached for a retry to replay.
#[rstest::rstest]
#[tokio::test]
async fn a_refused_scratch_write_fails_the_copy(#[future] pod: Pod) {
	let p = pod.await;
	seed(&p);
	let run = p.admit().await;
	let key = Uuid::new_v4();
	p.runner.script([
		call(
			"file_save",
			json!({"idempotency_key":Uuid::new_v4(),"paths":["notes/a.txt"],"expected_revision":1}),
		),
		call(
			"file_copy",
			json!({"idempotency_key":key,"paths":["notes/a.txt"],"destination":"out"}),
		),
	]);
	p.runner.lock().write_error = Some(super::runner::refusal(400, "invalid_path"));

	let current = p.drive(run.id).await;

	let results = tool_results(&current);
	let copied = result_of(&results, "file_copy");
	assert!(copied.to_string().contains("INVALID_PATH"), "{copied}");
	assert!(!p.runner.lock().files.contains_key("out/notes/a.txt"));
	assert_eq!(p.runner.calls("/v2/files/write"), 1);
	p.close().await;
}

/// `apply_patch` on a Run with a Pod changes the Scratch Space through the
/// Runner, not the Working Area.
#[rstest::rstest]
#[tokio::test]
async fn a_patch_changes_the_scratch_space_through_the_runner(#[future] pod: Pod) {
	let p = pod.await;
	let run = p.admit().await;
	let space = p.scratch_space(&run).await;
	let input = json!({
		"idempotency_key":Uuid::new_v4(), "expected_revision":1, "preconditions":{},
		"patch":"*** Begin Patch\n*** Add File: added.txt\n+patched line\n*** End Patch",
	});

	let (status, patched) = p
		.post(&format!("/api/executions/{}/patch", run.id), input.clone())
		.await;

	assert_eq!(status, 200, "{patched}");
	assert_eq!(patched["changed"], json!(["added.txt"]));
	assert_eq!(p.runner.lock().files["added.txt"], b"patched line\n");
	let patches = p.runner.bodies("/v2/files/patch");
	assert_eq!(patches[0]["scratch_space_id"], space.to_string());
	assert_eq!(patches[0]["apply"], true);
	// A repeat replays the receipt; nothing is applied twice.
	let (status, replayed) = p
		.post(&format!("/api/executions/{}/patch", run.id), input)
		.await;
	assert_eq!(status, 200, "{replayed}");
	assert_eq!(replayed["changed"], patched["changed"]);
	assert_eq!(
		p.runner
			.bodies("/v2/files/patch")
			.iter()
			.filter(|body| body["apply"] == true)
			.count(),
		1
	);
	let area = area(&p, run.id).await;
	assert_eq!(area["revision"], 1, "the Working Area is unchanged");
	p.close().await;
}

#[rstest::rstest]
#[tokio::test]
async fn a_synced_save_prunes_missing_files_and_replays_the_original_receipt(#[future] pod: Pod) {
	let p = pod.await;
	seed(&p);
	let run = p.admit().await;
	let first = json!({"idempotency_key":Uuid::new_v4(),"paths":["/"],"expected_revision":1});
	let unchanged =
		json!({"idempotency_key":Uuid::new_v4(),"paths":["notes/"],"expected_revision":2});
	let sync = json!({"idempotency_key":Uuid::new_v4(),"paths":["notes/b.txt"],"sync":true,"expected_revision":3});

	// Once the first save has read its bytes, the model asks the Runner to
	// delete b.txt in the Scratch Space. A later sync removes its saved entry.
	p.runner.script([
		call("file_save", first.clone()),
		call("file_save", unchanged),
		call(
			"apply_patch",
			json!({"idempotency_key":Uuid::new_v4(),"expected_revision":3,
			"preconditions":{},"patch":"*** Begin Patch\n*** Delete File: notes/b.txt\n*** End Patch"}),
		),
		call("file_save", sync),
		call("file_save", first),
	]);

	let current = p.drive(run.id).await;

	let saved: Vec<_> = tool_results(&current)
		.into_iter()
		.filter_map(|(name, result)| (name == "file_save").then_some(result))
		.collect();
	assert_eq!(saved.len(), 4, "{saved:?}");
	assert_eq!(saved[0]["saved"], json!(["notes/a.txt", "notes/b.txt"]));
	assert_eq!(saved[1]["unchanged"], 2, "{}", saved[1]);
	assert_eq!(saved[1]["saved"], json!([]));
	assert_eq!(saved[2]["removed"], json!(["notes/b.txt"]), "{}", saved[2]);
	// The envelope identifies this tool call. The saved receipt identifies
	// the original publication, even after subsequent revisions.
	assert_ne!(saved[3]["operation_id"], saved[0]["operation_id"]);
	for field in [
		"area_id",
		"revision",
		"saved",
		"unchanged",
		"removed",
		"skipped_symlinks",
	] {
		assert_eq!(saved[3][field], saved[0][field], "replayed {field}");
	}
	let manifest = p.runner.bodies("/v2/files/manifest");
	assert_eq!(manifest.len(), 3);
	assert_eq!(manifest[2]["missing_ok"], true);
	assert_eq!(p.runner.calls("/v2/files/read"), 2);
	let area = area(&p, run.id).await;
	assert_eq!(area["revision"], saved[2]["revision"]);
	assert_eq!(area["manifest"].as_array().unwrap().len(), 1);
	assert_eq!(area["manifest"][0]["path"], "notes/a.txt");
	p.close().await;
}
