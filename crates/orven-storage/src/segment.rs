use orven_core::page::PageId;
use std::error::Error as StdError;
use std::fmt;
use std::io;

use orven_core::{Error, ErrorKind};
use private_fs::{FileAccess, OpenOptions, PrivateDir, PrivateFile};

use crate::{
    DirectoryError, MANIFEST_FILE, MAX_PAGE_SLOT, OWNERSHIP_MARKER, PageSizeCandidate,
    ReadOnlyStorage, WRITER_LOCK_FILE, WritableStorage,
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SegmentId(pub u32);

impl SegmentId {
    pub fn parse_file_name(name: &str) -> Result<Self, SegmentError> {
        let hex = name
            .strip_prefix("segment-")
            .and_then(|name| name.strip_suffix(".orv"))
            .ok_or(SegmentError::InvalidName)?;
        if hex.len() != 8
            || !hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(SegmentError::InvalidName);
        }
        Ok(Self(
            u32::from_str_radix(hex, 16).map_err(|_| SegmentError::InvalidName)?,
        ))
    }

    pub fn file_name(self) -> String {
        format!("segment-{:08x}.orv", self.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SegmentInfo {
    pub id: SegmentId,
    pub length_bytes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SegmentLayout {
    page_size: PageSizeCandidate,
    pages_per_segment: u32,
    maximum_segments: u32,
}

impl SegmentLayout {
    pub fn new(
        page_size: PageSizeCandidate,
        pages_per_segment: u32,
        maximum_segments: u32,
    ) -> Result<Self, SegmentError> {
        let segment_bytes = u64::from(pages_per_segment)
            .checked_mul(page_size.bytes())
            .ok_or(SegmentError::InvalidLayout)?;
        let slots = u64::from(pages_per_segment)
            .checked_mul(u64::from(maximum_segments))
            .ok_or(SegmentError::InvalidLayout)?;
        if pages_per_segment == 0
            || maximum_segments == 0
            || segment_bytes > 1_073_741_824
            || slots > MAX_PAGE_SLOT + 1
        {
            return Err(SegmentError::InvalidLayout);
        }
        Ok(Self {
            page_size,
            pages_per_segment,
            maximum_segments,
        })
    }

    pub fn page_size(self) -> PageSizeCandidate {
        self.page_size
    }
    pub fn pages_per_segment(self) -> u32 {
        self.pages_per_segment
    }
    pub fn maximum_segments(self) -> u32 {
        self.maximum_segments
    }
    pub fn segment_bytes(self) -> u64 {
        u64::from(self.pages_per_segment) * self.page_size.bytes()
    }

    pub(crate) fn check(
        self,
        storage: &WritableStorage,
        id: SegmentId,
    ) -> Result<(), SegmentError> {
        if u64::from(storage.manifest().page_size_bytes()) != self.page_size.bytes() {
            return Err(SegmentError::InvalidLayout);
        }
        if id.0 >= self.maximum_segments {
            return Err(SegmentError::Capacity);
        }
        Ok(())
    }
}

pub struct SegmentFile<'a> {
    file: PrivateFile,
    owner: &'a WritableStorage,
    id: SegmentId,
    layout: SegmentLayout,
}

impl SegmentFile<'_> {
    pub fn sync_all(&self) -> Result<(), SegmentError> {
        self.owner.verify()?;
        self.owner.counters().sync_file(&self.file)?;
        self.owner.verify()?;
        Ok(())
    }

    pub fn id(&self) -> SegmentId {
        self.id
    }
    pub fn layout(&self) -> SegmentLayout {
        self.layout
    }
    pub fn length_bytes(&self) -> Result<u64, SegmentError> {
        self.owner.verify()?;
        segment_length(&self.file, self.layout)
    }
}

impl WritableStorage {
    pub fn read_page(
        &self,
        layout: SegmentLayout,
        id: PageId,
    ) -> Result<crate::PageReadBuffer, SegmentError> {
        let (segment, index) = layout.page_location(id)?;
        let mut file = self.open_segment_file(layout, segment, false)?;
        let range = crate::checked_page_range(index, layout.page_size, layout.segment_bytes())
            .map_err(|error| crate::PageDecodeError::new(id, error.into()))?;
        crate::file_io::seek_to(&mut file, range.start)?;
        let page = crate::PageReadBuffer::read(
            &mut crate::io_counters::MeasuredIo::new(&mut file, self.counters()),
            layout.page_size,
            id,
        )?;
        self.verify()?;
        Ok(page)
    }

    pub fn discover_segments(
        &self,
        layout: SegmentLayout,
    ) -> Result<Vec<SegmentInfo>, SegmentError> {
        self.verify()?;
        layout.check(self, SegmentId(0))?;
        let result = discover(self.root(), layout)?;
        self.verify()?;
        Ok(result)
    }

    pub fn open_segment(
        &mut self,
        layout: SegmentLayout,
        id: SegmentId,
    ) -> Result<SegmentFile<'_>, SegmentError> {
        let file = self.open_segment_file(layout, id, true)?;
        Ok(SegmentFile {
            file,
            owner: self,
            id,
            layout,
        })
    }

    pub(crate) fn open_segment_file(
        &self,
        layout: SegmentLayout,
        id: SegmentId,
        writable: bool,
    ) -> Result<PrivateFile, SegmentError> {
        self.verify()?;
        layout.check(self, id)?;
        let file = self
            .root()
            .open_file_with(
                id.file_name(),
                OpenOptions {
                    access: if writable {
                        FileAccess::ReadWrite
                    } else {
                        FileAccess::Read
                    },
                    ..OpenOptions::default()
                },
            )
            .map_err(DirectoryError::Filesystem)?;
        segment_length(&file, layout)?;
        Ok(file)
    }

    pub fn create_segment(
        &mut self,
        layout: SegmentLayout,
        id: SegmentId,
    ) -> Result<SegmentFile<'_>, SegmentError> {
        let file = self.create_segment_file(layout, id)?;
        Ok(SegmentFile {
            file,
            owner: self,
            id,
            layout,
        })
    }

    pub(crate) fn create_segment_file(
        &self,
        layout: SegmentLayout,
        id: SegmentId,
    ) -> Result<PrivateFile, SegmentError> {
        self.verify()?;
        layout.check(self, id)?;
        let file = self
            .root()
            .create(id.file_name())
            .map_err(DirectoryError::Filesystem)?;
        file.set_len(layout.segment_bytes())
            .map_err(DirectoryError::Filesystem)?;
        self.counters().sync_file(&file)?;
        self.sync_directory()?;
        self.verify()?;
        Ok(file)
    }
}

