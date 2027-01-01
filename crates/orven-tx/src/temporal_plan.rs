use crate::{
    BranchComparison, DocumentSnapshot, MergeConflict, TemporalError, ThreeWayChange, ThreeWayKind,
    TransactionError,
};
use orven_branch::{BranchCatalog, BranchIdentity, HeadVersion, RootPin, RootRegistry};
use orven_core::{CollectionId, Revision, cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::TreeReader;
pub struct MergePlan {
    pub(crate) id: Revision,
    pub(crate) registry: RootRegistry,
    pub(crate) base: RootPin,
    pub(crate) source: RootPin,
    pub(crate) destination: RootPin,
    pub(crate) source_head: HeadVersion,
    pub(crate) destination_head: HeadVersion,
    pub(crate) collection: CollectionId,
    pub(crate) changes: Vec<ThreeWayChange>,
    pub(crate) conflicts: Vec<MergeConflict>,
    pub(crate) examined_keys: usize,
    pub(crate) compared_value_bytes: usize,
    pub(crate) shared_subtrees: u64,
    pub(crate) internal_page_reads: u64,
}
impl MergePlan {
    pub fn build<R: PageReader + ?Sized>(
        registry: &RootRegistry,
        reader: &TreeReader<'_, R>,
        source: &BranchIdentity,
        destination: &BranchIdentity,
        collection: CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Self, TransactionError> {
        if source == destination {
            return Err(TransactionError::ScopeMismatch);
        }
        let catalog_pin = registry.pin_catalog(cancel)?;
        let catalog = BranchCatalog::open(reader, catalog_pin.root(), cancel)?;
        let ancestor = catalog
            .common_ancestor(source, destination, 4096, cancel)?
            .ok_or(TemporalError::NoCommonAncestor)?;
        let base = registry.pin_snapshot(ancestor.reference(), cancel)?;
        let source_head = registry.head_version(source, cancel)?;
        let destination_head = registry.head_version(destination, cancel)?;
        let source_pin = registry.pin_reader(source, cancel)?;
        let destination_pin = registry.pin_reader(destination, cancel)?;
        if source_pin.root() != source_head.head().root()
            || destination_pin.root() != destination_head.head().root()
            || source_pin.reference().catalog_root() != catalog_pin.root()
            || destination_pin.reference().catalog_root() != catalog_pin.root()
        {
            return Err(TemporalError::StalePlan.into());
        }
        let comparison = BranchComparison::new(
            reader,
            registry.pin_snapshot(ancestor.reference(), cancel)?,
            registry.pin_reader(source, cancel)?,
            collection.clone(),
            cancel,
        )?;
        if comparison.after().root() != source_pin.root() {
            return Err(TemporalError::StalePlan.into());
        }
        let a = DocumentSnapshot::new(reader, &base)?;
        let b = DocumentSnapshot::new(reader, &source_pin)?;
        let c = DocumentSnapshot::new(reader, &destination_pin)?;
        let mut conflicts = a.policy_differences(&b, cancel)?;
        conflicts.extend(b.policy_differences(&c, cancel)?);
        conflicts.extend(a.schema_conflicts(&b, &collection, cancel)?);
        conflicts.extend(b.schema_conflicts(&c, &collection, cancel)?);
        let mut changes = Vec::new();
        let mut cursor = None;
        let mut examined_keys = 0usize;
        let mut compared_value_bytes = 0usize;
        let mut memory = 0usize;
        loop {
            let page = comparison.page(reader, cursor.as_ref(), 64, cancel)?;
            examined_keys = examined_keys.saturating_add(page.examined_keys);
            compared_value_bytes = compared_value_bytes.saturating_add(page.compared_value_bytes);
            if examined_keys > 4096 {
                return Err(TransactionError::Limit);
            }
            for diff in page.entries {
                if changes.len() >= 128 {
                    return Err(TransactionError::Limit);
                }
                let change = a.three_way_change(&b, &c, &collection, &diff.record, cancel)?;
                for document in [&change.base, &change.source, &change.destination]
                    .into_iter()
                    .flatten()
                {
                    memory = memory.saturating_add(document.body().map_or(1024, |v| {
                        v.footprint().estimated_memory_bytes.saturating_add(1024)
                    }));
                }
                if memory > 16_777_216 {
                    return Err(TransactionError::Limit);
                }
                if let Some(conflict) = change
                    .insert_conflict()
                    .or_else(|| change.update_conflict())
                    .or_else(|| change.delete_conflict())
                {
                    conflicts.push(conflict);
                }
                if matches!(
                    change.kind,
                    ThreeWayKind::SourceOnly | ThreeWayKind::Diverged
                ) {
                    conflicts.extend(a.record_policy_differences(
                        &b,
                        &collection,
                        &change.record,
                        cancel,
                    )?);
                    conflicts.extend(b.record_policy_differences(
                        &c,
                        &collection,
                        &change.record,
                        cancel,
                    )?);
                    if let Some(doc) = &change.source
                        && doc.body().is_some()
                        && orven_catalog::CatalogView::new(reader, c.root())
                            .collection(orven_catalog::CollectionSelector::Id(&collection), cancel)?
                            .is_some_and(|v| !v.is_retired())
                    {
                        conflicts.extend(c.unique_key_conflicts(&collection, doc, cancel)?);
                    }
                }
                changes.push(change);
            }
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        conflicts.sort_by(|a, b| {
            a.record
                .as_ref()
                .map(|r| r.as_str())
                .cmp(&b.record.as_ref().map(|r| r.as_str()))
                .then(a.kind.cmp(&b.kind))
                .then(a.detail.cmp(&b.detail))
        });
        conflicts.dedup();
        if conflicts.len() > 2048 {
            return Err(TransactionError::Limit);
        }
        Ok(Self {
            id: crate::catalog::catalog_revision()?,
            registry: registry.clone(),
            base,
            source: source_pin,
            destination: destination_pin,
            source_head,
            destination_head,
            collection,
            changes,
            conflicts,
            examined_keys,
            compared_value_bytes,
            shared_subtrees: comparison.physical_plan().shared_subtrees,
            internal_page_reads: comparison.physical_plan().internal_page_reads,
        })
    }
    pub fn id(&self) -> Revision {
        self.id
    }
    pub fn collection(&self) -> &CollectionId {
        &self.collection
    }
    pub fn changes(&self) -> &[ThreeWayChange] {
        &self.changes
    }
    pub fn conflicts(&self) -> &[MergeConflict] {
        &self.conflicts
    }
    pub fn base(&self) -> &RootPin {
        &self.base
    }
    pub fn source(&self) -> &RootPin {
        &self.source
    }
    pub fn destination(&self) -> &RootPin {
        &self.destination
    }
    pub fn observed_work(&self) -> (usize, usize, u64, u64) {
        (
            self.examined_keys,
            self.compared_value_bytes,
            self.shared_subtrees,
            self.internal_page_reads,
        )
    }
    pub fn heads(&self) -> (&HeadVersion, &HeadVersion) {
        (&self.source_head, &self.destination_head)
    }
    pub fn uses_registry(&self, registry: &RootRegistry) -> bool {
        registry.owns_pin(&self.base) && self.registry.owns_pin(&self.source)
    }
}
