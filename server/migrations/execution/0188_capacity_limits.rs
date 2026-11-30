// reinhardt-migration-source: 1
//! Tenant storage and the Scratch Space ceiling become Deployment settings
//! with per-Tenant overrides that Deployment Administrators set (#1168).
//! The physical table; 0189 records its model state.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0188_capacity_limits", "execution")
		.add_dependency("execution", "0187_drive_copy_contract")
		.database_only(true)
		.add_operation(Operation::CreateTable {
			name: "core_capacity_limits".into(),
			columns: vec![
				// Empty for the Deployment's row; otherwise the Tenant it overrides.
				ColumnDefinition::new("tenant", FieldType::Text)
					.with_primary_key(true)
					.with_not_null(true),
				ColumnDefinition::new("retained_bytes", FieldType::BigInteger)
					.with_not_null(false),
				ColumnDefinition::new("scratch_capacity_bytes", FieldType::BigInteger)
					.with_not_null(false),
				ColumnDefinition::new("revision", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("updated_at", FieldType::TimestampTz)
					.with_not_null(true)
					.with_default(Some("CURRENT_TIMESTAMP".into())),
			],
			constraints: vec![
				Constraint::Check {
					name: "core_capacity_limits_positive".into(),
					expression: "(retained_bytes IS NULL OR retained_bytes > 0) AND (scratch_capacity_bytes IS NULL OR scratch_capacity_bytes > 0)".into(),
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