impl ReadOnlyStorage {
    pub fn read_page(
        &self,
        layout: SegmentLayout,
        id: PageId,
    ) -> Result<crate::PageReadBuffer, SegmentError> {
        self.verify()?;
        if u64::from(self.manifest().page_size_bytes()) != layout.page_size.bytes() {
            return Err(SegmentError::InvalidLayout);
        }
        let (segment, index) = layout.page_location(id)?;
        let mut file = self
            .root()
            .open_file(segment.file_name())
            .map_err(DirectoryError::Filesystem)?;
        segment_length(&file, layout)?;
        let range = crate::checked_page_range(index, layout.page_size, layout.segment_bytes())
            .map_err(|error| crate::PageDecodeError::new(id, error.into()))?;
        crate::file_io::seek_to(&mut file, range.start)?;
        let page = crate::PageReadBuffer::read(
            &mut crate::io_counters::MeasuredIo::new(&mut file, self.counters()),
            layout.page_size,
            id,
        )?;
        self.verify()?;
        Ok(page)
    }

    pub fn discover_segments(
        &self,
        layout: SegmentLayout,
    ) -> Result<Vec<SegmentInfo>, SegmentError> {
        if u64::from(self.manifest().page_size_bytes()) != layout.page_size.bytes() {
            return Err(SegmentError::InvalidLayout);
        }
        self.open_file(OWNERSHIP_MARKER)?;
        let result = discover(self.root(), layout)?;
        self.open_file(OWNERSHIP_MARKER)?;
        Ok(result)
    }
}

impl SegmentLayout {
    pub(crate) fn page_location(self, id: PageId) -> Result<(SegmentId, u64), SegmentError> {
        crate::encode_page_id(id).map_err(|error| crate::PageDecodeError::new(id, error.into()))?;
        let pages = u64::from(self.pages_per_segment);
        let segment = u32::try_from(id.slot / pages).map_err(|_| SegmentError::Capacity)?;
        if segment >= self.maximum_segments {
            return Err(SegmentError::Capacity);
        }
        Ok((SegmentId(segment), id.slot % pages))
    }
}

fn discover(root: &PrivateDir, layout: SegmentLayout) -> Result<Vec<SegmentInfo>, SegmentError> {
    let mut segments = Vec::new();
    for entry in root.entries().map_err(DirectoryError::Filesystem)? {
        let name = entry.to_str().ok_or(SegmentError::InvalidName)?;
        if matches!(
            name,
            OWNERSHIP_MARKER | WRITER_LOCK_FILE | MANIFEST_FILE | crate::ALLOCATION_STATE_FILE
        ) {
            continue;
        }
        if crate::ControlFile::parse_file_name(name)?.is_some() {
            root.open_file(name).map_err(DirectoryError::Filesystem)?;
            continue;
        }
        if name.starts_with("journal-") {
            crate::JournalId::parse_file_name(name)?;
            root.open_file(name).map_err(DirectoryError::Filesystem)?;
            continue;
        }
        let id = SegmentId::parse_file_name(name)?;
        if id.0 >= layout.maximum_segments
            || segments.len() as u64 >= u64::from(layout.maximum_segments)
        {
            return Err(SegmentError::Capacity);
        }
        let file = root.open_file(name).map_err(DirectoryError::Filesystem)?;
        let length_bytes = segment_length(&file, layout)?;
        segments
            .try_reserve(1)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        segments.push(SegmentInfo { id, length_bytes });
    }
    segments.sort_unstable_by_key(|segment| segment.id);
    for (expected, segment) in segments.iter().enumerate() {
        if u64::from(segment.id.0) != expected as u64 {
            return Err(SegmentError::InvalidSequence);
        }
    }
    Ok(segments)
}

