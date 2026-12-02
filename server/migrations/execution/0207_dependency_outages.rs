// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0207_dependency_outages", "execution")
		.add_dependency("execution", "0206_capacity_limits_state")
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
				ColumnDefinition::new("id", FieldType::Text).with_primary_key(true).with_not_null(true),
				ColumnDefinition::new("tenant", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("kind", FieldType::Text).with_not_null(true),
				ColumnDefinition::new("state", FieldType::Jsonb).with_not_null(true),
			],
			constraints: vec![],
			without_rowid: None, interleave_in_parent: None, partition: None,
		})
		// The Tenant root key is raw SQL so the typed state stays identical to
		// the model, which declares no cross-app relation for its `tenant` column.
		.add_operation(Operation::RunSQL {
			sql: "ALTER TABLE public.dependency_outages ADD CONSTRAINT dependency_outages_tenant_fkey FOREIGN KEY (tenant) REFERENCES public.tenants(name) ON DELETE NO ACTION ON UPDATE NO ACTION".into(),
			reverse_sql: Some("ALTER TABLE public.dependency_outages DROP CONSTRAINT dependency_outages_tenant_fkey".into()),
		})
		// Reinhardt has no operation for PostgreSQL row-level security policies.
		.add_operation(Operation::RunSQL {
			sql: include_str!("sql/forward/0207_dependency_outages.sql").into(),
			reverse_sql: Some("DROP POLICY tenant_isolation ON public.dependency_outages".into()),
		})
}
