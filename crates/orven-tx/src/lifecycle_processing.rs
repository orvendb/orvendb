use crate::{
    LifecycleLease, LifecycleOperation, LifecycleRequirement, Transaction, TransactionError,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{
    EffectiveValidity, LifecycleAction, LifecycleError, LifecycleState, WorkKind, WorkState,
};
#[derive(Clone, Copy)]
pub struct LifecycleProcessingLimits {
    pub maximum_page_requests: u64,
    pub maximum_read_bytes: u64,
    pub maximum_items: usize,
    pub maximum_millis: u64,
    pub maximum_added_bytes: usize,
}
impl Default for LifecycleProcessingLimits {
    fn default() -> Self {
        Self {
            maximum_page_requests: 4096,
            maximum_read_bytes: 16_777_216,
            maximum_items: 16,
            maximum_millis: 50,
            maximum_added_bytes: 1_048_576,
        }
    }
}
#[derive(Default)]
pub struct LifecycleProcessingReport {
    pub page_requests: u64,
    pub read_bytes: u64,
    pub staged_bytes: usize,
    pub processed: usize,
    pub failed: usize,
    pub superseded: usize,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn process_lifecycle_work(
        mut self,
        leases: &[LifecycleLease],
        limits: LifecycleProcessingLimits,
        authorize: &mut dyn FnMut(&LifecycleRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, LifecycleProcessingReport), TransactionError> {
        if limits.maximum_page_requests == 0
            || limits.maximum_page_requests > 65536
            || limits.maximum_read_bytes == 0
            || limits.maximum_read_bytes > 67_108_864
            || limits.maximum_items == 0
            || limits.maximum_items > 64
            || leases.len() > limits.maximum_items
            || limits.maximum_millis == 0
            || limits.maximum_millis > 1000
            || limits.maximum_added_bytes == 0
            || limits.maximum_added_bytes > 4_194_304
        {
            return Err(LifecycleError::Limit.into());
        }
        let start = std::time::Instant::now();
        let before = self.tracked_bytes();
        let read_start = (
            self.reader().page_read_requests(),
            self.reader().page_bytes_returned(),
        );
        let mut report = LifecycleProcessingReport::default();
        for lease in leases {
            cancel.check()?;
            if start.elapsed().as_millis() >= u128::from(limits.maximum_millis) {
                return Err(LifecycleError::Limit.into());
            }
            let mut work = self.check_lifecycle_lease(lease, cancel)?;
            self.guard_deadline(
                work.lease_until
                    .map(orven_core::clock::Timestamp::from_unix_micros),
            );
            let collection = work
                .collection
                .parse()
                .map_err(|_| LifecycleError::Encoding)?;
            let id = work.record.parse().map_err(|_| LifecycleError::Encoding)?;
            let action = if work.kind == WorkKind::Activate {
                LifecycleAction::Activate
            } else {
                LifecycleAction::Expire
            };
            self.authorize_lifecycle(
                LifecycleOperation::Transition(action),
                &collection,
                Some(&id),
                authorize,
            )?;
            let view = self.inspect_lifecycle(&collection, &id, cancel)?;
            let active = self.lifecycle_policy(&collection, cancel)?;
            let status = self
                .lifecycle_status(&collection, &id, cancel)?
                .ok_or(LifecycleError::Missing)?;
            if view.metadata.revision != work.lifecycle_revision
                || !matches!(
                    view.metadata.state,
                    LifecycleState::Pending | LifecycleState::Enabled
                )
            {
                work.state = WorkState::Superseded;
                report.superseded += 1;
            } else if active.as_ref().map(|p| &p.reference) != view.metadata.policy.as_ref() {
                work.state = WorkState::Failed;
                work.failure = Some("lifecycle_policy_changed".into());
                report.failed += 1;
            } else if matches!(
                (work.kind, status),
                (WorkKind::Activate, EffectiveValidity::Active)
                    | (WorkKind::Expire, EffectiveValidity::Expired)
            ) {
                if work.kind == WorkKind::Activate {
                    self.guard_deadline(view.metadata.effective_interval().end());
                }
                let mut meta = view.metadata;
                meta.state = if work.kind == WorkKind::Activate {
                    LifecycleState::Enabled
                } else {
                    LifecycleState::Expired
                };
                meta.revision = crate::catalog::catalog_revision()?.to_bytes();
                self.save_lifecycle(&collection, &id, &mut meta, cancel)?;
                work.state = WorkState::Processed;
                report.processed += 1;
            } else {
                work.state = WorkState::Failed;
                work.failure = Some("lifecycle_condition_failed".into());
                report.failed += 1;
            }
            work.lease_owner = None;
            work.lease_until = None;
            self.save_lifecycle_work(&lease.id, &work, cancel)?;
            report.page_requests = self
                .reader()
                .page_read_requests()
                .saturating_sub(read_start.0);
            report.read_bytes = self
                .reader()
                .page_bytes_returned()
                .saturating_sub(read_start.1);
            report.staged_bytes = self.tracked_bytes().saturating_sub(before);
            if report.page_requests > limits.maximum_page_requests
                || report.read_bytes > limits.maximum_read_bytes
                || report.staged_bytes > limits.maximum_added_bytes
                || start.elapsed().as_millis() >= u128::from(limits.maximum_millis)
            {
                return Err(LifecycleError::Limit.into());
            }
        }
        Ok((self, report))
    }
}
