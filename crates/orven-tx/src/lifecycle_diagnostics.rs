use crate::{DocumentSnapshot, LifecycleReadTime, LifecycleWorkCursor, TransactionError};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::WorkState;
#[derive(Default, Debug)]
pub struct LifecycleSchedulerCounts {
    pub examined: usize,
    pub pending: usize,
    pub leased: usize,
    pub due: usize,
    pub overdue: usize,
    pub processed: usize,
    pub failed: usize,
    pub superseded: usize,
    pub oldest_due_micros: Option<i64>,
}
pub struct LifecycleSchedulerDiagnostics {
    pub counts: LifecycleSchedulerCounts,
    pub at_micros: i64,
    pub complete: bool,
    pub next: Option<LifecycleWorkCursor>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_scheduler_diagnostics(
        &self,
        collection: Option<&CollectionId>,
        time: &LifecycleReadTime,
        cursor: Option<&LifecycleWorkCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<LifecycleSchedulerDiagnostics, TransactionError> {
        self.check_lifecycle_time(time)?;
        let page = self.lifecycle_work_page(cursor, maximum, cancel)?;
        let mut counts = LifecycleSchedulerCounts {
            examined: page.entries.len(),
            ..Default::default()
        };
        let at_micros = time.context().effective_time().unix_micros();
        for (_, work) in page.entries {
            if collection.is_some_and(|c| c.as_str() != work.collection) {
                continue;
            }
            match work.state {
                WorkState::Pending => counts.pending += 1,
                WorkState::Leased => {
                    counts.pending += 1;
                    counts.leased += 1;
                }
                WorkState::Processed => counts.processed += 1,
                WorkState::Failed => counts.failed += 1,
                WorkState::Superseded => counts.superseded += 1,
            }
            if matches!(work.state, WorkState::Pending | WorkState::Leased)
                && work.due_micros <= at_micros
            {
                counts.due += 1;
                if work.due_micros < at_micros {
                    counts.overdue += 1;
                }
                counts.oldest_due_micros = Some(
                    counts
                        .oldest_due_micros
                        .map_or(work.due_micros, |t| t.min(work.due_micros)),
                );
            }
        }
        Ok(LifecycleSchedulerDiagnostics {
            counts,
            at_micros,
            complete: page.next.is_none(),
            next: page.next,
        })
    }
}
