use std::error::Error as StdError;
use std::fmt;
use std::io;

use orven_core::{Error, ErrorKind};
use private_fs::PrivateFile;

use crate::{DirectoryError, MAX_PAGE_SLOT, PageSizeCandidate, WritableStorage};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SegmentId(pub u32);

impl SegmentId {
    pub fn file_name(self) -> String {
        format!("segment-{:08x}.orv", self.0)
    }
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
    pub fn id(&self) -> SegmentId {
        self.id
    }
    pub fn layout(&self) -> SegmentLayout {
        self.layout
    }
    pub fn length_bytes(&self) -> Result<u64, SegmentError> {
        self.owner.verify()?;
        self.file.verify().map_err(DirectoryError::Filesystem)?;
        let length = crate::file_io::duplicate_file(&self.file)?
            .metadata()?
            .len();
        if length != self.layout.segment_bytes() {
            return Err(SegmentError::InvalidLength);
        }
        Ok(length)
    }
}

impl WritableStorage {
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
        self.verify()?;
        Ok(file)
    }
}

pub enum SegmentError {
    InvalidLayout,
    Capacity,
    InvalidLength,
    Directory(DirectoryError),
    Io(io::Error),
}

impl SegmentError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::InvalidLayout => ErrorKind::InvalidInput,
            Self::Capacity => ErrorKind::ResourceExhausted,
            Self::InvalidLength => ErrorKind::Corruption,
            Self::Directory(error) => error.kind(),
            Self::Io(error) => match error.kind() {
                io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
                io::ErrorKind::StorageFull => ErrorKind::ResourceExhausted,
                _ => ErrorKind::Io,
            },
        }
    }
}

impl fmt::Display for SegmentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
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
