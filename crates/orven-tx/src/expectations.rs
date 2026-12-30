use orven_catalog::RootKey;
use orven_core::{cancellation::CancellationToken, page::PageReader};

use crate::{KeyRevision, Transaction, TransactionAccess, TransactionError};

#[derive(Clone, Copy, Debug)]
pub enum ExpectedRevision<'revision> {
    Any,
    Absent,
    Exact(&'revision KeyRevision),
}

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn stage_expected(
        &mut self,
        root: &RootKey,
        key: &[u8],
        expected: ExpectedRevision<'_>,
        after: Option<&[u8]>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        cancel.check()?;
        if self.access != TransactionAccess::ReadWrite {
            return Err(TransactionError::ReadOnly);
        }
        if let ExpectedRevision::Exact(revision) = expected {
            if revision.branch() != self.identity().branch() {
                return Err(TransactionError::ScopeMismatch);
            }
            if revision.root_key() != root || revision.key() != key {
                return Err(TransactionError::RevisionKeyMismatch);
            }
        }
        if !matches!(expected, ExpectedRevision::Any) {
            let observed = self.read_snapshot(root, key, cancel)?.revision;
            let valid = match expected {
                ExpectedRevision::Any => true,
                ExpectedRevision::Absent => observed.is_none(),
                ExpectedRevision::Exact(revision) => observed.as_ref().is_some_and(|observed| {
                    observed.head.head() == revision.head.head()
                        && observed.head.change_sequence() == revision.head.change_sequence()
                }),
            };
            if !valid {
                return Err(TransactionError::RevisionConflict {
                    expected: match expected {
                        ExpectedRevision::Exact(revision) => Some(revision.head.head().revision()),
                        _ => None,
                    },
                    observed: observed.map(|revision| revision.head.head().revision()),
                });
            }
        }
        self.stage(root, key, after, cancel)
    }
}
