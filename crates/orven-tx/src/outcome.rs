use std::num::NonZeroU64;

use orven_branch::BranchHead;
use orven_core::cancellation::CancellationToken;
use orven_storage::tree::TreeRoot;

use crate::{
    CommitCoordinator, CommitSequence, Transaction, TransactionError, TransactionIdentity,
    journal::{Journal, JournalBody, JournalError, JournalIo, JournalPosition, JournalRecord},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommittedOutcome {
    pub(crate) sequence: CommitSequence,
    pub(crate) catalog: TreeRoot,
    pub(crate) head: BranchHead,
}
impl CommittedOutcome {
    pub fn commit_sequence(&self) -> CommitSequence {
        self.sequence
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn head(&self) -> &BranchHead {
        &self.head
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransactionOutcome {
    Unknown,
    Aborted,
    Committed(Box<CommittedOutcome>),
}

pub struct AbortReceipt {
    identity: TransactionIdentity,
    position: JournalPosition,
    cleanup: Option<TransactionError>,
}
impl AbortReceipt {
    pub fn identity(&self) -> &TransactionIdentity {
        &self.identity
    }
    pub fn marker(&self) -> JournalPosition {
        self.position
    }
    pub fn cleanup_error(&self) -> Option<&TransactionError> {
        self.cleanup.as_ref()
    }
}

impl<I: JournalIo> Journal<I> {
    pub fn outcome(
        &mut self,
        identity: &TransactionIdentity,
    ) -> Result<TransactionOutcome, JournalError> {
        self.check_branch(identity.branch())?;
        let history = self.history()?;
        match history.outcomes.get(identity.id()) {
            Some((branch, _, _)) if branch != identity.branch() => Err(JournalError::Scope),
            Some((_, outcome, end)) if *end <= self.durable => Ok(outcome.clone()),
            _ => Ok(TransactionOutcome::Unknown),
        }
    }
    pub fn abort<R: orven_core::page::PageReader + ?Sized>(
        &mut self,
        transaction: Transaction<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<AbortReceipt, TransactionError> {
        cancel.check()?;
        self.check_branch(transaction.identity().branch())?;
        let history = self.history()?;
        if history.seen.contains(transaction.identity().id()) {
            return Err(TransactionError::OutcomeAlreadyRecorded);
        }
        let identity = transaction.identity().clone();
        let begin = NonZeroU64::new(self.records + 1).ok_or(JournalError::Sequence)?;
        let abort = NonZeroU64::new(self.records + 2).ok_or(JournalError::Sequence)?;
        let records = [
            JournalRecord {
                sequence: begin,
                transaction: identity.id().clone(),
                branch: identity.branch().clone(),
                body: JournalBody::Begin {
                    catalog: transaction.catalog_root().clone(),
                    head: transaction.expected_head().head().clone(),
                    clock: transaction.clock().effective_time(),
                },
            },
            JournalRecord {
                sequence: abort,
                transaction: identity.id().clone(),
                branch: identity.branch().clone(),
                body: JournalBody::Abort {
                    begin_sequence: begin,
                },
            },
        ];
        let encoded = self.preflight(&records)?;
        self.append_encoded(begin, encoded.first().ok_or(JournalError::Corruption)?)?;
        cancel.check()?;
        let position =
            self.append_encoded(abort, encoded.get(1).ok_or(JournalError::Corruption)?)?;
        self.sync()?;
        let cleanup = transaction.abort().err();
        Ok(AbortReceipt {
            identity,
            position,
            cleanup,
        })
    }
}
impl<I: JournalIo> CommitCoordinator<I> {
    pub fn outcome(
        &self,
        identity: &TransactionIdentity,
    ) -> Result<TransactionOutcome, TransactionError> {
        Ok(self
            .journal
            .lock()
            .map_err(|_| TransactionError::Poisoned)?
            .outcome(identity)?)
    }
}
