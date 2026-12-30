use orven_core::{cancellation::CancellationToken, scope::DatabaseScope};
use orven_storage::tree::TreeRoot;

use super::{BranchError, BranchIdentity, RootPin, RootRegistry, ScopedRoot};

pub struct BranchHandle {
    pin: RootPin,
}
impl BranchHandle {
    pub fn root(&self) -> &TreeRoot {
        self.pin.root()
    }
    pub fn scoped(&self, database: &DatabaseScope) -> Result<ScopedRoot<'_>, BranchError> {
        self.pin.scoped(database)
    }
    pub fn close(self) -> Result<(), BranchError> {
        self.pin.release()
    }
}
impl RootRegistry {
    pub fn open_branch(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<BranchHandle, BranchError> {
        Ok(BranchHandle {
            pin: self.pin_reader(identity, cancel)?,
        })
    }
    pub fn close(&self) -> Result<(), BranchError> {
        let mut state = self.lock()?;
        if state.publication.is_some() || state.maintenance {
            return Err(BranchError::PublicationBusy);
        }
        state.closed = true;
        Ok(())
    }
    pub fn is_closed(&self) -> Result<bool, BranchError> {
        Ok(self.lock()?.closed)
    }
}
