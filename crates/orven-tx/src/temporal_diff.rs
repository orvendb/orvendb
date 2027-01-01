use crate::{DocumentSnapshot, TransactionError};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::{StoredDocument, ValueLimits};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordDifferenceKind {
    Added,
    Deleted,
    Updated,
}
#[derive(Clone)]
pub struct RecordDifference {
    pub kind: RecordDifferenceKind,
    pub collection: CollectionId,
    pub record: RecordId,
    pub before_branch: orven_branch::BranchIdentity,
    pub after_branch: orven_branch::BranchIdentity,
    pub before: Option<StoredDocument>,
    pub after: Option<StoredDocument>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub(crate) fn comparison_scope(&self, other: &Self) -> Result<(), TransactionError> {
        if !self.pin.same_authority(other.pin)
            || self.root().store_id() != other.root().store_id()
            || self.root().database() != other.root().database()
            || self.root().page_size() != other.root().page_size()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        Ok(())
    }
    pub(crate) fn comparison_record(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<StoredDocument>, TransactionError> {
        if orven_catalog::CatalogView::new(self.reader, self.root())
            .collection(orven_catalog::CollectionSelector::Id(collection), cancel)?
            .is_none_or(|c| c.is_retired())
        {
            return Ok(None);
        }
        self.record(collection, id, ValueLimits::default(), cancel)
    }
    pub fn record_difference(
        &self,
        other: &Self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<RecordDifference>, TransactionError> {
        self.comparison_scope(other)?;
        let before = self.comparison_record(collection, id, cancel)?;
        let after = other.comparison_record(collection, id, cancel)?;
        let kind = match (
            before.as_ref().is_some_and(|d| !d.is_deleted()),
            after.as_ref().is_some_and(|d| !d.is_deleted()),
        ) {
            (false, true) => RecordDifferenceKind::Added,
            (true, false) => RecordDifferenceKind::Deleted,
            (true, true) if before != after => RecordDifferenceKind::Updated,
            _ => return Ok(None),
        };
        Ok(Some(RecordDifference {
            kind,
            collection: collection.clone(),
            record: id.clone(),
            before_branch: self.branch().clone(),
            after_branch: other.branch().clone(),
            before,
            after,
        }))
    }
    pub fn added_record_difference(
        &self,
        other: &Self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<RecordDifference>, TransactionError> {
        Ok(self
            .record_difference(other, collection, id, cancel)?
            .filter(|d| d.kind == RecordDifferenceKind::Added))
    }
    pub fn deleted_record_difference(
        &self,
        other: &Self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<RecordDifference>, TransactionError> {
        Ok(self
            .record_difference(other, collection, id, cancel)?
            .filter(|d| d.kind == RecordDifferenceKind::Deleted))
    }
}
