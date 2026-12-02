// reinhardt-migration-source: 1
//! Resumable uploads (tus 1.0, ADR 0168). An upload keeps its received parts
//! as Tenant blobs until it is assembled, so a person can resume it from any
//! API replica, and it counts against Tenant storage until it is removed.
//! PostgreSQL row policies require raw DDL.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0202_tus_uploads", "execution")
		.add_dependency("execution", "0201_retire_area_holds")
		.database_only(true)
		.atomic(true)
		.add_operation(Operation::CreateTable {
			name: "core_tus_uploads".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("owner", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("length", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("received", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("filename", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("media_type", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("sha256", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("claim", FieldType::Text).with_not_null(false),
				ColumnDefinition::new("created_at", FieldType::TimestampTz).with_not_null(true),
				ColumnDefinition::new("expires_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![
				Constraint::Check {
					name: "core_tus_uploads_received_check".into(),
					expression: "received >= 0 AND received <= length".into(),
				},
				Constraint::ForeignKey {
					name: "core_tus_uploads_tenant_fkey".into(),
					columns: vec!["tenant".into()],
					referenced_table: "tenants".into(),
					referenced_columns: vec!["name".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::Restrict,
					deferrable: None,
				},
				Constraint::ForeignKey {
					name: "core_tus_uploads_core_blobs_fkey".into(),
					columns: vec!["tenant".into(), "digest".into()],
					referenced_table: "core_blobs".into(),
					referenced_columns: vec!["tenant".into(), "digest".into()],
					on_delete: ForeignKeyAction::NoAction,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Unique {
					name: "core_tus_uploads_tenant_id_key".into(),
					columns: vec!["tenant".into(), "id".into()],
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateTable {
			name: "core_tus_upload_parts".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("upload_id", FieldType::Uuid).with_not_null(true),
				ColumnDefinition::new("offset", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("size", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("digest", FieldType::Text).with_not_null(true),
			],
			constraints: vec![
				Constraint::Check {
					name: "core_tus_upload_parts_size_check".into(),
					expression: "\"offset\" >= 0 AND size > 0".into(),
				},
				// Every Tenant-owned table references the Tenant root.
				Constraint::ForeignKey {
					name: "core_tus_upload_parts_tenant_fkey".into(),
					columns: vec!["tenant".into()],
					referenced_table: "tenants".into(),
					referenced_columns: vec!["name".into()],
					on_delete: ForeignKeyAction::NoAction,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::ForeignKey {
					name: "core_tus_upload_parts_upload_fkey".into(),
					columns: vec!["tenant".into(), "upload_id".into()],
					referenced_table: "core_tus_uploads".into(),
					referenced_columns: vec!["tenant".into(), "id".into()],
					on_delete: ForeignKeyAction::Cascade,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::ForeignKey {
					name: "core_tus_upload_parts_core_blobs_fkey".into(),
					columns: vec!["tenant".into(), "digest".into()],
					referenced_table: "core_blobs".into(),
					referenced_columns: vec!["tenant".into(), "digest".into()],
					on_delete: ForeignKeyAction::NoAction,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Unique {
					name: "core_tus_upload_parts_offset_key".into(),
					columns: vec!["upload_id".into(), "offset".into()],
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
		.add_operation(Operation::CreateNamedIndex {
			table: "core_tus_uploads".into(),
			name: "core_tus_uploads_tenant_digest".into(),
			columns: vec!["tenant".into(), "digest".into()],
			unique: false,
			index_type: Some(IndexType::BTree),
			where_clause: None,
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
		.add_operation(Operation::CreateNamedIndex {
			table: "core_tus_uploads".into(),
			name: "core_tus_uploads_tenant_expires".into(),
			columns: vec!["tenant".into(), "expires_at".into()],
			unique: false,
			index_type: Some(IndexType::BTree),
			where_clause: None,
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
		.add_operation(Operation::CreateNamedIndex {
			table: "core_tus_upload_parts".into(),
			name: "core_tus_upload_parts_tenant_digest".into(),
			columns: vec!["tenant".into(), "digest".into()],
			unique: false,
			index_type: Some(IndexType::BTree),
			where_clause: None,
			concurrently: false,
			expressions: None,
			mysql_options: None,
			operator_class: None,
		})
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0202_tus_uploads.sql").into(),
			reverse_sql: Some(include_str!("sql/backward/0202_tus_uploads.sql").into()),
		})
}
