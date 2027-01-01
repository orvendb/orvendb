use crate::{
    DocumentSnapshot, StateEventCursor, StateEventPage, TransactionCoordinator, TransactionError,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use std::sync::atomic::{AtomicU64, Ordering};
#[derive(Default)]
pub(crate) struct StateCounters {
    pub commit_rejections: AtomicU64,
    pub attempts: AtomicU64,
    pub rejected: AtomicU64,
    pub staged: AtomicU64,
    pub migrations: AtomicU64,
    pub guard_evaluations: AtomicU64,
    pub guard_rejections: AtomicU64,
}
impl StateCounters {
    pub fn increment(counter: &AtomicU64, count: u64) {
        let _ = counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
            Some(v.saturating_add(count))
        });
    }
}
#[derive(Clone, Copy, Debug)]
pub struct StateRuntimeDiagnostics {
    pub rejected_commit_authorization_checks: u64,
    pub transition_attempts: u64,
    pub rejected_transition_attempts: u64,
    pub staged_transitions: u64,
    pub staged_migration_records: u64,
    pub guard_evaluations: u64,
    pub rejected_guard_evaluations: u64,
}
impl TransactionCoordinator {
    pub fn state_runtime_diagnostics(&self) -> StateRuntimeDiagnostics {
        let c = &self.state_counters;
        StateRuntimeDiagnostics {
            rejected_commit_authorization_checks: c.commit_rejections.load(Ordering::Relaxed),
            transition_attempts: c.attempts.load(Ordering::Relaxed),
            rejected_transition_attempts: c.rejected.load(Ordering::Relaxed),
            staged_transitions: c.staged.load(Ordering::Relaxed),
            staged_migration_records: c.migrations.load(Ordering::Relaxed),
            guard_evaluations: c.guard_evaluations.load(Ordering::Relaxed),
            rejected_guard_evaluations: c.guard_rejections.load(Ordering::Relaxed),
        }
    }
}
pub struct StateDurableDiagnostics {
    pub transitions_in_page: usize,
    pub migrations_in_page: usize,
    pub page: StateEventPage,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn state_machine_diagnostics(
        &self,
        cursor: Option<&StateEventCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<StateDurableDiagnostics, TransactionError> {
        let page = self.state_events(cursor, maximum, cancel)?;
        let transitions_in_page = page
            .events
            .iter()
            .filter(|e| e.audit.rule.is_some())
            .count();
        let migrations_in_page = page.events.len().saturating_sub(transitions_in_page);
        Ok(StateDurableDiagnostics {
            transitions_in_page,
            migrations_in_page,
            page,
        })
    }
}
