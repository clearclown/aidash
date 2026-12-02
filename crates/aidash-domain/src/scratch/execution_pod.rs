//! Placement and fencing of Task-affine Execution Pods.
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
use uuid::Uuid;

pub const RENEW_INTERVAL: Duration = Duration::seconds(10);
pub const LEASE_DURATION: Duration = Duration::seconds(30);
pub const ACTIVE_SPACE_WINDOW: Duration = Duration::minutes(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionFence {
	pub pod_id: Uuid,
	pub pod_generation: NonZeroU64,
	pub task_id: Uuid,
	pub task_generation: NonZeroU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodCapacity {
	pub cpu_millis: u32,
	pub memory_bytes: u64,
	pub storage_bytes: u64,
}

impl Default for PodCapacity {
	fn default() -> Self {
		Self {
			cpu_millis: 1000,
			memory_bytes: 2 << 30,
			storage_bytes: 20 << 30,
		}
	}
}

impl PodCapacity {
	/// Occupied storage includes PVCs retained by stopped Pods.
	pub fn can_place(self, occupied: Self, next: Self) -> bool {
		occupied
			.cpu_millis
			.checked_add(next.cpu_millis)
			.is_some_and(|n| n <= self.cpu_millis)
			&& occupied
				.memory_bytes
				.checked_add(next.memory_bytes)
				.is_some_and(|n| n <= self.memory_bytes)
			&& occupied
				.storage_bytes
				.checked_add(next.storage_bytes)
				.is_some_and(|n| n <= self.storage_bytes)
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PodState {
	Provisioning,
	Pooled,
	Running,
	Draining,
	Stopped,
	Lost,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ExecutionPod {
	pub id: Uuid,
	pub scratch_space_id: Uuid,
	pub task_id: Option<Uuid>,
	pub generation: NonZeroU64,
	pub state: PodState,
	pub capacity: PodCapacity,
	pub lease_expires_at: Option<DateTime<Utc>>,
}

impl ExecutionPod {
	/// A late renewal cannot revive a lost Pod, even before the loss sweep.
	pub fn renew(&mut self, generation: NonZeroU64, now: DateTime<Utc>) -> bool {
		if generation != self.generation
			|| !self.lease_expires_at.is_some_and(|deadline| deadline > now)
		{
			return false;
		}
		self.lease_expires_at = Some(now + LEASE_DURATION);
		true
	}

	pub fn accepts(
		&self,
		fence: ExecutionFence,
		task_generation: NonZeroU64,
		now: DateTime<Utc>,
	) -> bool {
		self.state == PodState::Running
			&& self.task_id == Some(fence.task_id)
			&& self.id == fence.pod_id
			&& self.generation == fence.pod_generation
			&& fence.task_generation == task_generation
			&& self.lease_expires_at.is_some_and(|d| now < d)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn lease_boundary_refuses_late_renewals_and_commands() {
		let now = Utc::now();
		let generation = NonZeroU64::MIN;
		let fence = ExecutionFence {
			pod_id: Uuid::new_v4(),
			task_id: Uuid::new_v4(),
			pod_generation: generation,
			task_generation: generation,
		};
		let mut pod = ExecutionPod {
			id: fence.pod_id,
			scratch_space_id: Uuid::new_v4(),
			task_id: Some(fence.task_id),
			generation,
			state: PodState::Running,
			capacity: PodCapacity::default(),
			lease_expires_at: Some(now + LEASE_DURATION),
		};
		assert!(pod.accepts(fence, generation, now));
		assert!(!pod.accepts(fence, generation, now + LEASE_DURATION));
		assert!(!pod.renew(generation, now + LEASE_DURATION));
		let next = NonZeroU64::new(2).unwrap();
		assert!(!pod.accepts(fence, next, now));
		assert!(!pod.renew(next, now));
		assert!(pod.renew(generation, now + RENEW_INTERVAL));
		assert_eq!(
			pod.lease_expires_at,
			Some(now + RENEW_INTERVAL + LEASE_DURATION)
		);
	}
}
