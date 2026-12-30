use std::num::NonZeroU64;

use crate::journal::JournalError;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct CommitSequence(NonZeroU64);
impl CommitSequence {
    pub const fn first() -> Self {
        Self(NonZeroU64::MIN)
    }
    pub const fn get(self) -> u64 {
        self.0.get()
    }
    pub const fn nonzero(self) -> NonZeroU64 {
        self.0
    }
    pub fn successor(self) -> Result<Self, JournalError> {
        Self::try_from(self.get().checked_add(1).ok_or(JournalError::Sequence)?)
    }
    pub(crate) fn after(previous: u64) -> Result<Self, JournalError> {
        if previous == 0 {
            Ok(Self::first())
        } else {
            Self::try_from(previous)?.successor()
        }
    }
}
impl TryFrom<u64> for CommitSequence {
    type Error = JournalError;
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        NonZeroU64::new(value)
            .map(Self)
            .ok_or(JournalError::Sequence)
    }
}
