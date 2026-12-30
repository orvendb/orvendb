use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct QueueTelemetry {
    pub accepted: u64,
    pub rejected: u64,
    pub started: u64,
    pub completed: u64,
    pub succeeded: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub panicked: u64,
    pub wake_failures: u64,
    pub queue_wait_samples: u64,
    pub total_queue_wait_nanos: u64,
    pub maximum_queue_wait_nanos: u64,
    pub total_run_nanos: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SchedulerSnapshot {
    pub workers_alive: usize,
    pub queued: usize,
    pub running: usize,
    pub reserved_memory_bytes: u64,
    pub reserved_execution_units: u64,
    pub tracked_branches: usize,
    pub tracked_databases: usize,
    pub accepting: bool,
    pub totals: QueueTelemetry,
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScopeLoad {
    pub queued: usize,
    pub running: usize,
}

#[derive(Clone, Copy)]
pub(crate) enum TaskStatus {
    Succeeded,
    Failed,
    Cancelled,
    Panicked,
}
impl QueueTelemetry {
    pub(crate) fn waited(&mut self, elapsed: Duration) {
        let nanos = u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX);
        self.queue_wait_samples = self.queue_wait_samples.saturating_add(1);
        self.total_queue_wait_nanos = self.total_queue_wait_nanos.saturating_add(nanos);
        self.maximum_queue_wait_nanos = self.maximum_queue_wait_nanos.max(nanos);
    }
    pub(crate) fn finished(&mut self, status: TaskStatus, elapsed: Duration) {
        self.completed = self.completed.saturating_add(1);
        let counter = match status {
            TaskStatus::Succeeded => &mut self.succeeded,
            TaskStatus::Cancelled => &mut self.cancelled,
            TaskStatus::Panicked => &mut self.panicked,
            TaskStatus::Failed => &mut self.failed,
        };
        *counter = counter.saturating_add(1);
        self.total_run_nanos = self
            .total_run_nanos
            .saturating_add(u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX));
    }
}
