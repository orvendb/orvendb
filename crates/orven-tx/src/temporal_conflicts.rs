use crate::{DocumentSnapshot, ThreeWayChange, ThreeWayKind, TransactionError};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::StoredDocument;
use orven_storage::tree::LookupValue;
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum MergeConflictKind {
    Insert,
    UniqueKey,
    Update,
    UpdateDelete,
    LifecyclePolicy,
    DependencyPolicy,
    StatePolicy,
    Schema,
    IndexDefinition,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MergeConflict {
    pub kind: MergeConflictKind,
    pub record: Option<RecordId>,
    pub detail: String,
}
pub(crate) fn visible(doc: &Option<StoredDocument>) -> bool {
    doc.as_ref().is_some_and(|d| !d.is_deleted())
}
impl ThreeWayChange {
    pub fn insert_conflict(&self) -> Option<MergeConflict> {
        (self.kind == ThreeWayKind::Diverged
            && !visible(&self.base)
            && visible(&self.source)
            && visible(&self.destination))
        .then(|| MergeConflict {
            kind: MergeConflictKind::Insert,
            record: Some(self.record.clone()),
            detail: "Both branches inserted this record identity".into(),
        })
    }
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn unique_key_conflicts(
        &self,
        collection: &CollectionId,
        document: &StoredDocument,
        cancel: &CancellationToken,
    ) -> Result<Vec<MergeConflict>, TransactionError> {
        if document.identity().store() != self.root().store_id()
            || document.identity().database() != self.root().database()
            || document.identity().collection() != collection
        {
            return Err(TransactionError::ScopeMismatch);
        }
        let mut conflicts = Vec::new();
        for definition in self.indexes().definitions(collection, cancel)? {
            if !definition.unique() {
                continue;
            }
            let Some(key) = definition.values_key(document)? else {
                continue;
            };
            let root = self.indexes().checked_root(&definition, cancel)?;
            match self.reader.lookup_root(&root, &key, cancel)? {
                None => {}
                Some(LookupValue::Inline(owner)) => {
                    let owner: RecordId = std::str::from_utf8(&owner)
                        .map_err(|_| orven_index::IndexError::Encoding)?
                        .parse()
                        .map_err(|_| orven_index::IndexError::Encoding)?;
                    if &owner != document.identity().record() {
                        conflicts.push(MergeConflict {
                            kind: MergeConflictKind::UniqueKey,
                            record: Some(document.identity().record().clone()),
                            detail: definition.name().into(),
                        });
                    }
                }
                _ => return Err(orven_index::IndexError::Encoding.into()),
            }
        }
        Ok(conflicts)
    }
}

impl ThreeWayChange {
    pub fn update_conflict(&self) -> Option<MergeConflict> {
        (self.kind == ThreeWayKind::Diverged
            && visible(&self.base)
            && visible(&self.source)
            && visible(&self.destination))
        .then(|| MergeConflict {
            kind: MergeConflictKind::Update,
            record: Some(self.record.clone()),
            detail: "Both branches independently modified this record revision".into(),
        })
    }
}

impl ThreeWayChange {
    pub fn delete_conflict(&self) -> Option<MergeConflict> {
        (self.kind == ThreeWayKind::Diverged
            && visible(&self.base)
            && visible(&self.source) != visible(&self.destination))
        .then(|| MergeConflict {
            kind: MergeConflictKind::UpdateDelete,
            record: Some(self.record.clone()),
            detail: "One branch deleted a record independently modified on the other".into(),
        })
    }
}
