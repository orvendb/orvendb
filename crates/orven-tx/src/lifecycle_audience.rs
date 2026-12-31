use crate::{DocumentSnapshot, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_lifecycle::{ClockMode, LifecycleEvent};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LifecycleEventAudience {
    Production,
    BranchOnly,
    InheritedHistory,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn lifecycle_event_audience(
        &self,
        event: &LifecycleEvent,
        cancel: &CancellationToken,
    ) -> Result<LifecycleEventAudience, TransactionError> {
        let collection = event
            .collection
            .parse()
            .map_err(|_| orven_lifecycle::LifecycleError::Encoding)?;
        let record = event
            .record
            .parse()
            .map_err(|_| orven_lifecycle::LifecycleError::Encoding)?;
        let page = self.lifecycle_events(
            &collection,
            &record,
            event.sequence.saturating_sub(1),
            1,
            cancel,
        )?;
        if page.events.first() != Some(event) {
            return Err(orven_lifecycle::LifecycleError::Denied.into());
        }
        if event.branch != self.branch().id().as_str() {
            return Ok(LifecycleEventAudience::InheritedHistory);
        }
        let branch = orven_branch::BranchCatalog::open(
            self.reader,
            self.pin.reference().catalog_root(),
            cancel,
        )?
        .lookup(
            self.branch().database(),
            orven_branch::BranchSelector::Id(self.branch()),
            cancel,
        )?
        .ok_or(orven_branch::BranchError::BranchMissing)?;
        Ok(
            if branch.metadata().kind() == orven_branch::BranchKind::Main
                && event.clock_mode == ClockMode::Authoritative
            {
                LifecycleEventAudience::Production
            } else {
                LifecycleEventAudience::BranchOnly
            },
        )
    }
}
