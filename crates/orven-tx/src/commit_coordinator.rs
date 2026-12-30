use std::sync::{Arc, Mutex};

use orven_core::cancellation::CancellationToken;
use orven_storage::AppendAllocator;

use crate::{
    CommitReceipt, CommitSequence, PreparedTransaction, TransactionError,
    journal::{Journal, JournalIo},
};

pub struct CommitCoordinator<I: JournalIo> {
    metrics: crate::DurabilityMetrics,
    pub(crate) journal: Arc<Mutex<Journal<I>>>,
}
impl<I: JournalIo> Clone for CommitCoordinator<I> {
    fn clone(&self) -> Self {
        Self {
            metrics: self.metrics.clone(),
            journal: self.journal.clone(),
        }
    }
}
impl<I: JournalIo> CommitCoordinator<I> {
    pub fn metrics(&self) -> crate::DurabilityMetrics {
        self.metrics.clone()
    }
    pub fn new(journal: Journal<I>) -> Self {
        Self {
            metrics: journal.metrics(),
            journal: Arc::new(Mutex::new(journal)),
        }
    }
    pub fn commit(
        &self,
        prepared: PreparedTransaction,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        self.commit_with_mode(
            prepared,
            allocator,
            orven_core::durability::DurabilityMode::Synchronous,
            cancel,
        )
    }
    pub fn commit_with_mode(
        &self,
        prepared: PreparedTransaction,
        allocator: &AppendAllocator<'_>,
        mode: orven_core::durability::DurabilityMode,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        crate::durability::require_supported(mode)?;
        let ordered = prepared.persist_pages(allocator, cancel)?;
        let mut journal = self
            .journal
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        journal
            .record_commit(ordered, cancel)?
            .publish_with_cancellation(cancel)
    }
    pub fn last_commit_sequence(&self) -> Result<Option<CommitSequence>, TransactionError> {
        let mut journal = self
            .journal
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        Ok(journal.last_commit_sequence()?)
    }
}
