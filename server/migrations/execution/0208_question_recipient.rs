// reinhardt-migration-source: 1
use reinhardt::db::migrations::prelude::*;

pub(super) fn migration() -> Migration {
	Migration::new("0208_question_recipient", "execution")
		.add_dependency("execution", "0207_reopen_judge")
		.atomic(true)
		.add_operation(Operation::AddColumn {
			table: "human_requests".into(),
			column: ColumnDefinition::new("participant_recipient", FieldType::Text),
			mysql_options: None,
		})
}
