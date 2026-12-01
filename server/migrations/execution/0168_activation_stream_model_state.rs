// reinhardt-migration-source: 1
//! Keep the activation lookup index physical, outside the ORM model state.
//! The model does not declare this composite partial index. This checkpoint
//! retains it in PostgreSQL while preventing makemigrations from
//! proposing its removal.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0168_activation_stream_model_state", "execution")
		.add_dependency("execution", "0167_activation_stream_position")
		.state_only(true)
		.add_operation(Operation::DropNamedIndex {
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
