use orven_branch::{BranchError, HeadVersion, WriterPermit};
use orven_core::{cancellation::CancellationToken, page::PageReader};

use crate::{Transaction, TransactionError};

pub struct ValidatedTransaction<'reader, 'source, R: PageReader + ?Sized> {
    pub(crate) registry: orven_branch::RootRegistry,
    pub(crate) transaction: Transaction<'reader, 'source, R>,
    pub(crate) permit: WriterPermit,
}

pub(crate) fn check_head(
    permit: &WriterPermit,
    expected: &HeadVersion,
    cancel: &CancellationToken,
) -> Result<(), TransactionError> {
    permit
        .check_head(expected, cancel)
        .map_err(|error| match error {
            BranchError::StaleHead => TransactionError::StaleHead,
            other => TransactionError::Branch(other),
        })
}

impl<R: PageReader + ?Sized> ValidatedTransaction<'_, '_, R> {
    pub fn transaction(&self) -> &Transaction<'_, '_, R> {
        &self.transaction
    }

    pub fn recheck(&self, cancel: &CancellationToken) -> Result<(), TransactionError> {
        self.transaction.lifecycle_commit.recheck()?;
        check_head(&self.permit, self.transaction.expected_head(), cancel)
    }

    pub fn abort(self) -> Result<(), TransactionError> {
        let writer = self.permit.release().err();
        match self.transaction.abort() {
            Err(TransactionError::AbortCleanup {
                pin,
                admission_failed,
                ..
            }) => Err(TransactionError::AbortCleanup {
                writer,
                pin,
                admission_failed,
            }),
            other if writer.is_none() => other,
            _ => Err(TransactionError::AbortCleanup {
                writer,
                pin: None,
                admission_failed: false,
            }),
        }
    }
}
