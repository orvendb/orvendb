use crate::{MergePlan, TemporalError, TransactionError};
use orven_core::cancellation::CancellationToken;
impl MergePlan {
    pub fn check_fresh(&self, cancel: &CancellationToken) -> Result<(), TransactionError> {
        cancel.check()?;
        self.registry
            .check_head(&self.source_head, cancel)
            .map_err(|_| TemporalError::StalePlan)?;
        self.registry
            .check_head(&self.destination_head, cancel)
            .map_err(|_| TemporalError::StalePlan)?;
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
