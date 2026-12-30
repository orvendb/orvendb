use orven_branch::BranchHead;

use crate::{CommitSequence, TransactionIdentity, WriteEntry};

pub struct CommittedChanges {
    pub(crate) identity: TransactionIdentity,
    pub(crate) sequence: CommitSequence,
    pub(crate) before: BranchHead,
    pub(crate) after: BranchHead,
    pub(crate) writes: Vec<WriteEntry>,
}
impl CommittedChanges {
    pub fn identity(&self) -> &TransactionIdentity {
        &self.identity
    }
    pub fn commit_sequence(&self) -> CommitSequence {
        self.sequence
    }
    pub fn before_head(&self) -> &BranchHead {
        &self.before
    }
    pub fn after_head(&self) -> &BranchHead {
        &self.after
    }
    pub fn entries(&self) -> &[WriteEntry] {
        &self.writes
    }
    pub fn memory_bytes(&self) -> usize {
        4096 + self.writes.capacity() * size_of::<WriteEntry>()
            + self
                .writes
                .iter()
                .map(WriteEntry::memory_bytes)
                .sum::<usize>()
    }
}
