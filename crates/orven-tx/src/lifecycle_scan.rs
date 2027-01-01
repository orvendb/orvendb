use crate::{
    DocumentScanBatch, DocumentScanCursor, DocumentScanLimits, DocumentSnapshot, LifecycleReadTime,
    Transaction, TransactionError,
};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn scan_effective_documents(
        &self,
        collection: &CollectionId,
        time: &LifecycleReadTime,
        cursor: Option<&DocumentScanCursor>,
        limits: DocumentScanLimits,
        values: orven_document::ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<DocumentScanBatch, TransactionError> {
        self.check_lifecycle_time(time)?;
        let mut batch = self.scan_documents(collection, cursor, limits, values, cancel)?;
        let mut records = Vec::new();
        records.try_reserve_exact(batch.records.len())?;
        for record in batch.records {
            if self
                .lifecycle_status(collection, record.identity().record(), time, cancel)?
                .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
            {
                records.push(record);
            }
        }
        batch.records = records;
        Ok(batch)
    }
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn scan_effective_documents(
        &mut self,
        collection: &CollectionId,
        cursor: Option<&DocumentScanCursor>,
        limits: DocumentScanLimits,
        values: orven_document::ValueLimits,
        cancel: &CancellationToken,
    ) -> Result<DocumentScanBatch, TransactionError> {
        let mut batch = self.scan_documents(collection, cursor, limits, values, cancel)?;
        let mut records = Vec::new();
        records.try_reserve_exact(batch.records.len())?;
        for record in batch.records {
            if self
                .lifecycle_status(collection, record.identity().record(), cancel)?
                .is_some_and(orven_lifecycle::EffectiveValidity::is_active)
            {
                self.guard_effective(collection, record.identity().record())?;
                records.push(record);
            }
        }
        batch.records = records;
        Ok(batch)
    }
}
