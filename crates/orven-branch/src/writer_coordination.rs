use std::sync::{Arc, Mutex};

use orven_core::{cancellation::CancellationToken, identifier::TransactionId};

use super::{BranchError, BranchIdentity, RootRegistry, registry::RegistryState};

pub struct WriterPermit {
    pub(crate) state: Arc<Mutex<RegistryState>>,
    pub(crate) branch: BranchIdentity,
    transaction: TransactionId,
    released: bool,
}

impl WriterPermit {
    pub fn check_head(
        &self,
        expected: &super::HeadVersion,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        cancel.check()?;
        if expected.identity() != &self.branch {
            return Err(BranchError::ScopeMismatch);
        }
        let state = self
            .state
            .lock()
            .map_err(|_| BranchError::RegistryPoisoned)?;
        if state.fail_closed {
            return Err(BranchError::RegistryPoisoned);
        }
        if state.read_only {
            return Err(BranchError::ReadOnly);
        }
        if state.maintenance {
            return Err(BranchError::PublicationBusy);
        }
        if state.closed {
            return Err(BranchError::Closed);
        }
        let key = self.branch.bytes()?;
        if state.writers.get(&key) != Some(&self.transaction) {
            return Err(BranchError::RegistryPoisoned);
        }
        let entry = state.entries.get(&key).ok_or(BranchError::BranchMissing)?;
        if !entry.metadata().state().is_writable() {
            return Err(BranchError::InvalidState);
        }
        let now = super::ttl::wall_now()?;
        if state
            .expirations
            .get(&key)
            .is_some_and(|expiration| !expiration.permits_write(now))
        {
            return Err(BranchError::Expired);
        }
        if entry.metadata().head() != expected.head()
            || state.sequences.get(&key).copied().unwrap_or(0) != expected.change_sequence()
        {
            return Err(BranchError::StaleHead);
        }
        cancel.check()?;
        Ok(())
    }

    pub fn branch(&self) -> &BranchIdentity {
        &self.branch
    }
    pub fn transaction(&self) -> &TransactionId {
        &self.transaction
    }

    pub fn release(mut self) -> Result<(), BranchError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| BranchError::RegistryPoisoned)?;
        let key = self.branch.bytes()?;
        if state.writers.get(&key) != Some(&self.transaction) {
            state.fail_closed = true;
            return Err(BranchError::RegistryPoisoned);
        }
        state.writers.remove(&key);
        self.released = true;
        Ok(())
    }
}

impl Drop for WriterPermit {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        match self.state.lock() {
            Ok(mut state) => match self.branch.bytes() {
                Ok(key) if state.writers.get(&key) == Some(&self.transaction) => {
                    state.writers.remove(&key);
                }
                _ => state.fail_closed = true,
            },
            Err(poisoned) => poisoned.into_inner().fail_closed = true,
        }
    }
}

impl RootRegistry {
    pub fn try_writer(
        &self,
        branch: &BranchIdentity,
        transaction: TransactionId,
        cancel: &CancellationToken,
    ) -> Result<WriterPermit, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.maintenance {
            return Err(BranchError::PublicationBusy);
        }
        if state.read_only {
            return Err(BranchError::ReadOnly);
        }
        if state.closed {
            return Err(BranchError::Closed);
        }
        super::catalog::check_identity(&state.root, branch)?;
        let key = branch.bytes()?;
        let entry = state.entries.get(&key).ok_or(BranchError::BranchMissing)?;
        if !entry.metadata().state().is_writable() {
            return Err(BranchError::InvalidState);
        }
        let now = super::ttl::wall_now()?;
        if state
            .expirations
            .get(&key)
            .is_some_and(|expiration| !expiration.permits_write(now))
        {
            return Err(BranchError::Expired);
        }
        if state.writers.contains_key(&key) {
            return Err(BranchError::WriterBusy);
        }
        state.writers.try_reserve(1)?;
        cancel.check()?;
        state.writers.insert(key, transaction.clone());
        Ok(WriterPermit {
            state: self.state.clone(),
            branch: branch.clone(),
            transaction,
            released: false,
        })
    }
}
