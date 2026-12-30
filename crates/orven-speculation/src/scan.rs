use std::iter::FusedIterator;

use orven_catalog::{CatalogRoots, RootKey, RootKind};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{
    LeafValue, OverflowReadLimits, RangeIter, RangeMemoryLimits, TraversalLimits, TreeReader,
    TreeRoot,
};

use crate::{ReferenceError, ScanRow, WorkDescriptor, row::MAX_ROW_BYTES};

#[derive(Clone, Copy, Debug)]
pub struct ScanLimits {
    pub maximum_rows: u64,
    pub maximum_bytes: u64,
    pub maximum_page_reads: u64,
    pub maximum_working_bytes: usize,
}
impl Default for ScanLimits {
    fn default() -> Self {
        Self {
            maximum_rows: 1_048_576,
            maximum_bytes: 67_108_864,
            maximum_page_reads: 65_536,
            maximum_working_bytes: 4_194_304,
        }
    }
}
impl ScanLimits {
    pub(crate) fn validate(self) -> Result<(), ReferenceError> {
        if self.maximum_rows == 0
            || self.maximum_rows > 1_048_576
            || self.maximum_bytes == 0
            || self.maximum_bytes > 1_099_511_627_776
            || self.maximum_page_reads == 0
            || self.maximum_page_reads > 1_048_576
            || self.maximum_working_bytes == 0
            || self.maximum_working_bytes > 1_073_741_824
        {
            return Err(ReferenceError::Limit);
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ScanProgress {
    pub rows: u64,
    pub encoded_bytes: u64,
    pub page_reads: u64,
}

pub struct TypedScan<'reader, 'source, R: PageReader + ?Sized> {
    reader: &'reader TreeReader<'source, R>,
    range: RangeIter<'reader, 'source, R>,
    limits: ScanLimits,
    cancellation: CancellationToken,
    progress: ScanProgress,
    overflow_reads: u64,
    done: bool,
}
impl<'reader, 'source, R: PageReader + ?Sized> TypedScan<'reader, 'source, R> {
    pub fn new(
        reader: &'reader TreeReader<'source, R>,
        root: &TreeRoot,
        limits: ScanLimits,
        cancellation: CancellationToken,
    ) -> Result<Self, ReferenceError> {
        limits.validate()?;
        let range = reader
            .range(
                root,
                TraversalLimits::new(limits.maximum_page_reads)?,
                cancellation.clone(),
            )?
            .with_memory_limit(RangeMemoryLimits::new(limits.maximum_working_bytes)?)?;
        Ok(Self {
            reader,
            range,
            limits,
            cancellation,
            progress: ScanProgress::default(),
            overflow_reads: 0,
            done: false,
        })
    }
    pub fn for_work(
        reader: &'reader TreeReader<'source, R>,
        descriptor: &WorkDescriptor,
        collection: &RootKey,
        limits: ScanLimits,
    ) -> Result<Self, ReferenceError> {
        limits.validate()?;
        if limits.maximum_working_bytes
            < (descriptor.root().page_size().bytes() as usize) * 4 + 8192
        {
            return Err(ReferenceError::Limit);
        }
        if collection.kind() != RootKind::Collection {
            return Err(ReferenceError::Scope);
        }
        let root = CatalogRoots::lookup(
            reader,
            descriptor.root(),
            collection,
            descriptor.cancellation(),
        )?
        .ok_or(ReferenceError::Scope)?;
        Self::new(reader, &root, limits, descriptor.cancellation().clone())
    }
    pub fn progress(&self) -> ScanProgress {
        let mut progress = self.progress;
        progress.page_reads = self.range.page_reads() + self.overflow_reads;
        progress
    }
    pub fn root(&self) -> &TreeRoot {
        self.range.root()
    }
    fn advance(&mut self) -> Result<Option<ScanRow>, ReferenceError> {
        self.cancellation.check()?;
        let Some(entry) = self.range.next() else {
            return Ok(None);
        };
        let entry = entry?;
        if self.progress.rows >= self.limits.maximum_rows {
            return Err(ReferenceError::Limit);
        }
        let (length, extra) = match entry.value.as_value() {
            LeafValue::Inline(bytes) => (bytes.len() as u64, 0),
            LeafValue::Overflow(value) => (value.byte_length(), u64::from(value.page_count())),
        };
        if length > MAX_ROW_BYTES as u64
            || self
                .range
                .page_reads()
                .saturating_add(self.overflow_reads)
                .saturating_add(extra)
                > self.limits.maximum_page_reads
        {
            return Err(ReferenceError::Limit);
        }
        let total = self
            .progress
            .encoded_bytes
            .checked_add(length)
            .and_then(|bytes| bytes.checked_add(entry.key.len() as u64))
            .filter(|bytes| *bytes <= self.limits.maximum_bytes)
            .ok_or(ReferenceError::Limit)?;
        if length
            .saturating_mul(2)
            .saturating_add(32768)
            .saturating_add(self.range.memory_usage().resident_bytes as u64)
            > self.limits.maximum_working_bytes as u64
        {
            return Err(ReferenceError::Limit);
        }
        let row = match entry.value.as_value() {
            LeafValue::Inline(bytes) => ScanRow::decode(&entry.key, bytes)?,
            LeafValue::Overflow(value) => {
                let bytes = self.reader.read_overflow(
                    value,
                    OverflowReadLimits::new(MAX_ROW_BYTES as u64, value.page_count())?,
                    &self.cancellation,
                )?;
                self.overflow_reads += extra;
                ScanRow::decode(&entry.key, &bytes)?
            }
        };
        self.progress.rows += 1;
        self.progress.encoded_bytes = total;
        Ok(Some(row))
    }
}
impl<R: PageReader + ?Sized> Iterator for TypedScan<'_, '_, R> {
    type Item = Result<ScanRow, ReferenceError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.advance() {
            Ok(Some(row)) => Some(Ok(row)),
            Ok(None) => {
                self.done = true;
                None
            }
            Err(error) => {
                self.done = true;
                Some(Err(error))
            }
        }
    }
}
impl<R: PageReader + ?Sized> FusedIterator for TypedScan<'_, '_, R> {}
