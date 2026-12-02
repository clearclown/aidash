// reinhardt-migration-source: 1
// ORM state for Saved Site Sign-ins. The tenant reference and the check stay
// database-only in 0124, following the 0045/0046 precedent.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0126_site_signins_state", "identity")
		.add_dependency("identity", "0125_site_signins_rls")
		.atomic(true)
		.state_only(true)
		.database_only(false)
		.add_operation(Operation::CreateTable {
			name: "site_signins".into(),
			columns: vec![
				ColumnDefinition::new("id", FieldType::Uuid)
					.with_not_null(true)
					.with_primary_key(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("subject", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("domain", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("secret_resource", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("pinned_version", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("size_bytes", FieldType::BigInteger).with_not_null(true),
				ColumnDefinition::new("saved_at", FieldType::TimestampTz).with_not_null(true),
			],
			constraints: vec![Constraint::Unique {
				name: "site_signins_owner_domain_key".into(),
				columns: vec!["tenant".into(), "subject".into(), "domain".into()],
			}],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
