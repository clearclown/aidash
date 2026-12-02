// reinhardt-migration-source: 1
//! Scope auxiliary recovery to the Deployment that dispatched the attempt.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0169_auxiliary_dispatch_deployment", "execution")
		.add_dependency("execution", "0168_activation_stream_model_state")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "inference_usage".into(),
			column: ColumnDefinition::new("auxiliary_deployment", FieldType::Text),
			mysql_options: None,
		})
}
