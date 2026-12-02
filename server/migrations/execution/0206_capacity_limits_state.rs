// reinhardt-migration-source: 1
//! Logical model state; 0188 owns the physical table, its default and check.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0206_capacity_limits_state", "execution")
		.add_dependency("execution", "0205_capacity_limits")
		.state_only(true)
		.atomic(true)
		.add_operation(Operation::CreateTable {
			name: "core_capacity_limits".into(),
			columns: vec![
				ColumnDefinition::new("retained_bytes", FieldType::BigInteger).with_not_null(false),
				ColumnDefinition::new("revision", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("scratch_capacity_bytes", FieldType::BigInteger)
					.with_not_null(false),
				ColumnDefinition::new("tenant", FieldType::Text)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("updated_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
