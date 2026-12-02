//! A Card represents the latest Root Task of a direct Thread or the sole
//! Root Task of a conducted Thread.
use crate::TaskStatus;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Ending {
	Completed,
	Cancelled,
	Abandoned,
}

impl Ending {
	pub fn from_root(status: TaskStatus) -> Option<Self> {
		match status {
			TaskStatus::Completed => Some(Self::Completed),
			TaskStatus::Cancelled => Some(Self::Cancelled),
			TaskStatus::Abandoned => Some(Self::Abandoned),
			_ => None,
		}
	}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Column {
	Planning,
	YourTurn,
	Doing,
	Stuck,
	Ended,
}

pub struct CardState {
	pub conducted: bool,
	pub closed: bool,
	pub root: TaskStatus,
	pub root_paused: bool,
	pub waiting_for_person: bool,
	pub has_team: bool,
}

impl CardState {
	pub fn column(&self) -> Column {
		if self.closed || (!self.conducted && Ending::from_root(self.root).is_some()) {
			Column::Ended
		} else if self.waiting_for_person {
			Column::YourTurn
		} else if self.root_paused || matches!(self.root, TaskStatus::Blocked | TaskStatus::Failed)
		{
			Column::Stuck
		} else if self.conducted && !self.has_team {
			Column::Planning
		} else {
			Column::Doing
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn card_column_follows_root_lifecycle_and_human_work() {
		let mut card = CardState {
			conducted: true,
			closed: false,
			root: TaskStatus::Open,
			root_paused: false,
			waiting_for_person: false,
			has_team: false,
		};
		assert_eq!(card.column(), Column::Planning);
		card.conducted = false;
		assert_eq!(card.column(), Column::Doing);
		card.root = TaskStatus::Failed;
		assert_eq!(card.column(), Column::Stuck);
		card.waiting_for_person = true;
		assert_eq!(card.column(), Column::YourTurn);
		for status in [
			TaskStatus::Completed,
			TaskStatus::Cancelled,
			TaskStatus::Abandoned,
		] {
			card.root = status;
			assert_eq!(card.column(), Column::Ended);
		}
		card.conducted = true;
		card.closed = true;
		assert_eq!(card.column(), Column::Ended);
	}
}
