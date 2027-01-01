use crate::{Transaction, TransactionError};
use orven_core::{CollectionId, RecordId, cancellation::CancellationToken, page::PageReader};
use orven_document::{StoredDocument, ValueLimits};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn validate_temporal_unique(
        &mut self,
        collection: &CollectionId,
        document: &StoredDocument,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let metadata = self.document_metadata(collection, cancel)?;
        for definition in self.indexes(collection, cancel)? {
            cancel.check()?;
            if !definition.unique() {
                continue;
            }
            let Some(key) = definition.values_key(document)? else {
                continue;
            };
            if let Some(owner) = self.read_bytes(&definition.root_key()?, &key, 256, cancel)? {
                let owner: RecordId = std::str::from_utf8(&owner)
                    .map_err(|_| orven_index::IndexError::Encoding)?
                    .parse()
                    .map_err(|_| orven_index::IndexError::Encoding)?;
                if &owner != document.identity().record() {
                    let current = self
                        .read_stored_document(&metadata, &owner, ValueLimits::default(), cancel)?
                        .ok_or(orven_index::IndexError::Mismatch)?;
                    if definition.values_key(&current)?.as_ref() == Some(&key) {
                        return Err(orven_index::IndexError::Unique.into());
                    }
                }
            }
            for entry in self.writes.iter().filter(|e| {
                e.root_key().kind() == orven_catalog::RootKind::Collection
                    && e.root_key().name() == collection.as_str()
                    && e.key() != document.identity().record().as_str().as_bytes()
            }) {
                cancel.check()?;
                if let Some(bytes) = entry.after() {
                    let other = StoredDocument::decode(bytes, ValueLimits::default())?;
                    if definition.values_key(&other)?.as_ref() == Some(&key) {
                        return Err(orven_index::IndexError::Unique.into());
                    }
                }
            }
        }
        Ok(())
    }
}
