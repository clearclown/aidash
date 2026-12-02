// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;
pub(super) fn migration() -> Migration {
	Migration::new("0226_task_execution_pod_state", "execution")
		.add_dependency("execution", "0225_task_execution_pods")
		.state_only(true)
		.atomic(true)
		.add_operation(Operation::CreateTable {
			name: "execution_space_base_versions".into(),
			columns: vec![
				ColumnDefinition::new("created_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("is_current", FieldType::Boolean).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("manifest_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "execution_space_base_blobs".into(),
			columns: vec![
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("version_id", FieldType::Uuid).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "execution_task_layers".into(),
			columns: vec![
				ColumnDefinition::new("base_version_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("last_active_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("stint_delta", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("storage_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("task_generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("task_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "execution_task_pods".into(),
			columns: vec![
				ColumnDefinition::new("cpu_millis", FieldType::Integer).with_not_null(true),
				ColumnDefinition::new("generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("image", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("last_active_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("layer_id", FieldType::Uuid).with_not_null(false),
				ColumnDefinition::new("lease_expires_at", FieldType::TimestampTz)
					.with_not_null(false),
				ColumnDefinition::new("memory_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("storage_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("task_id", FieldType::Uuid).with_not_null(false),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "execution_layer_checkpoints".into(),
			columns: vec![
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("ended_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("retry_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("layer_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("pod_generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("pod_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("task_generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
