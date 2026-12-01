// reinhardt-migration-source: 1
// Saved Site Sign-ins (ADR 0164): metadata only, the values are in the Secret Store.
// The physical reference and check stay database-only; 0126 records the ORM state,
// following the 0045/0046 precedent.
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0124_site_signins", "identity")
		.add_dependency("identity", "0120_oauth_client_provider")
		.atomic(true)
		.database_only(true)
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
			constraints: vec![
				Constraint::ForeignKey {
					name: "site_signins_tenant_fkey".into(),
					columns: vec!["tenant".into()],
					referenced_table: "tenants".into(),
					referenced_columns: vec!["name".into()],
					on_delete: ForeignKeyAction::NoAction,
					on_update: ForeignKeyAction::NoAction,
					deferrable: None,
				},
				Constraint::Unique {
					name: "site_signins_owner_domain_key".into(),
					columns: vec!["tenant".into(), "subject".into(), "domain".into()],
				},
				Constraint::Check {
					name: "site_signins_size".into(),
					expression: "size_bytes >= 0 AND length(subject) > 0 AND length(domain) > 0"
						.into(),
				},
			],
			without_rowid: None,
			interleave_in_parent: None,
			partition: None,
		})
}
