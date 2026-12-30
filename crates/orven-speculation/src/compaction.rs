use std::collections::BTreeMap;

use orven_catalog::RootKey;
use orven_core::cancellation::CancellationToken;
use orven_storage::tree::LeafValue;
use orven_tx::CommitSequence;

use crate::{ChangeCoverage, ChangeWindow, CoverageStatus, DirectReason, ReferenceError, ScanRow};

#[derive(Clone, Copy, Debug)]
pub struct CompactionLimits {
    pub maximum_records: usize,
    pub maximum_bytes: usize,
}
impl Default for CompactionLimits {
    fn default() -> Self {
        Self {
            maximum_records: 65_536,
            maximum_bytes: 67_108_864,
        }
    }
}
pub struct RecordChange {
    key: Vec<u8>,
    before: Option<ScanRow>,
    after: Option<ScanRow>,
    first: CommitSequence,
    last: CommitSequence,
}
impl RecordChange {
    pub fn key(&self) -> &[u8] {
        &self.key
    }
    pub fn before(&self) -> Option<&ScanRow> {
        self.before.as_ref()
    }
    pub fn after(&self) -> Option<&ScanRow> {
        self.after.as_ref()
    }
    pub fn first_sequence(&self) -> CommitSequence {
        self.first
    }
    pub fn last_sequence(&self) -> CommitSequence {
        self.last
    }
    fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.key.capacity()
            + self.before.as_ref().map_or(0, ScanRow::memory_bytes)
            + self.after.as_ref().map_or(0, ScanRow::memory_bytes)
    }
}
pub struct CompactedChanges {
    window: ChangeWindow,
    collection: RootKey,
    records: Vec<RecordChange>,
    memory_bytes: usize,
}
impl CompactedChanges {
    pub fn window(&self) -> &ChangeWindow {
        &self.window
    }
    pub fn collection(&self) -> &RootKey {
        &self.collection
    }
    pub fn records(&self) -> &[RecordChange] {
        &self.records
    }
    pub fn memory_bytes(&self) -> usize {
        self.memory_bytes
    }
}
pub enum CompactionOutcome {
    Ready(Box<CompactedChanges>),
    DirectRequired(DirectReason),
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CompactionProgress {
    pub entries_inspected: u64,
    pub decoded_versions: u64,
}
impl ChangeCoverage<'_> {
    pub fn compact(
        &self,
        limits: CompactionLimits,
        cancel: &CancellationToken,
    ) -> Result<CompactionOutcome, ReferenceError> {
        self.compact_counted(limits, cancel, &mut CompactionProgress::default())
    }
    pub fn compact_counted(
        &self,
        limits: CompactionLimits,
        cancel: &CancellationToken,
        progress: &mut CompactionProgress,
    ) -> Result<CompactionOutcome, ReferenceError> {
        *progress = CompactionProgress::default();
        if limits.maximum_records == 0
            || limits.maximum_records > 65_536
            || limits.maximum_bytes == 0
            || limits.maximum_bytes > 1_073_741_824
        {
            return Err(ReferenceError::Limit);
        }
        cancel.check()?;
        if let CoverageStatus::DirectRequired(reason) = self.status() {
            return Ok(CompactionOutcome::DirectRequired(reason));
        }
        let mut records = BTreeMap::<Vec<u8>, RecordChange>::new();
        let mut memory = 0usize;
        for batch in self.batches() {
            for entry in batch.entries() {
                cancel.check()?;
                progress.entries_inspected = progress.entries_inspected.saturating_add(1);
                if entry.root_key() != self.collection() {
                    continue;
                }
                let before = match entry.before() {
                    None => None,
                    Some(LeafValue::Inline(bytes)) => Some(bytes),
                    Some(LeafValue::Overflow(_)) => {
                        return Ok(CompactionOutcome::DirectRequired(
                            DirectReason::UnmaterializedBefore,
                        ));
                    }
                };
                let transient = before
                    .map_or(0, <[u8]>::len)
                    .saturating_add(entry.after().map_or(0, <[u8]>::len))
                    .saturating_mul(2)
                    .saturating_add(32768);
                if memory.saturating_add(transient) > limits.maximum_bytes {
                    return Err(ReferenceError::Limit);
                }
                let decoded = (|| -> Result<_, ReferenceError> {
                    Ok((
                        before
                            .map(|bytes| ScanRow::decode(entry.key(), bytes))
                            .transpose()?,
                        entry
                            .after()
                            .map(|bytes| ScanRow::decode(entry.key(), bytes))
                            .transpose()?,
                    ))
                })();
                let (before, after) = match decoded {
                    Ok(rows) => rows,
                    Err(ReferenceError::Encoding | ReferenceError::Unsupported) => {
                        return Ok(CompactionOutcome::DirectRequired(
                            DirectReason::UnusableRows,
                        ));
                    }
                    Err(error) => return Err(error),
                };
                progress.decoded_versions = progress
                    .decoded_versions
                    .saturating_add(u64::from(before.is_some()) + u64::from(after.is_some()));
                if let Some(existing) = records.get_mut(entry.key()) {
                    if existing.after != before {
                        return Err(ReferenceError::ChangeChain);
                    }
                    let previous = existing.memory_bytes();
                    existing.after = after;
                    existing.last = batch.commit_sequence();
                    memory = memory
                        .checked_sub(previous)
                        .and_then(|bytes| bytes.checked_add(existing.memory_bytes()))
                        .filter(|bytes| *bytes <= limits.maximum_bytes)
                        .ok_or(ReferenceError::Limit)?;
                } else {
                    if records.len() >= limits.maximum_records {
                        return Err(ReferenceError::Limit);
                    }
                    let mut key = Vec::new();
                    key.try_reserve_exact(entry.key().len())?;
                    key.extend_from_slice(entry.key());
                    let row = RecordChange {
                        key: key.clone(),
                        before,
                        after,
                        first: batch.commit_sequence(),
                        last: batch.commit_sequence(),
                    };
                    memory = memory
                        .checked_add(row.memory_bytes() + key.capacity() + 128)
                        .filter(|bytes| *bytes <= limits.maximum_bytes)
                        .ok_or(ReferenceError::Limit)?;
                    records.insert(key, row);
                }
            }
        }
        let output_bytes = records
            .len()
            .checked_mul(size_of::<RecordChange>())
            .ok_or(ReferenceError::Limit)?;
        if memory.saturating_add(output_bytes) > limits.maximum_bytes {
            return Err(ReferenceError::Limit);
        }
        let mut output = Vec::new();
        output.try_reserve_exact(records.len())?;
        for (_, row) in records {
            cancel.check()?;
            if row.before != row.after {
                output.push(row);
            }
        }
        let memory_bytes = output.capacity() * size_of::<RecordChange>()
            + output.iter().map(RecordChange::memory_bytes).sum::<usize>();
        Ok(CompactionOutcome::Ready(Box::new(CompactedChanges {
            window: self.window().clone(),
            collection: self.collection().clone(),
            records: output,
            memory_bytes,
        })))
    }
}