fn segment_length(file: &PrivateFile, layout: SegmentLayout) -> Result<u64, SegmentError> {
    file.verify().map_err(DirectoryError::Filesystem)?;
    let length = crate::file_io::duplicate_file(file)?.metadata()?.len();
    if length != layout.segment_bytes() {
        return Err(SegmentError::InvalidLength);
    }
    Ok(length)
}

pub enum SegmentError {
    InvalidInspectionOptions,
    FlushFailed {
        segment: SegmentId,
        source: Box<SegmentError>,
    },
    AllocationFailed,
    AllocationPageMismatch,
    Write(crate::PageBufferError),
    AllocationOwnerMismatch,
    GenerationExhausted,
    Page(crate::PageDecodeError),
    MissingAllocatorState,
    InvalidAllocatorState,
    AllocatorPoisoned,
    InvalidName,
    InvalidSequence,
    InvalidLayout,
    Capacity,
    InvalidLength,
    Directory(DirectoryError),
    Io(io::Error),
}

impl SegmentError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::InvalidInspectionOptions => ErrorKind::InvalidInput,
            Self::FlushFailed { source, .. } => source.kind(),
            Self::AllocationFailed => ErrorKind::Conflict,
            Self::AllocationPageMismatch => ErrorKind::InvalidInput,
            Self::Write(error) => error.kind(),
            Self::AllocationOwnerMismatch => ErrorKind::PermissionDenied,
            Self::GenerationExhausted => ErrorKind::ResourceExhausted,
            Self::Page(error) => error.kind(),
            Self::MissingAllocatorState | Self::InvalidAllocatorState => ErrorKind::Corruption,
            Self::AllocatorPoisoned => ErrorKind::Conflict,
            Self::InvalidLayout => ErrorKind::InvalidInput,
            Self::Capacity => ErrorKind::ResourceExhausted,
            Self::InvalidLength | Self::InvalidName | Self::InvalidSequence => {
                ErrorKind::Corruption
            }
            Self::Directory(error) => error.kind(),
            Self::Io(error) => match error.kind() {
                io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
                io::ErrorKind::StorageFull | io::ErrorKind::OutOfMemory => {
                    ErrorKind::ResourceExhausted
                }
                _ => ErrorKind::Io,
            },
        }
    }
}

impl fmt::Display for SegmentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidInspectionOptions => "storage inspection limits are invalid",
            Self::FlushFailed { .. } => "segment file flush failed",
            Self::AllocationFailed => "private allocation failed during IO and must be aborted",
            Self::AllocationPageMismatch => {
                "page buffer identity or size differs from its private allocation"
            }
            Self::Write(_) => "private page write failed",
            Self::AllocationOwnerMismatch => {
                "private allocation belongs to a different transaction, scope or allocator"
            }
            Self::GenerationExhausted => "page generation range is exhausted; reuse refused",
            Self::Page(_) => "segment page validation failed",
            Self::MissingAllocatorState => {
                "segment files exist without allocator state; adoption refused"
            }
            Self::InvalidAllocatorState => {
                "allocator state is invalid or inconsistent with the store"
            }
            Self::AllocatorPoisoned => {
                "allocator cannot continue after an uncertain operation; close and reopen the store"
            }
            Self::InvalidName => "storage directory contains an unexpected segment name",
            Self::InvalidSequence => "storage segment sequence has a gap",
            Self::InvalidLayout => "segment layout is invalid or differs from the store",
            Self::Capacity => "segment or page capacity is exhausted",
            Self::InvalidLength => "segment byte length is invalid",
            Self::Directory(_) => "segment private directory operation failed",
            Self::Io(_) => "segment IO failed",
        })
    }
}

impl fmt::Debug for SegmentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SegmentError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

impl StdError for SegmentError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::FlushFailed { source, .. } => Some(source.as_ref()),
            Self::Write(error) => Some(error),
            Self::Page(error) => Some(error),
            Self::Directory(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<DirectoryError> for SegmentError {
    fn from(source: DirectoryError) -> Self {
        Self::Directory(source)
    }
}
impl From<io::Error> for SegmentError {
    fn from(source: io::Error) -> Self {
        Self::Io(source)
    }
}
impl From<SegmentError> for Error {
    fn from(source: SegmentError) -> Self {
        Self::with_source(source.kind(), source)
    }
}

impl From<crate::PageDecodeError> for SegmentError {
    fn from(source: crate::PageDecodeError) -> Self {
        Self::Page(source)
    }
}
