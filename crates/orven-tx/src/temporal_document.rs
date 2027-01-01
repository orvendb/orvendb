use crate::{DocumentSnapshot, TransactionError};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::{StoredDocument, ValueLimits};
pub struct HistoricalDocument {
    pub document: StoredDocument,
    pub schema: Option<orven_catalog::CollectionSchema>,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn historical_document(
        &self,
        collection: &CollectionId,
        id: &RecordId,
        cancel: &CancellationToken,
    ) -> Result<Option<HistoricalDocument>, TransactionError> {
        if self.pin.reference().snapshot().is_none() {
            return Err(TransactionError::ScopeMismatch);
        }
        let Some(document) = self.record(collection, id, ValueLimits::default(), cancel)? else {
            return Ok(None);
        };
        let schema = document
            .schema()
            .map(|identity| {
                let schema = self
                    .schema_version(collection, identity.version().get(), cancel)?
                    .ok_or(orven_catalog::CatalogError::Encoding)?;
                if schema.identity() != identity {
                    return Err(orven_catalog::CatalogError::Encoding.into());
                }
                Ok::<_, TransactionError>(schema)
            })
            .transpose()?;
        Ok(Some(HistoricalDocument { document, schema }))
    }
}
