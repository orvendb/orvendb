use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

#[derive(Default)]
struct Counters {
    flushes: AtomicU64,
    flush_failures: AtomicU64,
    flush_nanos: AtomicU64,
    maximum_flush_nanos: AtomicU64,
    recoveries: AtomicU64,
    recovery_failures: AtomicU64,
    recovery_nanos: AtomicU64,
    recovery_records: AtomicU64,
    recovery_page_reads: AtomicU64,
    reclaimed_pages: AtomicU64,
    reclaimed_page_bytes: AtomicU64,
    recovery_opens: AtomicU64,
    recovery_open_failures: AtomicU64,
}
#[derive(Clone, Default)]
pub struct DurabilityMetrics {
    counters: Arc<Counters>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DurabilitySnapshot {
    pub commit_flush_attempts: u64,
    pub commit_flush_failures: u64,
    pub commit_flush_nanos: u64,
    pub maximum_commit_flush_nanos: u64,
    pub recovery_attempts: u64,
    pub recovery_failures: u64,
    pub recovery_nanos: u64,
    pub recovery_examined_records: u64,
    pub recovery_validated_page_reads: u64,
    pub reclaimed_pages: u64,
    pub reclaimed_page_bytes: u64,
    pub recovery_open_attempts: u64,
    pub recovery_open_failures: u64,
}
fn add(counter: &AtomicU64, value: u64) {
    let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |previous| {
        Some(previous.saturating_add(value))
    });
}
fn nanos(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}
impl DurabilityMetrics {
    pub fn snapshot(&self) -> DurabilitySnapshot {
        let read = |counter: &AtomicU64| counter.load(Ordering::Relaxed);
        DurabilitySnapshot {
            commit_flush_attempts: read(&self.counters.flushes),
            commit_flush_failures: read(&self.counters.flush_failures),
            commit_flush_nanos: read(&self.counters.flush_nanos),
            maximum_commit_flush_nanos: read(&self.counters.maximum_flush_nanos),
            recovery_attempts: read(&self.counters.recoveries),
            recovery_failures: read(&self.counters.recovery_failures),
            recovery_nanos: read(&self.counters.recovery_nanos),
            recovery_examined_records: read(&self.counters.recovery_records),
            recovery_validated_page_reads: read(&self.counters.recovery_page_reads),
            reclaimed_pages: read(&self.counters.reclaimed_pages),
            reclaimed_page_bytes: read(&self.counters.reclaimed_page_bytes),
            recovery_open_attempts: read(&self.counters.recovery_opens),
            recovery_open_failures: read(&self.counters.recovery_open_failures),
        }
    }
    pub(crate) fn commit_flush(&self, start: Instant, failed: bool) {
        let elapsed = nanos(start);
        add(&self.counters.flushes, 1);
        add(&self.counters.flush_failures, u64::from(failed));
        add(&self.counters.flush_nanos, elapsed);
        self.counters
            .maximum_flush_nanos
            .fetch_max(elapsed, Ordering::Relaxed);
    }
    pub(crate) fn recovery(&self, start: Instant, failed: bool, progress: crate::RecoveryProgress) {
        add(&self.counters.recoveries, 1);
        add(&self.counters.recovery_failures, u64::from(failed));
        add(&self.counters.recovery_nanos, nanos(start));
        add(&self.counters.recovery_records, progress.examined_records);
        add(&self.counters.recovery_page_reads, progress.page_reads);
    }
    pub(crate) fn recovery_open(&self, failed: bool) {
        add(&self.counters.recovery_opens, 1);
        add(&self.counters.recovery_open_failures, u64::from(failed));
    }
    pub(crate) fn reclaimed(&self, page_bytes: u64) {
        add(&self.counters.reclaimed_pages, 1);
        add(&self.counters.reclaimed_page_bytes, page_bytes);
    }
}
