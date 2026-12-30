use std::fs::{File, TryLockError};
use std::io::{self, Read};

use orven_core::identifier::StoreId;
use private_fs::PrivateFile;

use crate::{
    DirectoryError, PAGE_HEADER_BYTES, PageHeader, PageReadBuffer, ReadOnlyStorage, SegmentError,
    SegmentId, SegmentLayout, verify_page_checksum,
};

pub(crate) struct ReadLease {
    _lock: File,
    control: PrivateFile,
}

impl ReadLease {
    pub(crate) fn acquire(storage: &ReadOnlyStorage) -> Result<Self, DirectoryError> {
        storage.verify()?;
        let control =
            storage
                .root()
                .open_file(crate::WRITER_LOCK_FILE)
                .map_err(|error| match error {
                    private_fs::Error::Io(error) if error.kind() == io::ErrorKind::NotFound => {
                        DirectoryError::MissingWriterLock
                    }
                    error => DirectoryError::Filesystem(error),
                })?;
        let lock = crate::file_io::duplicate_file(&control).map_err(DirectoryError::Io)?;
        match lock.try_lock_shared() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(DirectoryError::WriterBusy),
            Err(TryLockError::Error(error)) => return Err(DirectoryError::Io(error)),
        }
        let lease = Self {
            _lock: lock,
            control,
        };
        lease.verify(storage)?;
        Ok(lease)
    }

    pub(crate) fn verify(&self, storage: &ReadOnlyStorage) -> Result<(), DirectoryError> {
        self.control.verify().map_err(DirectoryError::Filesystem)?;
        storage.verify()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct IntegrityOptions {
    maximum_pages: u64,
    maximum_issues: usize,
}

impl IntegrityOptions {
    pub fn new(maximum_pages: u64, maximum_issues: usize) -> Result<Self, SegmentError> {
        if maximum_issues > 4096 {
            return Err(SegmentError::InvalidInspectionOptions);
        }
        Ok(Self {
            maximum_pages,
            maximum_issues,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct IntegrityIssue {
    pub segment: Option<SegmentId>,
    pub page_slot: Option<u64>,
    pub code: &'static str,
}

#[derive(Clone, Debug)]
pub struct IntegrityReport {
    pub store_id: StoreId,
    pub segments: u64,
    pub scanned_slots: u64,
    pub initialized_pages: u64,
    pub empty_slots: u64,
    pub unwritten_reserved_slots: u64,
    pub issue_count: u64,
    pub issues: Vec<IntegrityIssue>,
    pub complete: bool,
}

impl IntegrityReport {
    pub fn is_clean(&self) -> bool {
        self.complete && self.issue_count == 0
    }

    fn issue(
        &mut self,
        options: IntegrityOptions,
        segment: Option<SegmentId>,
        page_slot: Option<u64>,
        code: &'static str,
    ) -> Result<(), SegmentError> {
        self.issue_count = self.issue_count.saturating_add(1);
        if self.issues.len() < options.maximum_issues {
            self.issues
                .try_reserve(1)
                .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
            self.issues.push(IntegrityIssue {
                segment,
                page_slot,
                code,
            });
        }
        Ok(())
    }
}

impl ReadOnlyStorage {
    pub fn inspect_integrity(
        &self,
        layout: SegmentLayout,
        options: IntegrityOptions,
    ) -> Result<IntegrityReport, SegmentError> {
        let lease = ReadLease::acquire(self)?;
        let report = self.inspect_with_lease(layout, options)?;
        lease.verify(self)?;
        Ok(report)
    }

    pub(crate) fn inspect_with_lease(
        &self,
        layout: SegmentLayout,
        options: IntegrityOptions,
    ) -> Result<IntegrityReport, SegmentError> {
        self.verify()?;
        let segments = self.discover_segments(layout)?;
        let watermark = crate::allocator::inspect_watermark(self, layout)?;
        let mut report = IntegrityReport {
            store_id: self.manifest().store_id().clone(),
            segments: segments.len() as u64,
            scanned_slots: 0,
            initialized_pages: 0,
            empty_slots: 0,
            unwritten_reserved_slots: 0,
            issue_count: 0,
            issues: Vec::new(),
            complete: true,
        };
        if watermark.is_none() && !segments.is_empty() {
            report.issue(options, None, None, "allocator_state_missing")?;
        }
        if let Some((next_slot, _)) = watermark {
            let expected = next_slot.div_ceil(u64::from(layout.pages_per_segment()));
            if segments.len() as u64 != expected
                && !(next_slot.is_multiple_of(u64::from(layout.pages_per_segment()))
                    && segments.len() as u64 == expected + 1)
            {
                report.issue(options, None, None, "allocator_segment_mismatch")?;
            }
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(layout.page_size().bytes() as usize)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        bytes.resize(layout.page_size().bytes() as usize, 0);
        'segments: for segment in segments {
            let mut file = self.open_file(segment.id.file_name())?;
            for index in 0..u64::from(layout.pages_per_segment()) {
                if report.scanned_slots >= options.maximum_pages {
                    report.complete = false;
                    break 'segments;
                }
                let slot = u64::from(segment.id.0)
                    .checked_mul(u64::from(layout.pages_per_segment()))
                    .and_then(|base| base.checked_add(index))
                    .ok_or(SegmentError::Capacity)?;
                file.read_exact(&mut bytes)?;
                report.scanned_slots += 1;
                if bytes.iter().all(|byte| *byte == 0) {
                    report.empty_slots += 1;
                    if watermark.is_some_and(|(next, _)| slot < next) {
                        report.unwritten_reserved_slots += 1;
                        report.issue(
                            options,
                            Some(segment.id),
                            Some(slot),
                            "allocated_page_unwritten",
                        )?;
                    }
                    continue;
                }
                let validation = (|| {
                    verify_page_checksum(&bytes, layout.page_size())?;
                    let header = PageHeader::decode(
                        bytes
                            .get(..PAGE_HEADER_BYTES)
                            .ok_or(crate::PageError::InvalidHeader)?,
                    )?;
                    if header.id().slot != slot {
                        return Err(crate::PageError::IdentityMismatch);
                    }
                    if let Some((next, last_generation)) = watermark
                        && (slot >= next || header.id().generation.get() > last_generation)
                    {
                        return Err(crate::PageError::IdentityMismatch);
                    }
                    Ok(header)
                })();
                let header = match validation {
                    Ok(header) => header,
                    Err(error) => {
                        report.issue(options, Some(segment.id), Some(slot), error.code())?;
                        continue;
                    }
                };
                let mut frame = Vec::new();
                frame
                    .try_reserve_exact(bytes.len())
                    .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                frame.extend_from_slice(&bytes);
                match PageReadBuffer::decode(frame, layout.page_size(), header.id()) {
                    Ok(_) => report.initialized_pages += 1,
                    Err(error) => {
                        report.issue(options, Some(segment.id), Some(slot), error.code())?
                    }
                }
            }
        }
        self.verify()?;
        Ok(report)
    }
}
