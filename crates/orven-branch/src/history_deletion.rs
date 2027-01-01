use crate::catalog::{inline, snapshot_key};
use crate::{
    BranchError, CatalogEdit, CommitHistory, HistoryExpiryCandidate, HistoryOperation,
    HistoryRequirement, HistoryRetention, RootRegistry,
};
use orven_core::{cancellation::CancellationToken, page::PageReader, scope::SnapshotReference};
use orven_storage::tree::{LeafValue, Mutation};
fn reverse(prefix: u8, reference: &SnapshotReference) -> Vec<u8> {
    let mut key = vec![prefix];
    key.extend_from_slice(reference.snapshot.as_str().as_bytes());
    key
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn expire_history(
        &mut self,
        candidate: &HistoryExpiryCandidate,
        registry: &RootRegistry,
        authorize: &mut dyn FnMut(&HistoryRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if self.tree.base() != &candidate.catalog || registry.root()? != candidate.catalog {
            return Err(BranchError::StaleCatalog);
        }
        let policy = inline(self.tree.lookup(b"F", cancel)?)?
            .map(|b| HistoryRetention::decode(&b))
            .transpose()?
            .ok_or(BranchError::InvalidState)?;
        if policy != candidate.policy || self.snapshot_releases >= usize::from(policy.maximum_batch)
        {
            return Err(BranchError::InvalidLimit);
        }
        let key = crate::history::history_key(
            candidate.entry.snapshot.source_branch(),
            candidate.entry.generation,
        )?;
        let mut entry = CommitHistory::decode(
            &inline(self.tree.lookup(&key, cancel)?)?.ok_or(BranchError::HistoryMissing)?,
        )?;
        if entry != candidate.entry || entry.expired {
            return Err(BranchError::InvalidSnapshot);
        }
        let head = self
            .read_entry(entry.snapshot.source_branch(), cancel)?
            .ok_or(BranchError::BranchMissing)?;
        let now = crate::ttl::wall_now()?;
        let catalog = crate::BranchCatalog::open(self.reader, self.tree.base(), cancel)?;
        let cutoff = catalog.history_retention_cutoff(
            entry.snapshot.source_branch(),
            policy.keep_last,
            cancel,
        )?;
        if entry.generation >= cutoff
            || entry.snapshot.reference().revision == head.metadata().head().revision()
            || entry.recorded_at.is_none_or(|t| {
                i128::from(now.unix_micros()) - i128::from(t.unix_micros())
                    < i128::from(policy.maximum_age_micros)
            })
        {
            return Err(BranchError::InvalidState);
        }
        if !authorize(&HistoryRequirement {
            operation: HistoryOperation::ExpireHistory,
            database: self.tree.base().database().clone(),
            snapshot: Some(entry.snapshot.reference().clone()),
            name: None,
        }) {
            return Err(BranchError::ScopeMismatch);
        }
        self.check_snapshot_release(entry.snapshot.reference(), registry, true, false, cancel)?;
        let reference = entry.snapshot.reference();
        let backlink = inline(self.tree.lookup(&reverse(b'Y', reference), cancel)?)?
            .ok_or(BranchError::InvalidEncoding)?;
        if backlink != key {
            return Err(BranchError::InvalidEncoding);
        }
        let snapshot_key = snapshot_key(reference)?;
        let backlink_key = reverse(b'Y', reference);
        entry.expired = true;
        let bytes = entry.encode()?;
        self.tree.apply_batch(
            &[
                Mutation::Remove(&snapshot_key),
                Mutation::Remove(&backlink_key),
                Mutation::Replace(&key, LeafValue::Inline(&bytes)),
            ],
            cancel,
        )?;
        self.history_retention_lock = Some(policy);
        self.snapshot_releases += 1;
        Ok(())
    }
    fn check_snapshot_release(
        &mut self,
        reference: &SnapshotReference,
        registry: &RootRegistry,
        history: bool,
        checkpoint: bool,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if self.tree.base() != &registry.root()? {
            return Err(BranchError::StaleCatalog);
        }
        let snapshot = self
            .read_snapshot(reference, cancel)?
            .ok_or(BranchError::MissingSnapshot)?;
        if registry.snapshot_protected(reference, snapshot.root(), None)?
            || (!checkpoint
                && self
                    .tree
                    .lookup(&reverse(b'Z', reference), cancel)?
                    .is_some())
            || crate::history_holds::count(inline(
                self.tree
                    .lookup(&crate::history_holds::hold_count_key(reference), cancel)?,
            )?)? > 0
            || (!history
                && self
                    .tree
                    .lookup(&reverse(b'Y', reference), cancel)?
                    .is_some())
        {
            return Err(BranchError::SnapshotPinned);
        }
        let catalog = crate::BranchCatalog::open(self.reader, self.tree.base(), cancel)?;
        let mut cursor = None;
        loop {
            let page = catalog.list(self.tree.base().database(), 1024, cursor.as_ref(), cancel)?;
            if page.entries().iter().any(|e| {
                e.metadata().state().is_readable()
                    && e.metadata().lineage().base() == Some(reference)
            }) {
                return Err(BranchError::SnapshotPinned);
            }
            cursor = page.next_cursor().cloned();
            if cursor.is_none() {
                break;
            }
        }
        Ok(())
    }
    pub fn delete_snapshot(
        &mut self,
        reference: &SnapshotReference,
        registry: &RootRegistry,
        authorize: &mut dyn FnMut(&HistoryRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if self.snapshot_releases >= 256 {
            return Err(BranchError::RegistryLimit);
        }
        if !authorize(&HistoryRequirement {
            operation: HistoryOperation::DeleteSnapshot,
            database: self.tree.base().database().clone(),
            snapshot: Some(reference.clone()),
            name: None,
        }) {
            return Err(BranchError::ScopeMismatch);
        }
        self.check_snapshot_release(reference, registry, false, false, cancel)?;
        self.tree.remove(&snapshot_key(reference)?, cancel)?;
        self.snapshot_releases += 1;
        Ok(())
    }
}

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn delete_named_checkpoint(
        &mut self,
        name: &str,
        registry: &RootRegistry,
        authorize: &mut dyn FnMut(&HistoryRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if self.snapshot_releases >= 256 {
            return Err(BranchError::RegistryLimit);
        }
        let key = crate::checkpoint::checkpoint_key(name)?;
        let checkpoint = crate::NamedCheckpoint::decode(
            &inline(self.tree.lookup(&key, cancel)?)?.ok_or(BranchError::MissingSnapshot)?,
        )?;
        if checkpoint.name != name {
            return Err(BranchError::InvalidEncoding);
        }
        let reference = checkpoint.snapshot.reference();
        if !authorize(&HistoryRequirement {
            operation: HistoryOperation::DeleteSnapshot,
            database: self.tree.base().database().clone(),
            snapshot: Some(reference.clone()),
            name: Some(name.into()),
        }) {
            return Err(BranchError::ScopeMismatch);
        }
        self.check_snapshot_release(reference, registry, false, true, cancel)?;
        let reverse = reverse(b'Z', reference);
        if inline(self.tree.lookup(&reverse, cancel)?)?.as_ref() != Some(&key) {
            return Err(BranchError::InvalidEncoding);
        }
        self.tree.apply_batch(
            &[
                Mutation::Remove(&key),
                Mutation::Remove(&reverse),
                Mutation::Remove(&snapshot_key(reference)?),
            ],
            cancel,
        )?;
        self.snapshot_releases += 1;
        Ok(())
    }
}
