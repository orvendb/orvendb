use std::sync::{Arc, Mutex};

use orven_core::cancellation::CancellationToken;
use orven_storage::AppendAllocator;

use crate::{
    CommitReceipt, CommitSequence, PreparedTransaction, TransactionError,
    journal::{Journal, JournalIo},
};

pub struct CommitCoordinator<I: JournalIo> {
    pub(crate) journal: Arc<Mutex<Journal<I>>>,
}
impl<I: JournalIo> Clone for CommitCoordinator<I> {
    fn clone(&self) -> Self {
        Self {
            journal: self.journal.clone(),
        }
    }
}
impl<I: JournalIo> CommitCoordinator<I> {
    pub fn new(journal: Journal<I>) -> Self {
        Self {
            journal: Arc::new(Mutex::new(journal)),
        }
    }
    pub fn commit(
        &self,
        prepared: PreparedTransaction,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<CommitReceipt, TransactionError> {
        let ordered = prepared.persist_pages(allocator, cancel)?;
        let mut journal = self
            .journal
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        cancel.check()?;
        journal.record_commit(ordered, cancel)?.publish()
    }
    pub fn last_commit_sequence(&self) -> Result<Option<CommitSequence>, TransactionError> {
        let mut journal = self
            .journal
            .lock()
            .map_err(|_| TransactionError::Poisoned)?;
        Ok(journal.last_commit_sequence()?)
    }
}
