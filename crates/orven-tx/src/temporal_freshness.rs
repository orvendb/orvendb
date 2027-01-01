use crate::{MergePlan, TemporalError, TransactionError};
use orven_core::cancellation::CancellationToken;
impl MergePlan {
    pub fn check_fresh(&self, cancel: &CancellationToken) -> Result<(), TransactionError> {
        cancel.check()?;
        crate::temporal_authority::check_temporal_head(&self.registry, &self.source_head, cancel)?;
        crate::temporal_authority::check_temporal_head(
            &self.registry,
            &self.destination_head,
            cancel,
        )?;
        let source = self
            .registry
            .pin_reader(self.source_head.identity(), cancel)?;
        let destination = self
            .registry
            .pin_reader(self.destination_head.identity(), cancel)?;
        if source.root() != self.source.root() || destination.root() != self.destination.root() {
            return Err(TemporalError::StalePlan.into());
        }
        Ok(())
    }
}
