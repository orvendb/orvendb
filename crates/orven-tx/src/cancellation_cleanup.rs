use orven_core::{Error, ErrorKind, cancellation::CancellationToken};
use orven_storage::AppendAllocator;

use crate::{
    CommitReceipt, DurableCommit, PreparedTransaction, TransactionError,
    journal::{Journal, JournalBody, JournalIo, JournalRecord},
};

impl PreparedTransaction {
    pub fn cancel(self, allocator: &AppendAllocator<'_>) -> Result<(), TransactionError> {
        let sealed = if allocator.store_id() == self.catalog_root().store_id() {
            allocator
                .seal_pages(self.allocated_pages())
                .map_err(Error::from)
                .map_err(TransactionError::from)
        } else {
            Err(TransactionError::ScopeMismatch)
        };
        let released = self.abort();
        sealed.and(released)
    }
}
impl DurableCommit {
    pub fn publish_with_cancellation(
        self,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        let receipt = self.publish()?;
        if cancel.is_cancelled() {
            return Err(TransactionError::CommitIndeterminate {
                identity: Box::new(receipt.identity().clone()),
                source: Box::new(Error::new(ErrorKind::Cancelled).into()),
            });
        }
        Ok(receipt)
    }
}
impl<I: JournalIo> Journal<I> {
    pub(crate) fn abort_prefix(
        &mut self,
        prefix: &[JournalRecord],
    ) -> Result<(), TransactionError> {
        let mut written = false;
        for record in prefix {
            if matches!(record.body, JournalBody::Begin { .. }) {
                self.append(
                    record.transaction.clone(),
                    record.branch.clone(),
                    JournalBody::Abort {
                        begin_sequence: record.sequence,
                    },
                )?;
                written = true;
            }
        }
        if written {
            self.sync()?;
        }
        Ok(())
    }
}
