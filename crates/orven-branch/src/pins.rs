use std::sync::{Arc, Mutex};

use orven_core::{cancellation::CancellationToken, scope::SnapshotReference};
use orven_storage::tree::TreeRoot;

use super::{BranchError, BranchIdentity, RootRegistry, registry::RegistryState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RootPinKind {
    DecisionSource,
    Catalog,
    BranchHead,
    Reader,
    Transaction,
    NamedSnapshot,
    DescendantBase,
}
#[derive(Clone, Debug)]
pub struct RootReference {
    pub(crate) kind: RootPinKind,
    pub(crate) root: TreeRoot,
    pub(crate) catalog: TreeRoot,
    pub(crate) branch: Option<BranchIdentity>,
    pub(crate) snapshot: Option<SnapshotReference>,
}
impl RootReference {
    pub fn kind(&self) -> RootPinKind {
        self.kind
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn catalog_root(&self) -> &TreeRoot {
        &self.catalog
    }
    pub fn branch(&self) -> Option<&BranchIdentity> {
        self.branch.as_ref()
    }
    pub fn snapshot(&self) -> Option<&SnapshotReference> {
        self.snapshot.as_ref()
    }
}
pub struct RootPin {
    pub(crate) state: Arc<Mutex<RegistryState>>,
    pub(crate) id: Option<u64>,
    pub(crate) reference: RootReference,
}
impl RootPin {
    pub fn same_authority(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }
    pub fn release(mut self) -> Result<(), BranchError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| BranchError::RegistryPoisoned)?;
        let id = self.id.take().ok_or(BranchError::InvalidState)?;
        if state.pins.remove(&id).is_none() {
            state.fail_closed = true;
            return Err(BranchError::RegistryPoisoned);
        }
        Ok(())
    }
    pub fn root(&self) -> &TreeRoot {
        self.reference.root()
    }
    pub fn reference(&self) -> &RootReference {
        &self.reference
    }
}
impl Drop for RootPin {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            match self.state.lock() {
                Ok(mut state) => {
                    state.pins.remove(&id);
                }
                Err(poisoned) => {
                    poisoned.into_inner().fail_closed = true;
                }
            }
        }
    }
}
impl RootRegistry {
    pub fn references(
        &self,
        database: &orven_core::scope::DatabaseScope,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<Vec<RootReference>, BranchError> {
        cancel.check()?;
        let state = self.lock()?;
        if database != state.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        if maximum == 0 || maximum > 1_048_576 {
            return Err(BranchError::InvalidLimit);
        }
        let heads = state
            .entries
            .values()
            .filter(|entry| entry.metadata().state().is_readable())
            .count();
        let count = 1 + heads + state.durable.len() + state.pins.len();
        if count > maximum {
            return Err(BranchError::RegistryLimit);
        }
        let mut references = Vec::new();
        references.try_reserve_exact(count)?;
        references.push(RootReference {
            kind: RootPinKind::Catalog,
            root: state.root.clone(),
            catalog: state.root.clone(),
            branch: None,
            snapshot: None,
        });
        for entry in state
            .entries
            .values()
            .filter(|entry| entry.metadata().state().is_readable())
        {
            references.push(RootReference {
                kind: RootPinKind::BranchHead,
                root: entry.metadata().head().root().clone(),
                catalog: state.root.clone(),
                branch: Some(entry.metadata().identity().clone()),
                snapshot: None,
            });
        }
        references.extend(state.durable.iter().cloned());
        references.extend(state.pins.values().cloned());
        cancel.check()?;
        Ok(references)
    }
    pub fn retained_count(&self, kind: RootPinKind) -> Result<usize, BranchError> {
        Ok(self
            .lock()?
            .durable
            .iter()
            .filter(|reference| reference.kind == kind)
            .count())
    }
    pub fn pin_snapshot(
        &self,
        reference: &SnapshotReference,
        cancel: &CancellationToken,
    ) -> Result<RootPin, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.history_release {
            return Err(BranchError::PublicationBusy);
        }
        if state.closed {
            return Err(BranchError::Closed);
        }
        cancel.check()?;
        if &reference.database != state.root.database() {
            return Err(BranchError::ScopeMismatch);
        }
        let record = state
            .durable
            .iter()
            .find(|record| {
                record.kind == RootPinKind::NamedSnapshot
                    && record.snapshot.as_ref() == Some(reference)
            })
            .cloned()
            .ok_or(BranchError::MissingSnapshot)?;
        if state.pins.len() >= 65536 {
            return Err(BranchError::RegistryLimit);
        }
        let id = state
            .next_pin
            .checked_add(1)
            .ok_or(BranchError::SequenceExhausted)?;
        state.pins.try_reserve(1)?;
        state.pins.insert(id, record.clone());
        state.next_pin = id;
        Ok(RootPin {
            state: self.state.clone(),
            id: Some(id),
            reference: record,
        })
    }
    pub(crate) fn pin(
        &self,
        identity: &BranchIdentity,
        kind: RootPinKind,
        cancel: &CancellationToken,
    ) -> Result<RootPin, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.history_release {
            return Err(BranchError::PublicationBusy);
        }
        if kind == RootPinKind::Transaction && state.read_only {
            return Err(BranchError::ReadOnly);
        }
        if kind == RootPinKind::Transaction && state.maintenance {
            return Err(BranchError::PublicationBusy);
        }
        if state.closed {
            return Err(BranchError::Closed);
        }
        super::catalog::check_identity(&state.root, identity)?;
        let entry = state
            .entries
            .get(&identity.bytes()?)
            .ok_or(BranchError::BranchMissing)?;
        let now = super::ttl::wall_now()?;
        if state
            .expirations
            .get(&identity.bytes()?)
            .is_some_and(|expiration| {
                if kind == RootPinKind::Transaction {
                    !expiration.permits_write(now)
                } else {
                    !expiration.permits_read(now)
                }
            })
        {
            return Err(BranchError::Expired);
        }
        if !entry.metadata().state().is_readable() {
            return Err(BranchError::InvalidState);
        }
        if kind == RootPinKind::Transaction && !entry.metadata().state().is_writable() {
            return Err(BranchError::InvalidState);
        }
        let reference = RootReference {
            kind,
            root: entry.metadata().head().root().clone(),
            catalog: state.root.clone(),
            branch: Some(identity.clone()),
            snapshot: None,
        };
        if state.pins.len() >= 65536 {
            return Err(BranchError::RegistryLimit);
        }
        let id = state
            .next_pin
            .checked_add(1)
            .ok_or(BranchError::SequenceExhausted)?;
        state.pins.try_reserve(1)?;
        state.pins.insert(id, reference.clone());
        state.next_pin = id;
        Ok(RootPin {
            state: self.state.clone(),
            id: Some(id),
            reference,
        })
    }
    pub fn pin_reader(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<RootPin, BranchError> {
        self.pin(identity, RootPinKind::Reader, cancel)
    }
    pub fn pin_transaction(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<RootPin, BranchError> {
        self.pin(identity, RootPinKind::Transaction, cancel)
    }
    pub fn active_pin_count(&self) -> Result<usize, BranchError> {
        Ok(self.lock()?.pins.len())
    }
}
