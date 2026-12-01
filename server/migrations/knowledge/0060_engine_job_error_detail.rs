// reinhardt-migration-source: 1
// Built-in Memory extraction keeps the facts it can admit (#1163): an engine
// job records the text of the error that ended its last attempt, at most 512
// bytes, beside the fixed `last_error` code, and how many extracted facts a
// completed job dropped. Existing rows have no text and dropped none.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0060_engine_job_error_detail", "knowledge")
		.add_dependency("knowledge", "0059_threads_state")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "memory_engine_jobs".into(),
			column: ColumnDefinition::new("last_error_detail", FieldType::Text)
				.with_not_null(false),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "memory_engine_jobs".into(),
			column: ColumnDefinition::new("dropped_facts", FieldType::Integer)
				.with_not_null(true)
				.with_default(Some("0".to_owned())),
			mysql_options: None,
		})
}
