// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0208_conducted_members", "execution")
		.add_dependency("execution", "0207_reopen_judge")
		.atomic(true)
		.add_operation(Operation::AlterColumn {
			table: "subnodes".into(),
			column: "leader_agent_id".into(),
			old_definition: Some(
				ColumnDefinition::new("leader_agent_id", FieldType::Text).with_not_null(true),
			),
			new_definition: ColumnDefinition::new("leader_agent_id", FieldType::Text),
			mysql_options: None,
		})
		.add_operation(Operation::AlterColumn {
			table: "subnodes".into(),
			column: "leader_agent_version".into(),
			old_definition: Some(
				ColumnDefinition::new("leader_agent_version", FieldType::Text).with_not_null(true),
			),
			new_definition: ColumnDefinition::new("leader_agent_version", FieldType::Text),
			mysql_options: None,
		})
}
