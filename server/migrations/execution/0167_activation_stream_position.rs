// reinhardt-migration-source: 1
//! Where an obligation's live activation message sits in the stream (#1203).
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0167_activation_stream_position", "execution")
		.add_dependency("execution", "0166_scope_connection_debits")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "run_activations".into(),
			column: ColumnDefinition::new("published_seq", FieldType::BigInteger)
				.with_not_null(false),
			mysql_options: None,
		})
		.add_operation(Operation::AddColumn {
			table: "run_activations".into(),
			column: ColumnDefinition::new("published_stream", FieldType::TimestampTz)
				.with_not_null(false),
			mysql_options: None,
		})
		.add_operation(Operation::CreateNamedIndex {
			table: "run_activations".to_owned(),
			name: "activation_published".to_owned(),
			columns: vec!["published_seq".to_owned(), "generation".to_owned()],
			unique: false,
			index_type: Some(IndexType::BTree),
			where_clause: Some("(state = 'pending'::text AND published_at IS NOT NULL)".to_owned()),
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
}
