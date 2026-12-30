use orven_core::cancellation::CancellationToken;

use super::{BranchError, BranchHead, BranchIdentity, RootRegistry, catalog::check_identity};

#[derive(Clone, Debug)]
pub struct HeadVersion {
    identity: BranchIdentity,
    head: BranchHead,
    sequence: u64,
}
impl HeadVersion {
    pub fn identity(&self) -> &BranchIdentity {
        &self.identity
    }
    pub fn head(&self) -> &BranchHead {
        &self.head
    }
    pub fn change_sequence(&self) -> u64 {
        self.sequence
    }
}
impl RootRegistry {
    pub fn head_version(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<HeadVersion, BranchError> {
        cancel.check()?;
        let state = self.lock()?;
        check_identity(&state.root, identity)?;
        let entry = state
            .entries
            .get(&identity.bytes()?)
            .ok_or(BranchError::BranchMissing)?;
        Ok(HeadVersion {
            identity: identity.clone(),
            head: entry.metadata().head().clone(),
            sequence: state
                .sequences
                .get(&identity.bytes()?)
                .copied()
                .unwrap_or(0),
        })
    }
    pub fn check_head(
        &self,
        expected: &HeadVersion,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        let current = self.head_version(&expected.identity, cancel)?;
        if current.head != expected.head || current.sequence != expected.sequence {
            return Err(BranchError::StaleHead);
        }
        Ok(())
    }
}
