use std::{
    io::{Read, Seek, SeekFrom, Write},
    num::NonZeroU64,
};

use orven_branch::BranchIdentity;
use orven_core::identifier::TransactionId;
use orven_storage::JournalFile;

use super::{
    JournalBody, JournalError, JournalHeader, JournalRecord,
    record::{FRAME_HEADER_BYTES, frame_length},
};

pub trait JournalIo: Read + Write + Seek + Send {
    fn truncate_tail(&mut self, _length: u64) -> Result<(), JournalError> {
        Err(JournalError::Version)
    }
    fn journal_id(&self) -> Option<orven_storage::JournalId> {
        None
    }
    fn check_context(&self, context: &orven_storage::tree::TreeRoot) -> Result<(), JournalError>;
    fn verify(&mut self) -> Result<(), JournalError>;
    fn sync(&mut self) -> Result<(), JournalError>;
}
impl JournalIo for JournalFile<'_> {
    fn truncate_tail(&mut self, length: u64) -> Result<(), JournalError> {
        JournalFile::truncate_tail(self, length).map_err(|error| JournalError::Source(error.into()))
    }
    fn journal_id(&self) -> Option<orven_storage::JournalId> {
        Some(self.id())
    }
    fn check_context(&self, context: &orven_storage::tree::TreeRoot) -> Result<(), JournalError> {
        if self.store_id() != context.store_id()
            || u64::from(self.page_size_bytes()) != context.page_size().bytes()
        {
            return Err(JournalError::Scope);
        }
        Ok(())
    }
    fn verify(&mut self) -> Result<(), JournalError> {
        JournalFile::verify(self).map_err(|error| JournalError::Source(error.into()))
    }
    fn sync(&mut self) -> Result<(), JournalError> {
        self.sync_all()
            .map_err(|error| JournalError::Source(error.into()))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct JournalLimits {
    pub(crate) bytes: u64,
    pub(crate) records: u64,
}
impl JournalLimits {
    pub fn new(maximum_bytes: u64, maximum_records: u64) -> Result<Self, JournalError> {
        if !(4096..=1_073_741_824).contains(&maximum_bytes)
            || !(1..=1_048_576).contains(&maximum_records)
        {
            return Err(JournalError::Limit);
        }
        Ok(Self {
            bytes: maximum_bytes,
            records: maximum_records,
        })
    }
}
impl Default for JournalLimits {
    fn default() -> Self {
        Self {
            bytes: 67_108_864,
            records: 65536,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JournalPosition {
    pub sequence: NonZeroU64,
    pub offset: u64,
    pub end: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct IgnoredJournalTail {
    pub offset: u64,
    pub bytes: u64,
}

pub struct Journal<I: JournalIo> {
    pub(crate) metrics: crate::DurabilityMetrics,
    pub(crate) syncs: u64,
    pub(crate) io: I,
    pub(crate) header: JournalHeader,
    pub(crate) header_end: u64,
    pub(crate) offset: u64,
    pub(crate) records: u64,
    pub(crate) durable: u64,
    pub(crate) poisoned: bool,
    pub(crate) limits: JournalLimits,
}

impl<I: JournalIo> Journal<I> {
    pub fn metrics(&self) -> crate::DurabilityMetrics {
        self.metrics.clone()
    }
    pub fn recover_monitored(
        io: I,
        expected: &JournalHeader,
        limits: JournalLimits,
        metrics: &crate::DurabilityMetrics,
    ) -> Result<(Self, IgnoredJournalTail), JournalError> {
        let result = Self::recover(io, expected, limits);
        metrics.recovery_open(result.is_err());
        result.map(|(mut journal, tail)| {
            journal.metrics = metrics.clone();
            (journal, tail)
        })
    }
    pub(crate) fn sync_commit(&mut self) -> Result<u64, JournalError> {
        let start = std::time::Instant::now();
        let result = self.sync();
        self.metrics.commit_flush(start, result.is_err());
        result
    }
    pub fn create(
        mut io: I,
        header: JournalHeader,
        limits: JournalLimits,
    ) -> Result<Self, JournalError> {
        io.check_context(header.base_catalog())?;
        io.verify()?;
        if io.seek(SeekFrom::End(0))? != 0 {
            return Err(JournalError::Corruption);
        }
        let bytes = header.encode()?;
        io.write_all(&bytes)?;
        io.sync()?;
        io.verify()?;
        let offset = bytes.len() as u64;
        Ok(Self {
            metrics: crate::DurabilityMetrics::default(),
            syncs: 1,
            io,
            header,
            header_end: offset,
            offset,
            records: 0,
            durable: offset,
            poisoned: false,
            limits,
        })
    }
    pub fn open(
        io: I,
        expected: &JournalHeader,
        limits: JournalLimits,
    ) -> Result<Self, JournalError> {
        Ok(Self::open_internal(io, expected, limits, false)?.0)
    }
    pub fn recover(
        io: I,
        expected: &JournalHeader,
        limits: JournalLimits,
    ) -> Result<(Self, IgnoredJournalTail), JournalError> {
        Self::open_internal(io, expected, limits, true)
    }
    fn open_internal(
        mut io: I,
        expected: &JournalHeader,
        limits: JournalLimits,
        allow_tail: bool,
    ) -> Result<(Self, IgnoredJournalTail), JournalError> {
        io.check_context(expected.base_catalog())?;
        io.verify()?;
        let end = io.seek(SeekFrom::End(0))?;
        if end > limits.bytes {
            return Err(JournalError::Limit);
        }
        let bytes = read_frame(&mut io, 0, end)?;
        let (header, used) = JournalHeader::decode(&bytes)?;
        if &header != expected {
            return Err(JournalError::Scope);
        }
        let mut journal = Self {
            metrics: crate::DurabilityMetrics::default(),
            syncs: 1,
            io,
            header,
            header_end: used as u64,
            offset: end,
            records: 0,
            durable: 0,
            poisoned: false,
            limits,
        };
        let mut offset = journal.header_end;
        while offset < end {
            if journal.records >= limits.records {
                return Err(JournalError::Limit);
            }
            let (record, next) = match journal.read_at(offset) {
                Ok(record) => record,
                Err(JournalError::Incomplete) if allow_tail => {
                    check_tail_prefix(&mut journal.io, offset, end)?;
                    journal.offset = offset;
                    break;
                }
                Err(error) => return Err(error),
            };
            if record.sequence.get() != journal.records + 1 {
                return Err(JournalError::Sequence);
            }
            journal.check_branch(&record.branch)?;
            journal.records += 1;
            offset = next;
        }
        journal.history()?;
        let tail = IgnoredJournalTail {
            offset: journal.offset,
            bytes: end - journal.offset,
        };
        if tail.bytes != 0 {
            journal.io.truncate_tail(tail.offset)?;
        }
        journal.io.sync()?;
        journal.durable = journal.offset;
        Ok((journal, tail))
    }
    pub fn header(&self) -> &JournalHeader {
        &self.header
    }
    pub fn last_commit_sequence(&mut self) -> Result<Option<crate::CommitSequence>, JournalError> {
        let sequence = self.history()?.last_commit;
        if sequence == 0 {
            Ok(None)
        } else {
            Ok(Some(crate::CommitSequence::try_from(sequence)?))
        }
    }
    pub fn offset(&self) -> u64 {
        self.offset
    }
    pub fn durable_offset(&self) -> u64 {
        self.durable
    }
    pub fn sync_count(&self) -> u64 {
        self.syncs
    }
    pub fn record_count(&self) -> u64 {
        self.records
    }
    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    pub(crate) fn check_branch(&self, branch: &BranchIdentity) -> Result<(), JournalError> {
        if branch.store_id() != self.header.base_catalog().store_id()
            || branch.database() != self.header.base_catalog().database()
        {
            return Err(JournalError::Scope);
        }
        Ok(())
    }
    pub fn append(
        &mut self,
        transaction: TransactionId,
        branch: BranchIdentity,
        body: JournalBody,
    ) -> Result<JournalPosition, JournalError> {
        if self.poisoned {
            return Err(JournalError::Poisoned);
        }
        self.check_branch(&branch)?;
        if self.records >= self.limits.records {
            return Err(JournalError::Limit);
        }
        let sequence = NonZeroU64::new(self.records.checked_add(1).ok_or(JournalError::Sequence)?)
            .ok_or(JournalError::Sequence)?;
        let record = JournalRecord {
            sequence,
            transaction,
            branch,
            body,
        };
        let bytes = record.encode()?;
        self.append_encoded(sequence, &bytes)
    }
    pub(crate) fn append_encoded(
        &mut self,
        sequence: NonZeroU64,
        bytes: &[u8],
    ) -> Result<JournalPosition, JournalError> {
        if self.poisoned {
            return Err(JournalError::Poisoned);
        }
        if sequence.get() != self.records + 1 || self.records >= self.limits.records {
            return Err(JournalError::Sequence);
        }
        let end = self
            .offset
            .checked_add(bytes.len() as u64)
            .filter(|end| *end <= self.limits.bytes)
            .ok_or(JournalError::Limit)?;
        let position = JournalPosition {
            sequence,
            offset: self.offset,
            end,
        };
        self.poisoned = true;
        self.io.verify()?;
        if self.io.seek(SeekFrom::End(0))? != self.offset {
            return Err(JournalError::Corruption);
        }
        self.io.write_all(bytes)?;
        self.io.verify()?;
        self.offset = end;
        self.records = sequence.get();
        self.poisoned = false;
        Ok(position)
    }
    pub(crate) fn preflight(
        &self,
        records: &[JournalRecord],
    ) -> Result<Vec<Vec<u8>>, JournalError> {
        if self.poisoned {
            return Err(JournalError::Poisoned);
        }
        if self.records + records.len() as u64 > self.limits.records {
            return Err(JournalError::Limit);
        }
        let mut encoded = Vec::new();
        encoded.try_reserve_exact(records.len())?;
        let mut end = self.offset;
        for (index, record) in records.iter().enumerate() {
            self.check_branch(&record.branch)?;
            if record.sequence.get() != self.records + index as u64 + 1 {
                return Err(JournalError::Sequence);
            }
            let bytes = record.encode()?;
            end = end
                .checked_add(bytes.len() as u64)
                .filter(|end| *end <= self.limits.bytes)
                .ok_or(JournalError::Limit)?;
            encoded.push(bytes);
        }
        Ok(encoded)
    }
    pub fn sync(&mut self) -> Result<u64, JournalError> {
        if self.poisoned {
            return Err(JournalError::Poisoned);
        }
        self.poisoned = true;
        self.io.verify()?;
        self.io.sync()?;
        self.io.verify()?;
        self.durable = self.offset;
        self.syncs = self.syncs.saturating_add(1);
        self.poisoned = false;
        Ok(self.durable)
    }
    pub fn inspect(
        &mut self,
        mut visitor: impl FnMut(&JournalRecord) -> Result<(), JournalError>,
    ) -> Result<(), JournalError> {
        self.inspect_positions(|record, _| visitor(record))
    }
    pub(crate) fn inspect_positions(
        &mut self,
        mut visitor: impl FnMut(&JournalRecord, JournalPosition) -> Result<(), JournalError>,
    ) -> Result<(), JournalError> {
        let mut offset = self.header_end;
        let mut sequence = 0;
        while offset < self.offset {
            let (record, next) = self.read_at(offset)?;
            if record.sequence.get() != sequence + 1 {
                return Err(JournalError::Sequence);
            }
            self.check_branch(&record.branch)?;
            sequence += 1;
            visitor(
                &record,
                JournalPosition {
                    sequence: record.sequence,
                    offset,
                    end: next,
                },
            )?;
            offset = next;
        }
        Ok(())
    }
    pub(crate) fn read_at(&mut self, offset: u64) -> Result<(JournalRecord, u64), JournalError> {
        let bytes = read_frame(&mut self.io, offset, self.offset)?;
        let (record, used) = JournalRecord::decode(&bytes)?;
        Ok((record, offset + used as u64))
    }
}

fn check_tail_prefix(io: &mut impl JournalIo, offset: u64, end: u64) -> Result<(), JournalError> {
    let count = (end - offset).min(28) as usize;
    io.seek(SeekFrom::Start(offset))?;
    let mut bytes = [0; 28];
    let prefix = bytes.get_mut(..count).ok_or(JournalError::Corruption)?;
    io.read_exact(prefix)?;
    let magic = b"ORVJREC1";
    for (observed, expected) in prefix.iter().take(8).zip(magic) {
        if observed != expected {
            return Err(JournalError::Corruption);
        }
    }
    if prefix.get(8).is_some_and(|value| *value != 1)
        || prefix.get(9).is_some_and(|value| *value != 0)
        || prefix.get(10).is_some_and(|value| !(1..=5).contains(value))
        || prefix.get(11).is_some_and(|value| *value != 0)
    {
        return Err(JournalError::Corruption);
    }
    Ok(())
}

fn read_frame(io: &mut impl JournalIo, offset: u64, end: u64) -> Result<Vec<u8>, JournalError> {
    if offset
        .checked_add(FRAME_HEADER_BYTES as u64)
        .is_none_or(|position| position > end)
    {
        return Err(JournalError::Incomplete);
    }
    if io.seek(SeekFrom::Start(offset))? != offset {
        return Err(JournalError::Corruption);
    }
    let mut header = [0; FRAME_HEADER_BYTES];
    io.read_exact(&mut header)?;
    let length = frame_length(&header)?;
    if offset
        .checked_add(length as u64)
        .is_none_or(|position| position > end)
    {
        return Err(JournalError::Incomplete);
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length)?;
    bytes.extend_from_slice(&header);
    bytes.resize(length, 0);
    io.read_exact(
        bytes
            .get_mut(FRAME_HEADER_BYTES..)
            .ok_or(JournalError::Corruption)?,
    )?;
    Ok(bytes)
}
