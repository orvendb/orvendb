use crate::{DocumentSnapshot, RecordDifference, TransactionError};
use orven_branch::{BranchIdentity, RootPin};
use orven_catalog::{CatalogRoots, CatalogView, CollectionSelector, RootKey, RootKind};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{
    DiffKeyLimits, LocalTreeRoot, TreeDiffCursor, TreeDiffLimits, TreeDiffPlan, TreeReader,
    TreeRoot,
};
pub struct BranchComparison {
    before: RootPin,
    after: RootPin,
    collection: CollectionId,
    plan: TreeDiffPlan,
}
#[derive(Clone)]
pub struct ComparisonCursor {
    before: TreeRoot,
    after: TreeRoot,
    before_branch: BranchIdentity,
    after_branch: BranchIdentity,
    collection: CollectionId,
    position: TreeDiffCursor,
}
pub struct ComparisonPage {
    pub entries: Vec<RecordDifference>,
    pub next: Option<ComparisonCursor>,
    pub examined_keys: usize,
    pub compared_value_bytes: usize,
    pub result_memory_bytes: usize,
}
impl BranchComparison {
    pub fn new<R: PageReader + ?Sized>(
        reader: &TreeReader<'_, R>,
        before: RootPin,
        after: RootPin,
        collection: CollectionId,
        cancel: &CancellationToken,
    ) -> Result<Self, TransactionError> {
        let a = DocumentSnapshot::new(reader, &before)?;
        let b = DocumentSnapshot::new(reader, &after)?;
        a.comparison_scope(&b)?;
        let left = collection_root(&a, &collection, cancel)?;
        let right = collection_root(&b, &collection, cancel)?;
        let plan = reader.plan_tree_diff(&left, &right, TreeDiffLimits::default(), cancel)?;
        Ok(Self {
            before,
            after,
            collection,
            plan,
        })
    }
    pub fn before(&self) -> &RootPin {
        &self.before
    }
    pub fn after(&self) -> &RootPin {
        &self.after
    }
    pub fn collection(&self) -> &CollectionId {
        &self.collection
    }
    pub fn physical_plan(&self) -> &TreeDiffPlan {
        &self.plan
    }
    pub fn page<R: PageReader + ?Sized>(
        &self,
        reader: &TreeReader<'_, R>,
        cursor: Option<&ComparisonCursor>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<ComparisonPage, TransactionError> {
        if !(1..=256).contains(&maximum) {
            return Err(TransactionError::Limit);
        }
        let a = DocumentSnapshot::new(reader, &self.before)?;
        let b = DocumentSnapshot::new(reader, &self.after)?;
        if cursor.is_some_and(|c| {
            c.before != *a.root()
                || c.after != *b.root()
                || c.before_branch != *a.branch()
                || c.after_branch != *b.branch()
                || c.collection != self.collection
        }) {
            return Err(TransactionError::ScopeMismatch);
        }
        let mut position = cursor.map(|c| c.position.clone());
        let mut result = ComparisonPage {
            entries: Vec::new(),
            next: None,
            examined_keys: 0,
            compared_value_bytes: 0,
            result_memory_bytes: 0,
        };
        loop {
            cancel.check()?;
            let keys = reader.diff_keys(
                &self.plan,
                position.as_ref(),
                DiffKeyLimits {
                    maximum_changes: 1,
                    maximum_examined: 4096 - result.examined_keys,
                    maximum_bytes: 16_777_216,
                    maximum_pages: 4096,
                },
                cancel,
            )?;
            let mut accept = true;
            for entry in keys.entries {
                let id = std::str::from_utf8(&entry.key)
                    .map_err(|_| TransactionError::InvalidKey)?
                    .parse::<RecordId>()
                    .map_err(|_| TransactionError::InvalidKey)?;
                if let Some(change) = a.record_difference(&b, &self.collection, &id, cancel)? {
                    let bytes = [&change.before, &change.after]
                        .into_iter()
                        .flatten()
                        .map(|d| {
                            d.body().map_or(1024, |body| {
                                body.footprint().estimated_memory_bytes.saturating_add(1024)
                            })
                        })
                        .fold(0usize, usize::saturating_add);
                    if result.result_memory_bytes.saturating_add(bytes) > 16_777_216 {
                        if result.examined_keys == 0 {
                            return Err(TransactionError::Limit);
                        }
                        accept = false;
                        break;
                    }
                    result.result_memory_bytes = result.result_memory_bytes.saturating_add(bytes);
                    result.entries.push(change);
                }
            }
            if !accept {
                break;
            }
            result.examined_keys += keys.examined;
            result.compared_value_bytes = result
                .compared_value_bytes
                .saturating_add(keys.compared_bytes);
            position = keys.next;
            if position.is_none() || result.entries.len() >= maximum || result.examined_keys >= 4096
            {
                break;
            }
        }
        result.next = position.map(|position| ComparisonCursor {
            before: a.root().clone(),
            after: b.root().clone(),
            before_branch: a.branch().clone(),
            after_branch: b.branch().clone(),
            collection: self.collection.clone(),
            position,
        });
        Ok(result)
    }
}
fn collection_root<R: PageReader + ?Sized>(
    snapshot: &DocumentSnapshot<'_, '_, R>,
    collection: &CollectionId,
    cancel: &CancellationToken,
) -> Result<TreeRoot, TransactionError> {
    if CatalogView::new(snapshot.reader, snapshot.root())
        .collection(CollectionSelector::Id(collection), cancel)?
        .is_some_and(|m| !m.is_retired())
        && let Some(root) = CatalogRoots::lookup(
            snapshot.reader,
            snapshot.root(),
            &RootKey::new(RootKind::Collection, collection.as_str())?,
            cancel,
        )?
    {
        return Ok(root);
    }
    let root = snapshot.root();
    Ok(TreeRoot::new(
        root.store_id().clone(),
        root.database().clone(),
        root.page_size(),
        LocalTreeRoot::empty(),
    ))
}
