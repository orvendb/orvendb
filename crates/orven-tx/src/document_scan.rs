use crate::TransactionError;
use orven_catalog::{CatalogError, CatalogRoots, RootKey};
use orven_core::{cancellation::CancellationToken, identifier::RecordId, page::PageReader};
use orven_storage::tree::{KeyRange, TraversalLimits, TreeReader, TreeRoot};
use std::ops::Bound;

#[derive(Clone, Copy, Debug)]
pub struct DocumentScanLimits {
    pub maximum_records: usize,
    pub maximum_bytes: usize,
    pub maximum_scan_pages: u64,
}
impl Default for DocumentScanLimits {
    fn default() -> Self {
        Self {
            maximum_records: 128,
            maximum_bytes: 16_777_216,
            maximum_scan_pages: 65536,
        }
    }
}
impl DocumentScanLimits {
    pub fn validate(self) -> Result<(), TransactionError> {
        if self.maximum_records == 0
            || self.maximum_records > 256
            || self.maximum_bytes < 1024
            || self.maximum_bytes > 67_108_864
            || self.maximum_scan_pages == 0
            || self.maximum_scan_pages > 65536
        {
            return Err(TransactionError::Limit);
        }
        Ok(())
    }
}
pub(crate) struct DocumentKeys {
    pub keys: Vec<RecordId>,
    pub more: bool,
}
pub(crate) fn document_keys<R: PageReader + ?Sized>(
    reader: &TreeReader<'_, R>,
    root: &TreeRoot,
    collection: &RootKey,
    after: Option<&RecordId>,
    limits: DocumentScanLimits,
    cancel: &CancellationToken,
) -> Result<DocumentKeys, TransactionError> {
    limits.validate()?;
    let data =
        CatalogRoots::lookup(reader, root, collection, cancel)?.ok_or(CatalogError::Missing)?;
    let lower = after.map_or(Bound::Unbounded, |id| {
        Bound::Excluded(id.as_str().as_bytes())
    });
    let range = reader.range_bounded(
        &data,
        KeyRange::new(lower, Bound::Unbounded)?,
        TraversalLimits::new(limits.maximum_scan_pages)?,
        cancel.clone(),
    )?;
    let mut keys = Vec::new();
    keys.try_reserve_exact(limits.maximum_records)?;
    for entry in range {
        let entry = entry?;
        if keys.len() == limits.maximum_records {
            return Ok(DocumentKeys { keys, more: true });
        }
        let text = std::str::from_utf8(&entry.key).map_err(|_| CatalogError::Encoding)?;
        keys.push(text.parse().map_err(|_| CatalogError::Encoding)?);
    }
    Ok(DocumentKeys { keys, more: false })
}
