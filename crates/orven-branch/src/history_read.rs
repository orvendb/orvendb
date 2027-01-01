use crate::{
    BranchCatalog, BranchError, BranchIdentity, CommitHistory, RootPin, RootPinKind, RootReference,
    RootRegistry,
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::TreeReader;
pub struct HistoricalRoot {
    entry: CommitHistory,
    pin: RootPin,
}
impl HistoricalRoot {
    pub fn entry(&self) -> &CommitHistory {
        &self.entry
    }
    pub fn pin(&self) -> &RootPin {
        &self.pin
    }
}
impl RootRegistry {
    pub fn pin_as_of_time<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        branch: &BranchIdentity,
        at: orven_core::clock::Timestamp,
        cancel: &CancellationToken,
    ) -> Result<HistoricalRoot, BranchError> {
        let catalog_pin = self.pin_catalog(cancel)?;
        let catalog = BranchCatalog::open(reader, catalog_pin.root(), cancel)?;
        let entry = catalog
            .history_as_of_time(branch, at, cancel)?
            .ok_or(BranchError::HistoryMissing)?;
        self.pin_history_entry(entry, cancel)
    }
    pub fn pin_named_checkpoint<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<RootPin, BranchError> {
        let catalog_pin = self.pin_catalog(cancel)?;
        let catalog = BranchCatalog::open(reader, catalog_pin.root(), cancel)?;
        let checkpoint = catalog
            .named_checkpoint(name, cancel)?
            .ok_or(BranchError::HistoryMissing)?;
        self.pin_snapshot(checkpoint.snapshot.reference(), cancel)
    }

    pub fn pin_catalog(&self, cancel: &CancellationToken) -> Result<RootPin, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.history_release {
            return Err(BranchError::PublicationBusy);
        }
        if state.closed {
            return Err(BranchError::Closed);
        }
        if state.pins.len() >= 65536 {
            return Err(BranchError::RegistryLimit);
        }
        let id = state
            .next_pin
            .checked_add(1)
            .ok_or(BranchError::SequenceExhausted)?;
        let reference = RootReference {
            kind: RootPinKind::Catalog,
            root: state.root.clone(),
            catalog: state.root.clone(),
            branch: None,
            snapshot: None,
        };
        state.pins.try_reserve(1)?;
        state.pins.insert(id, reference.clone());
        state.next_pin = id;
        Ok(RootPin {
            state: self.state.clone(),
            id: Some(id),
            reference,
        })
    }
    pub(crate) fn pin_history_entry(
        &self,
        entry: CommitHistory,
        cancel: &CancellationToken,
    ) -> Result<HistoricalRoot, BranchError> {
        if entry.expired {
            return Err(BranchError::HistoryExpired);
        }
        let pin = self
            .pin_snapshot(entry.snapshot.reference(), cancel)
            .map_err(|e| match e {
                BranchError::MissingSnapshot => BranchError::HistoryExpired,
                other => other,
            })?;
        if pin.root() != entry.snapshot.root()
            || pin.reference().branch() != Some(entry.snapshot.source_branch())
        {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(HistoricalRoot { entry, pin })
    }
    pub fn pin_as_of_revision<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        branch: &BranchIdentity,
        revision: Revision,
        cancel: &CancellationToken,
    ) -> Result<HistoricalRoot, BranchError> {
        let catalog_pin = self.pin_catalog(cancel)?;
        let catalog = BranchCatalog::open(reader, catalog_pin.root(), cancel)?;
        let entry = catalog
            .history_revision(branch, revision, cancel)?
            .ok_or(BranchError::HistoryMissing)?;
        self.pin_history_entry(entry, cancel)
    }
}
