// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;
pub(super) fn migration() -> Migration {
	Migration::new("0225_task_execution_pods", "execution")
		.add_dependency("execution", "0221_drive_read_dependencies_state")
		.add_dependency("workspaces", "0022_scratch_space_model_state")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::CreateTable {
			name: "execution_space_base_versions".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("manifest_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("is_current", FieldType::Boolean).with_not_null(true),
				ColumnDefinition::new("created_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "execution_space_base_versions_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::ForeignKey {
					name: "execution_space_base_versions_space_fk".into(),
					columns: vec!["tenant".into(), "scratch_space_id".into()],
					referenced_table: "scratch_spaces".into(),
					referenced_columns: vec!["tenant".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Unique {
					name: "execution_space_base_versions_digest_key".into(),
					columns: vec!["tenant".into(), "scratch_space_id".into(), "digest".into()],
				},
				Constraint::Unique {
					name: "execution_space_base_versions_identity_key".into(),
					columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
				},
				Constraint::Check {
					name: "execution_space_base_versions_valid".into(),
					expression: "manifest_bytes >= 0".into(),
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "execution_space_base_blobs".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("version_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "execution_space_base_blobs_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::ForeignKey {
					name: "execution_space_base_blobs_space_fk".into(),
					columns: vec!["tenant".into(), "scratch_space_id".into()],
					referenced_table: "scratch_spaces".into(),
					referenced_columns: vec!["tenant".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::ForeignKey {
					name: "execution_space_base_blobs_version_fk".into(),
					columns: vec![
						"tenant".into(),
						"scratch_space_id".into(),
						"version_id".into(),
					],
					referenced_table: "execution_space_base_versions".into(),
					referenced_columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Unique {
					name: "execution_space_base_blobs_digest_key".into(),
					columns: vec!["version_id".into(), "digest".into()],
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "execution_task_layers".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("task_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("task_generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("base_version_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("storage_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("stint_delta", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("last_active_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "execution_task_layers_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::ForeignKey {
					name: "execution_task_layers_space_fk".into(),
					columns: vec!["tenant".into(), "scratch_space_id".into()],
					referenced_table: "scratch_spaces".into(),
					referenced_columns: vec!["tenant".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Unique {
					name: "execution_task_layers_tenant_id_key".into(),
					columns: vec!["tenant".into(), "id".into()],
				},
				Constraint::Unique {
					name: "execution_task_layers_task_key".into(),
					columns: vec!["tenant".into(), "task_id".into()],
				},
				Constraint::Unique {
					name: "execution_task_layers_binding_key".into(),
					columns: vec![
						"tenant".into(),
						"scratch_space_id".into(),
						"task_id".into(),
						"id".into(),
					],
				},
				Constraint::ForeignKey {
					name: "execution_task_layers_base_fk".into(),
					columns: vec![
						"tenant".into(),
						"scratch_space_id".into(),
						"base_version_id".into(),
					],
					referenced_table: "execution_space_base_versions".into(),
					referenced_columns: vec!["tenant".into(), "scratch_space_id".into(), "id".into()],
					on_delete: ForeignKeyAction::NoAction,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Check {
					name: "execution_task_layers_valid".into(),
					expression: "storage_bytes > 0 AND task_generation > 0".into(),
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "execution_task_pods".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("layer_id", FieldType::Uuid).with_not_null(false),
				ColumnDefinition::new("task_id", FieldType::Uuid).with_not_null(false),
				ColumnDefinition::new("generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("image", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("cpu_millis", FieldType::Integer).with_not_null(true),
				ColumnDefinition::new("memory_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("storage_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("lease_expires_at", FieldType::TimestampTz).with_not_null(false),
				ColumnDefinition::new("last_active_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "execution_task_pods_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::ForeignKey {
					name: "execution_task_pods_space_fk".into(),
					columns: vec!["tenant".into(), "scratch_space_id".into()],
					referenced_table: "scratch_spaces".into(),
					referenced_columns: vec!["tenant".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::ForeignKey {
					name: "execution_task_pods_layer_fk".into(),
					columns: vec![
						"tenant".into(),
						"scratch_space_id".into(),
						"task_id".into(),
						"layer_id".into(),
					],
					referenced_table: "execution_task_layers".into(),
					referenced_columns: vec![
						"tenant".into(),
						"scratch_space_id".into(),
						"task_id".into(),
						"id".into(),
					],
					on_delete: ForeignKeyAction::NoAction,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Unique {
					name: "execution_task_pods_layer_key".into(),
					columns: vec!["layer_id".into()],
				},
				Constraint::Check {
					name: "execution_task_pods_valid".into(),
					expression: "generation > 0 AND cpu_millis > 0 AND memory_bytes > 0 AND \
	                    storage_bytes > 0 AND (task_id IS NULL) = (layer_id IS NULL) AND \
	                    state IN \
	                    ('provisioning','pooled','running','draining','stopped','lost') \
	                    AND (state <> 'pooled' OR task_id IS NULL) AND (state <> 'running' \
	                    OR task_id IS NOT NULL)"
						.into(),
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})


		// Checkpoints name their Stint together with its Tenant.
		.add_operation(Operation::AddConstraintDefinition {
			table: "stints".into(),
			constraint: Constraint::Unique {
				name: "stints_tenant_id_key".into(),
				columns: vec!["tenant".into(), "id".into()],
			},
		})
		.add_operation(Operation::CreateTable {
			name: "execution_layer_checkpoints".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("scratch_space_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("layer_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("pod_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("pod_generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("task_generation", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("ended_at", FieldType::TimestampTz).with_not_null(true),
                ColumnDefinition::new("retry_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(false),
			],
			constraints: vec![
				Constraint::ForeignKey { name: "execution_layer_checkpoints_tenant_fkey".into(), columns: vec!["tenant".into()], referenced_table: "tenants".into(), referenced_columns: vec!["name".into()], on_delete: ForeignKeyAction::NoAction, on_update: ForeignKeyAction::NoAction, deferrable: None },
				Constraint::ForeignKey {
					name: "execution_layer_checkpoints_layer_id_fk".into(),
					columns: vec!["tenant".into(), "layer_id".into()],
					referenced_table: "execution_task_layers".into(),
					referenced_columns: vec!["tenant".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::ForeignKey {
					name: "execution_layer_checkpoints_id_fk".into(),
					columns: vec!["tenant".into(), "id".into()],
					referenced_table: "stints".into(),
					referenced_columns: vec!["tenant".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Check {
					name: "execution_layer_checkpoints_state".into(),
					expression: "state IN ('pending','uploaded','saved','network','lost') AND \
	                    ((digest IS NOT NULL) = (state IN ('saved','uploaded')))"
						.into(),
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		// Forced RLS requires PostgreSQL DDL.
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0225_task_execution_pods.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0225_task_execution_pods.sql").into()),
		})
		// The Stint-end trigger is PostgreSQL DDL that Reinhardt Query cannot express.
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0225_layer_checkpoint_trigger.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0225_layer_checkpoint_trigger.sql").into()),
		})
		.add_operation(Operation::CreateIndex {
			table: "execution_space_base_versions".into(),
			columns: vec!["scratch_space_id".into()],
			unique: true,
			index_type: Some(IndexType::BTree),
			where_clause: Some("is_current".into()),
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
}
