use crate::{DocumentSnapshot, TransactionError};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::StoredDocument;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThreeWayKind {
    Unchanged,
    SourceOnly,
    DestinationOnly,
    Identical,
    Diverged,
}
#[derive(Clone)]
pub struct ThreeWayChange {
    pub collection: CollectionId,
    pub record: RecordId,
    pub kind: ThreeWayKind,
    pub base: Option<StoredDocument>,
    pub source: Option<StoredDocument>,
    pub destination: Option<StoredDocument>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn three_way_change(
        &self,
        source: &Self,
        destination: &Self,
        collection: &CollectionId,
        record: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<ThreeWayChange, TransactionError> {
        self.comparison_scope(source)?;
        self.comparison_scope(destination)?;
        let base = self.comparison_record(collection, record, cancel)?;
        let source = source.comparison_record(collection, record, cancel)?;
        let destination = destination.comparison_record(collection, record, cancel)?;
        let kind = if base == source && base == destination {
            ThreeWayKind::Unchanged
        } else if source == destination {
            ThreeWayKind::Identical
        } else if base == source {
            ThreeWayKind::DestinationOnly
        } else if base == destination {
            ThreeWayKind::SourceOnly
        } else {
            ThreeWayKind::Diverged
        };
        Ok(ThreeWayChange {
            collection: collection.clone(),
            record: record.clone(),
            kind,
            base,
            source,
            destination,
        })
    }
}
