use crate::{DocumentSnapshot, TransactionError};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_index::{IndexBounds, IndexDefinition, IndexError, IndexSnapshot};
use orven_storage::tree::{LookupValue, TraversalLimits};

#[derive(Clone, Copy, Debug)]
pub struct IndexVerification {
    pub examined_documents: u64,
    pub visible_documents: u64,
    pub expected_entries: u64,
    pub examined_entries: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct IndexCardinality {
    pub examined_entries: u64,
    pub distinct_values: u64,
    pub complete: bool,
}
#[derive(Clone, Copy, Debug)]
pub struct IndexStorage {
    pub physical_bytes: u64,
    pub shared_bytes: u64,
    pub selected_only_bytes: u64,
    pub reference_only_bytes: u64,
}
impl<R: PageReader + ?Sized> DocumentSnapshot<'_, '_, R> {
    pub fn indexes(&self) -> IndexSnapshot<'_, '_, R> {
        IndexSnapshot::new(self.reader, self.root())
    }
    pub fn verify_index(
        &self,
        definition: &IndexDefinition,
        maximum_records: u64,
        cancel: &CancellationToken,
    ) -> Result<IndexVerification, TransactionError> {
        if maximum_records == 0 || maximum_records > 1_000_000 {
            return Err(TransactionError::Limit);
        }
        let collection = definition.collection()?;
        let root = self.indexes().checked_root(definition, cancel)?;
        self.reader
            .validate_tree(&root, TraversalLimits::new(65536)?, cancel)?;
        let key = orven_index::PrimaryIndex::new(collection.clone()).root_key()?;
        let mut after = None;
        let mut report = IndexVerification {
            examined_documents: 0,
            visible_documents: 0,
            expected_entries: 0,
            examined_entries: 0,
        };
        loop {
            let keys = crate::document_scan::document_keys(
                self.reader,
                self.root(),
                &key,
                after.as_ref(),
                crate::DocumentScanLimits::default(),
                cancel,
            )?;
            for id in &keys.keys {
                cancel.check()?;
                if report.examined_documents >= maximum_records {
                    return Err(TransactionError::Limit);
                }
                let document = self
                    .record(
                        &collection,
                        id,
                        crate::index_maintenance::index_value_limits(),
                        cancel,
                    )?
                    .ok_or(IndexError::Mismatch)?;
                report.examined_documents += 1;
                report.visible_documents += u64::from(!document.is_deleted());
                if let Some(values) = definition.values_key(&document)? {
                    let key = definition.entry_key(&values, id)?;
                    match self.reader.lookup_root(&root, &key, cancel)? {
                        Some(LookupValue::Inline(bytes))
                            if bytes.as_ref() == id.as_str().as_bytes() => {}
                        _ => return Err(IndexError::Mismatch.into()),
                    }
                    report.expected_entries += 1;
                }
            }
            after = keys.keys.last().cloned();
            if !keys.more {
                break;
            }
        }
        let mut cursor = None;
        loop {
            let page = self.indexes().scan(
                definition,
                &IndexBounds::all(),
                256,
                cursor.as_ref(),
                cancel,
            )?;
            for entry in page.entries {
                cancel.check()?;
                if report.examined_entries >= maximum_records {
                    return Err(TransactionError::Limit);
                }
                let document = self
                    .document(
                        &collection,
                        &entry.record,
                        crate::index_maintenance::index_value_limits(),
                        cancel,
                    )?
                    .ok_or(IndexError::Mismatch)?;
                let values = definition
                    .values_key(&document)?
                    .ok_or(IndexError::Mismatch)?;
                if definition.entry_key(&values, &entry.record)? != entry.key {
                    return Err(IndexError::Mismatch.into());
                }
                report.examined_entries += 1;
            }
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        if report.expected_entries != report.examined_entries {
            return Err(IndexError::Mismatch.into());
        }
        Ok(report)
    }
    pub fn index_cardinality(
        &self,
        definition: &IndexDefinition,
        maximum_entries: u64,
        cancel: &CancellationToken,
    ) -> Result<IndexCardinality, TransactionError> {
        if maximum_entries == 0 || maximum_entries > 1_000_000 {
            return Err(TransactionError::Limit);
        }
        let mut report = IndexCardinality {
            examined_entries: 0,
            distinct_values: 0,
            complete: false,
        };
        let mut cursor = None;
        let mut previous = None;
        loop {
            let count = (maximum_entries - report.examined_entries).min(256) as usize;
            let page = self.indexes().scan(
                definition,
                &IndexBounds::all(),
                count,
                cursor.as_ref(),
                cancel,
            )?;
            for entry in page.entries {
                let values = if definition.unique() {
                    entry.key
                } else {
                    let length = entry
                        .key
                        .len()
                        .checked_sub(entry.record.as_str().len())
                        .ok_or(IndexError::Encoding)?;
                    if entry.key.get(length..) != Some(entry.record.as_str().as_bytes()) {
                        return Err(IndexError::Encoding.into());
                    }
                    entry
                        .key
                        .get(..length)
                        .ok_or(IndexError::Encoding)?
                        .to_vec()
                };
                if previous.as_ref() != Some(&values) {
                    report.distinct_values += 1;
                }
                previous = Some(values);
                report.examined_entries += 1;
            }
            cursor = page.next;
            if cursor.is_none() {
                report.complete = true;
                break;
            }
            if report.examined_entries >= maximum_entries {
                break;
            }
        }
        Ok(report)
    }
    pub fn index_storage(
        &self,
        definition: &IndexDefinition,
        reference: Option<&DocumentSnapshot<'_, '_, R>>,
        cancel: &CancellationToken,
    ) -> Result<IndexStorage, TransactionError> {
        let root = self.indexes().checked_root(definition, cancel)?;
        let limits = TraversalLimits::new(65536)?;
        let physical_bytes = self
            .reader
            .tree_statistics(&root, limits, cancel)?
            .physical_bytes();
        let mut report = IndexStorage {
            physical_bytes,
            shared_bytes: 0,
            selected_only_bytes: physical_bytes,
            reference_only_bytes: 0,
        };
        if let Some(reference) = reference {
            if reference.root().store_id() != self.root().store_id()
                || reference.root().database() != self.root().database()
            {
                return Err(TransactionError::ScopeMismatch);
            }
            if let Some(other) = reference.indexes().definition(
                &definition.collection()?,
                definition.name(),
                cancel,
            )? {
                let other = reference.indexes().checked_root(&other, cancel)?;
                let sharing = self.reader.inspect_shared(&root, &other, limits, cancel)?;
                let bytes = root.page_size().bytes();
                report.shared_bytes =
                    (sharing.shared_tree_pages + sharing.shared_overflow_pages) * bytes;
                report.selected_only_bytes = sharing.left_only_pages() * bytes;
                report.reference_only_bytes = sharing.right_only_pages() * bytes;
            }
        }
        Ok(report)
    }
}
