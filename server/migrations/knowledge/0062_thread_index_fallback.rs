// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0062_thread_index_fallback", "knowledge")
		.add_dependency("knowledge", "0061_keyless_openai_compatible")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "memory_model_attempts".into(),
			column: ColumnDefinition::new("thread_index_fallback", FieldType::Boolean)
				.with_not_null(true)
				.with_default(Some("false".into())),
			mysql_options: None,
		})
}
