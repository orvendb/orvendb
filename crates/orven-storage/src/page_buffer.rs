use std::collections::TryReserveError;
use std::error::Error as StdError;
use std::fmt;
use std::io::{self, Read, Write};

use orven_core::page::PageId;
use orven_core::{Error, ErrorKind};

use crate::{
    PAGE_HEADER_BYTES, PageDecodeError, PageError, PageHeader, PageSizeCandidate, PageType,
    seal_page, verify_page_checksum,
};

pub struct PageReadBuffer {
    bytes: Box<[u8]>,
    header: PageHeader,
}

pub struct PageWriteBuffer {
    bytes: Box<[u8]>,
    header: PageHeader,
    page_size: PageSizeCandidate,
}

impl PageWriteBuffer {
    pub fn write_to(&self, writer: &mut impl Write) -> Result<(), PageBufferError> {
        writer.write_all(&self.bytes).map_err(PageBufferError::Io)
    }

    pub fn new(
        id: PageId,
        page_type: PageType,
        page_size: PageSizeCandidate,
        payload: &[u8],
    ) -> Result<Self, PageBufferError> {
        let payload_length =
            u32::try_from(payload.len()).map_err(|_| PageError::InvalidPayloadRange)?;
        let header = PageHeader::new(id, page_type, payload_length)?;
        let range = header.payload_range(page_size)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(page_size.bytes() as usize)
            .map_err(PageBufferError::Allocation)?;
        bytes.resize(page_size.bytes() as usize, 0);
        bytes
            .get_mut(..PAGE_HEADER_BYTES)
            .ok_or(PageError::InvalidHeader)?
            .copy_from_slice(&header.encode()?);
        bytes
            .get_mut(range)
            .ok_or(PageError::InvalidPayloadRange)?
            .copy_from_slice(payload);
        seal_page(&mut bytes, page_size)?;
        Ok(Self {
            bytes: bytes.into_boxed_slice(),
            header,
            page_size,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn header(&self) -> PageHeader {
        self.header
    }

    pub fn page_size(&self) -> PageSizeCandidate {
        self.page_size
    }
}

impl fmt::Debug for PageReadBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PageReadBuffer")
            .field("header", &self.header)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for PageWriteBuffer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PageWriteBuffer")
            .field("header", &self.header)
            .finish_non_exhaustive()
    }
}

impl PageReadBuffer {
    pub fn read(
        reader: &mut impl Read,
        page_size: PageSizeCandidate,
        expected: PageId,
    ) -> Result<Self, PageDecodeError> {
        Self::read_inner(reader, page_size, expected)
            .map_err(|source| PageDecodeError::new(expected, source))
    }

    fn read_inner(
        reader: &mut impl Read,
        page_size: PageSizeCandidate,
        expected: PageId,
    ) -> Result<Self, PageBufferError> {
        let length = page_size.bytes() as usize;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length)
            .map_err(PageBufferError::Allocation)?;
        bytes.resize(length, 0);
        reader.read_exact(&mut bytes).map_err(|error| {
            if error.kind() == io::ErrorKind::UnexpectedEof {
                PageBufferError::Invalid(PageError::TruncatedPage)
            } else {
                PageBufferError::Io(error)
            }
        })?;
        Self::decode_inner(bytes, page_size, expected)
    }

    pub fn decode(
        bytes: Vec<u8>,
        page_size: PageSizeCandidate,
        expected: PageId,
    ) -> Result<Self, PageDecodeError> {
        Self::decode_inner(bytes, page_size, expected)
            .map_err(|source| PageDecodeError::new(expected, source))
    }

    fn decode_inner(
        bytes: Vec<u8>,
        page_size: PageSizeCandidate,
        expected: PageId,
    ) -> Result<Self, PageBufferError> {
        verify_page_checksum(&bytes, page_size)?;
        let header = PageHeader::decode(
            bytes
                .get(..PAGE_HEADER_BYTES)
                .ok_or(PageError::InvalidHeader)?,
        )?;
        let range = header.payload_range(page_size)?;
        if header.id() != expected {
            return Err(PageError::IdentityMismatch.into());
        }
        if bytes
            .get(range.end..)
            .is_none_or(|padding| padding.iter().any(|byte| *byte != 0))
        {
            return Err(PageError::InvalidPadding.into());
        }
        Ok(Self {
            bytes: bytes.into_boxed_slice(),
            header,
        })
    }

    pub fn header(&self) -> PageHeader {
        self.header
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn payload(&self) -> &[u8] {
        let (_, payload) = self.bytes.split_at(PAGE_HEADER_BYTES);
        let (payload, _) = payload.split_at(self.header.payload_length() as usize);
        payload
    }
}

pub enum PageBufferError {
    Invalid(PageError),
    Io(io::Error),
    Allocation(TryReserveError),
}

impl PageBufferError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Invalid(error) => error.kind(),
            Self::Io(error) => match error.kind() {
                io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
                io::ErrorKind::StorageFull => ErrorKind::ResourceExhausted,
                _ => ErrorKind::Io,
            },
            Self::Allocation(_) => ErrorKind::ResourceExhausted,
        }
    }
}

impl fmt::Debug for PageBufferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PageBufferError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

impl fmt::Display for PageBufferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => fmt::Display::fmt(error, formatter),
            Self::Io(_) => formatter.write_str("page IO failed"),
            Self::Allocation(_) => formatter.write_str("page buffer allocation failed"),
        }
    }
}

impl StdError for PageBufferError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Invalid(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Allocation(error) => Some(error),
        }
    }
}

impl From<PageError> for PageBufferError {
    fn from(source: PageError) -> Self {
        Self::Invalid(source)
    }
}

impl From<PageBufferError> for Error {
    fn from(source: PageBufferError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
