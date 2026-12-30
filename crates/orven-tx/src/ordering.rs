use orven_core::cancellation::CancellationToken;
use orven_storage::{AppendAllocator, PersistedPages};

use crate::{PreparedTransaction, TransactionError};

#[must_use = "persisting pages does not publish a committed head"]
pub struct OrderedTransaction {
    pub(crate) prepared: PreparedTransaction,
    pages: PersistedPages,
}
impl OrderedTransaction {
    pub fn transaction(&self) -> &PreparedTransaction {
        &self.prepared
    }
    pub fn persisted_pages(&self) -> &PersistedPages {
        &self.pages
    }
    pub fn abort(self) -> Result<(), TransactionError> {
        self.prepared.abort()
    }
}
impl PreparedTransaction {
    pub fn persist_pages(
        self,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<OrderedTransaction, TransactionError> {
        self.recheck(cancel)?;
        let pages = allocator.persist_prepared_pages(
            self.catalog_root(),
            self.allocated_pages(),
            cancel,
        )?;
        self.recheck(cancel)?;
        Ok(OrderedTransaction {
            prepared: self,
            pages,
        })
    }
}
