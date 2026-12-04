// reinhardt-migration-source: 1
//! The ORM schema for dependency outages. The Tenant root key and the RLS
//! policy are installed by the database-only 0207 migration.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0208_dependency_outages_state", "execution")
		.add_dependency("execution", "0207_dependency_outages")
		.state_only(true)
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "invocations".into(),
			column: ColumnDefinition::new("agent_refusal", FieldType::Boolean)
				.with_not_null(true)
				.with_default(Some("false".into())),
			mysql_options: None,
		})
		.add_operation(Operation::CreateTable {
			name: "dependency_outages".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Text)
					.with_primary_key(true)
					.with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("kind", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Jsonb).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
