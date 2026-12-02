// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0077_nested_threads", "workspaces")
        .add_dependency("workspaces", "0076_thread_topology")
        .atomic(true)
        .add_operation(Operation::AddColumn {
            table: "threads".into(),
            column: ColumnDefinition::new("card_thread_id", FieldType::Uuid),
            mysql_options: None,
        })
        .add_operation(Operation::AlterColumn {
            table: "threads".into(),
            column: "card_number".into(),
            old_definition: Some(ColumnDefinition::new("card_number", FieldType::BigInteger).with_not_null(true).with_default(Some("0".into()))),
            new_definition: ColumnDefinition::new("card_number", FieldType::BigInteger),
            mysql_options: None,
        })
        // Reinhardt has no PostgreSQL trigger operation.
        .add_operation(Operation::RunSQL {
            sql: include_str!("sql/forward/0077_nested_threads.sql").into(),
            reverse_sql: Some(include_str!("sql/backward/0077_nested_threads.sql").into()),
        })
}
