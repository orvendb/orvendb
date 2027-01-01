use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::{
    AppendAllocator,
    tree::{AllocatorTreePages, FrozenTree, TreeReader, TreeRoot},
};

use super::{
    BranchCatalog, BranchCatalogEntry, BranchError, BranchHead, BranchIdentity, BranchKind,
    CatalogEdit, PreparedBranchWrite, catalog::check_identity,
};

pub(crate) fn entries<R: PageReader + ?Sized>(
    catalog: &BranchCatalog<'_, '_, R>,
    cancel: &CancellationToken,
) -> Result<HashMap<[u8; 16], BranchCatalogEntry>, BranchError> {
    let mut entries = HashMap::new();
    let mut cursor = None;
    loop {
        let page = catalog.list(catalog.root().database(), 1024, cursor.as_ref(), cancel)?;
        if entries.len() + page.entries().len() > 65536 {
            return Err(BranchError::RegistryLimit);
        }
        entries.try_reserve(page.entries().len())?;
        for entry in page.entries() {
            entries.insert(entry.metadata().identity().bytes()?, entry.clone());
        }
        cursor = page.next_cursor().cloned();
        if cursor.is_none() {
            break;
        }
    }
    if entries.len() as u64 != catalog.state.maximum_order {
        return Err(BranchError::InvalidEncoding);
    }
    super::depth::validate_index(catalog, &entries, cancel)?;
    Ok(entries)
}
pub struct PreparedCatalog {
    pub(crate) sequences: HashMap<[u8; 16], u64>,
    pub(crate) expirations: HashMap<[u8; 16], super::BranchExpiration>,
    pub(crate) quota: Option<super::BranchQuota>,
    pub(crate) guards: Vec<super::RootPin>,
    pub(crate) durable: Vec<super::RootReference>,
    pub(crate) base: TreeRoot,
    pub(crate) frozen: FrozenTree,
    pub(crate) entries: HashMap<[u8; 16], BranchCatalogEntry>,
}
impl PreparedCatalog {
    pub fn chain(mut self, mut next: Self) -> Result<Self, BranchError> {
        if !self.root().same_version(&next.base) {
            return Err(BranchError::StaleCatalog);
        }
        next.guards.try_reserve(self.guards.len())?;
        next.guards.append(&mut self.guards);
        next.base = self.base.clone();
        Ok(next)
    }
    pub fn allocated_pages(&self) -> &[orven_core::page::PageId] {
        self.frozen.allocated_pages()
    }
    pub fn root(&self) -> &TreeRoot {
        self.frozen.root()
    }
}
pub(crate) struct RegistryState {
    pub(crate) history_release: bool,
    pub(crate) read_only: bool,
    pub(crate) maintenance: bool,
    pub(crate) publication: Option<u64>,
    pub(crate) next_publication: u64,
    pub(crate) writers: HashMap<[u8; 16], orven_core::identifier::TransactionId>,
    pub(crate) closed: bool,
    pub(crate) sequences: HashMap<[u8; 16], u64>,
    pub(crate) expirations: HashMap<[u8; 16], super::BranchExpiration>,
    pub(crate) reservations: HashMap<u64, u64>,
    pub(crate) next_reservation: u64,
    pub(crate) quota: Option<super::BranchQuota>,
    pub(crate) durable: Vec<super::RootReference>,
    pub(crate) pins: HashMap<u64, super::RootReference>,
    pub(crate) next_pin: u64,
    pub(crate) fail_closed: bool,
    pub(crate) root: TreeRoot,
    pub(crate) entries: HashMap<[u8; 16], BranchCatalogEntry>,
    pub(crate) epoch: u64,
}
#[derive(Clone)]
pub struct RootRegistry {
    pub(crate) state: Arc<Mutex<RegistryState>>,
}
impl RootRegistry {
    pub fn owns_pin(&self, pin: &super::RootPin) -> bool {
        Arc::ptr_eq(&self.state, &pin.state)
    }
    pub fn same_authority(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }
    pub fn new<R: PageReader + ?Sized>(
        catalog: &BranchCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Self, BranchError> {
        Ok(Self {
            state: Arc::new(Mutex::new(RegistryState {
                history_release: false,
                read_only: false,
                maintenance: false,
                publication: None,
                next_publication: 0,
                writers: HashMap::new(),
                pins: HashMap::new(),
                next_pin: 0,
                fail_closed: false,
                root: catalog.root().clone(),
                closed: false,
                sequences: super::sequence::sequences(catalog, cancel)?,
                expirations: super::ttl::expirations(catalog, cancel)?,
                reservations: HashMap::new(),
                next_reservation: 0,
                quota: catalog.quota(cancel)?,
                durable: super::retention::snapshot_references(catalog, cancel)?,
                entries: entries(catalog, cancel)?,
                epoch: 1,
            })),
        })
    }
    pub(crate) fn lock(&self) -> Result<MutexGuard<'_, RegistryState>, BranchError> {
        let state = self
            .state
            .lock()
            .map_err(|_| BranchError::RegistryPoisoned)?;
        if state.fail_closed {
            return Err(BranchError::RegistryPoisoned);
        }
        Ok(state)
    }
    pub fn root(&self) -> Result<TreeRoot, BranchError> {
        Ok(self.lock()?.root.clone())
    }
    pub fn entry(
        &self,
        identity: &BranchIdentity,
    ) -> Result<Option<BranchCatalogEntry>, BranchError> {
        let state = self.lock()?;
        check_identity(&state.root, identity)?;
        Ok(state.entries.get(&identity.bytes()?).cloned())
    }
    pub fn publish(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        cancel: &CancellationToken,
    ) -> Result<TreeRoot, BranchError> {
        self.publish_with_reservation(expected, prepared, None, cancel)
    }
    pub fn publish_reserved(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        reservation: &mut super::CapacityReservation,
        cancel: &CancellationToken,
    ) -> Result<TreeRoot, BranchError> {
        self.publish_with_reservation(expected, prepared, Some(reservation), cancel)
    }
    fn publish_with_reservation(
        &self,
        expected: &TreeRoot,
        prepared: PreparedCatalog,
        reservation: Option<&mut super::CapacityReservation>,
        cancel: &CancellationToken,
    ) -> Result<TreeRoot, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.closed {
            return Err(BranchError::Closed);
        }
        if state.publication.is_some() || state.maintenance {
            return Err(BranchError::PublicationBusy);
        }
        let epoch =
            self.validate_candidate(&state, expected, &prepared, reservation.as_deref(), cancel)?;
        if let Some(lease) = reservation {
            let id = lease.id.take().ok_or(BranchError::InvalidState)?;
            state.reservations.remove(&id);
        }
        state.root = prepared.frozen.root().clone();
        state.durable = prepared.durable;
        state.quota = prepared.quota;
        state.expirations = prepared.expirations;
        state.sequences = prepared.sequences;
        state.entries = prepared.entries;
        state.epoch = epoch;
        let root = state.root.clone();
        drop(state);
        drop(prepared.guards);
        Ok(root)
    }
    pub(crate) fn validate_candidate(
        &self,
        state: &RegistryState,
        expected: &TreeRoot,
        prepared: &PreparedCatalog,
        reservation: Option<&super::CapacityReservation>,
        cancel: &CancellationToken,
    ) -> Result<u64, BranchError> {
        if state.read_only {
            return Err(BranchError::ReadOnly);
        }
        super::history_publication::validate_removals(state, prepared)?;
        if prepared
            .guards
            .iter()
            .any(|guard| !Arc::ptr_eq(&guard.state, &self.state))
        {
            return Err(BranchError::ScopeMismatch);
        }
        if !state.root.same_version(expected) || !prepared.base.same_version(expected) {
            return Err(BranchError::StaleCatalog);
        }
        if prepared.root().store_id() != expected.store_id()
            || prepared.root().database() != expected.database()
            || prepared.root().page_size() != expected.page_size()
        {
            return Err(BranchError::ScopeMismatch);
        }
        let old_main = state
            .entries
            .values()
            .find(|entry| entry.metadata().kind() == BranchKind::Main)
            .map(|entry| entry.metadata().identity());
        let new_main = prepared
            .entries
            .values()
            .find(|entry| entry.metadata().kind() == BranchKind::Main)
            .map(|entry| entry.metadata().identity());
        if old_main.is_some() && old_main != new_main {
            return Err(BranchError::ProtectedMain);
        }
        let now = super::ttl::wall_now()?;
        for (id, previous) in &state.entries {
            let next = prepared
                .entries
                .get(id)
                .ok_or(BranchError::InvalidMetadata)?;
            let old_sequence = state.sequences.get(id).copied().unwrap_or(0);
            let new_sequence = prepared.sequences.get(id).copied().unwrap_or(0);
            if new_sequence < old_sequence
                || (previous != next && new_sequence <= old_sequence)
                || next.metadata().head().generation() < previous.metadata().head().generation()
                || (previous.metadata().head() != next.metadata().head()
                    && next.metadata().head().generation()
                        <= previous.metadata().head().generation())
            {
                return Err(BranchError::StaleHead);
            }
        }
        for (id, next) in &prepared.entries {
            if let Some(previous) = state.entries.get(id) {
                let data_changed = previous.metadata().head().root()
                    != next.metadata().head().root()
                    || previous.metadata().head().revision() != next.metadata().head().revision();
                if data_changed
                    && prepared
                        .expirations
                        .get(id)
                        .is_some_and(|expiration| !expiration.permits_write(now))
                {
                    return Err(BranchError::Expired);
                }
            }
        }
        let owned = if let Some(lease) = reservation.as_ref() {
            if !Arc::ptr_eq(&lease.state, &self.state) {
                return Err(BranchError::ScopeMismatch);
            }
            let id = lease.id.ok_or(BranchError::InvalidState)?;
            let amount = *state
                .reservations
                .get(&id)
                .ok_or(BranchError::InvalidState)?;
            if amount != lease.amount {
                return Err(BranchError::InvalidState);
            }
            amount
        } else {
            0
        };
        let additional = prepared
            .entries
            .len()
            .checked_sub(state.entries.len())
            .ok_or(BranchError::InvalidMetadata)? as u64;
        if additional > 0 && state.quota.is_some() && owned == 0 {
            return Err(BranchError::ReservationRequired);
        }
        if reservation.is_some() && additional > owned {
            return Err(BranchError::QuotaExceeded);
        }
        let other_reserved: u64 = state.reservations.values().sum::<u64>() - owned;
        if prepared.entries.len() as u64 + other_reserved
            > prepared
                .quota
                .map_or(65536, |quota| quota.maximum_retained_branches())
        {
            return Err(BranchError::QuotaExceeded);
        }
        if prepared.entries.len() as u64
            > prepared
                .quota
                .map_or(65536, |quota| quota.maximum_retained_branches())
        {
            return Err(BranchError::QuotaExceeded);
        }
        let epoch = state
            .epoch
            .checked_add(1)
            .ok_or(BranchError::SequenceExhausted)?;
        cancel.check()?;
        Ok(epoch)
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn apply_head(
        &mut self,
        permit: &super::WriterPermit,
        expected: &super::HeadVersion,
        head: BranchHead,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        permit.check_head(expected, cancel)?;
        let identity = expected.identity();
        let entry = self
            .read_entry(identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        if !entry.metadata().state().is_writable() {
            return Err(BranchError::InvalidState);
        }
        if entry.metadata().head() != expected.head()
            || self.change_sequence(identity, cancel)? != expected.change_sequence()
            || expected.head().generation().get().checked_add(1) != Some(head.generation().get())
        {
            return Err(BranchError::StaleHead);
        }
        if head.root().store_id() != identity.store_id()
            || head.root().database() != identity.database()
            || head.root().page_size() != self.tree.base().page_size()
            || head.revision() == expected.head().revision()
        {
            return Err(BranchError::ScopeMismatch);
        }
        let now = super::ttl::wall_now()?;
        if self
            .expiration(identity, cancel)?
            .is_some_and(|expiry| !expiry.permits_write(now))
        {
            return Err(BranchError::Expired);
        }
        let replacement = BranchCatalogEntry::new(
            entry.metadata().updated(head, entry.metadata().state())?,
            entry.name(),
        )?;
        let previous = self.record_history_head(
            identity,
            expected.head(),
            None,
            entry.metadata().lineage().base().cloned(),
            cancel,
        )?;
        self.replace_descriptor(&replacement, cancel)?;
        self.record_history_head(
            identity,
            replacement.metadata().head(),
            Some(previous.recorded_at.map_or(now, |old| old.max(now))),
            Some(previous.snapshot.reference().clone()),
            cancel,
        )?;
        Ok(())
    }
    pub fn apply_write(
        &mut self,
        prepared: PreparedBranchWrite,
        cancel: &CancellationToken,
    ) -> Result<BranchHead, BranchError> {
        let now = super::ttl::wall_now()?;
        if self
            .expiration(&prepared.identity, cancel)?
            .is_some_and(|expiration| !expiration.permits_write(now))
        {
            return Err(BranchError::Expired);
        }
        let entry = self
            .read_entry(&prepared.identity, cancel)?
            .ok_or(BranchError::BranchMissing)?;
        if !entry.metadata().state().is_writable() {
            return Err(BranchError::InvalidState);
        }
        if entry.metadata().head() != &prepared.expected
            || self.change_sequence(&prepared.identity, cancel)? != prepared.expected_sequence
        {
            return Err(BranchError::StaleHead);
        }
        if prepared.tree.root().database() != prepared.identity.database()
            || prepared.tree.root().store_id() != prepared.identity.store_id()
            || prepared.tree.root().page_size() != self.tree.base().page_size()
        {
            return Err(BranchError::ScopeMismatch);
        }
        let generation = prepared
            .expected
            .generation()
            .get()
            .checked_add(1)
            .and_then(std::num::NonZeroU64::new)
            .ok_or(BranchError::SequenceExhausted)?;
        let head = BranchHead::new(prepared.tree.root().clone(), prepared.revision, generation);
        let replacement = BranchCatalogEntry::new(
            entry
                .metadata()
                .updated(head.clone(), entry.metadata().state())?,
            entry.name(),
        )?;
        let previous = self.record_history_head(
            &prepared.identity,
            &prepared.expected,
            None,
            entry.metadata().lineage().base().cloned(),
            cancel,
        )?;
        self.guards.try_reserve(1)?;
        self.replace_descriptor(&replacement, cancel)?;
        self.record_history_head(
            &prepared.identity,
            &head,
            Some(previous.recorded_at.map_or(now, |old| old.max(now))),
            Some(previous.snapshot.reference().clone()),
            cancel,
        )?;
        if let Some(pin) = prepared.pin {
            self.guards.push(pin);
        }
        Ok(head)
    }
    pub fn prepare(
        mut self,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<PreparedCatalog, BranchError> {
        let base = self.tree.base().clone();
        let guards = std::mem::take(&mut self.guards);
        let frozen = self.freeze(allocator, cancel)?;
        let pages = AllocatorTreePages::new(allocator, base.database().clone());
        let reader = TreeReader::new(
            &pages,
            base.store_id().clone(),
            base.database().clone(),
            base.page_size(),
        );
        let catalog = BranchCatalog::open(&reader, frozen.root(), cancel)?;
        let entries = entries(&catalog, cancel)?;
        let durable = super::retention::snapshot_references(&catalog, cancel)?;
        let quota = catalog.quota(cancel)?;
        let expirations = super::ttl::expirations(&catalog, cancel)?;
        let sequences = super::sequence::sequences(&catalog, cancel)?;
        Ok(PreparedCatalog {
            guards,
            base,
            frozen,
            entries,
            durable,
            quota,
            expirations,
            sequences,
        })
    }
}
