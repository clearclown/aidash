// reinhardt-migration-source: 1
//! The ORM schema of resumable uploads. Their foreign keys, checks, indexes
//! and Tenant policies are installed by `0202_tus_uploads`.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0203_tus_upload_model_state", "execution")
		.add_dependency("execution", "0202_tus_uploads")
		.state_only(true)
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
			constraints: vec![],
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
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
