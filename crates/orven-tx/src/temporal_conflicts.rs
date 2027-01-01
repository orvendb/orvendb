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
        (self.kind == ThreeWayKind::Diverged && visible(&self.source) != visible(&self.destination))
            .then(|| MergeConflict {
                kind: MergeConflictKind::UpdateDelete,
                record: Some(self.record.clone()),
                detail: "One branch deleted a record independently modified on the other".into(),
            })
    }
}

impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub(crate) fn proposed_unique_conflicts(
        &self,
        collection: &CollectionId,
        changes: &[ThreeWayChange],
        cancel: &CancellationToken,
    ) -> Result<Vec<MergeConflict>, TransactionError> {
        if orven_catalog::CatalogView::new(self.reader, self.root())
            .collection(orven_catalog::CollectionSelector::Id(collection), cancel)?
            .is_none_or(|m| m.is_retired())
        {
            return Ok(Vec::new());
        }
        let schema = self.active_schema(collection, cancel)?;
        let definitions = self.indexes().definitions(collection, cancel)?;
        let mut claims = std::collections::BTreeMap::<(String, Vec<u8>), RecordId>::new();
        let mut conflicts = Vec::new();
        for change in changes
            .iter()
            .filter(|c| matches!(c.kind, ThreeWayKind::SourceOnly | ThreeWayKind::Diverged))
        {
            cancel.check()?;
            let Some(doc) = &change.source else {
                continue;
            };
            let Some(body) = doc.body() else {
                continue;
            };
            let value = if let Some(schema) = &schema {
                match schema
                    .definition()
                    .prepare(body.value().clone(), orven_document::ValueLimits::default())
                {
                    Ok(value) => value,
                    Err(error) if error.kind() == orven_core::ErrorKind::InvalidInput => {
                        conflicts.push(MergeConflict {
                            kind: MergeConflictKind::Schema,
                            record: Some(change.record.clone()),
                            detail: "Current schema rejects the proposed body".into(),
                        });
                        continue;
                    }
                    Err(error) => return Err(error.into()),
                }
            } else {
                body.value().clone()
            };
            let document = StoredDocument::new(
                doc.identity().clone(),
                doc.revision(),
                schema.as_ref().map(|s| s.identity()),
                orven_document::DocumentBody::new(value, orven_document::ValueLimits::default())?,
            );
            conflicts.extend(self.unique_key_conflicts(collection, &document, cancel)?);
            for definition in definitions.iter().filter(|d| d.unique()) {
                let Some(key) = definition.values_key(&document)? else {
                    continue;
                };
                if let Some(other) =
                    claims.insert((definition.name().into(), key), change.record.clone())
                {
                    for record in [&other, &change.record] {
                        conflicts.push(MergeConflict {
                            kind: MergeConflictKind::UniqueKey,
                            record: Some(record.clone()),
                            detail: definition.name().into(),
                        });
                    }
                }
            }
            if conflicts.len() > 2048 {
                return Err(TransactionError::Limit);
            }
        }
        Ok(conflicts)
    }
}
