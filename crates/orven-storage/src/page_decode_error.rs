use std::error::Error as StdError;
use std::fmt;

use orven_core::page::PageId;
use orven_core::{Error, ErrorKind};

use crate::PageBufferError;

pub struct PageDecodeError {
    page: PageId,
    source: PageBufferError,
}

impl PageDecodeError {
    pub(crate) fn new(page: PageId, source: PageBufferError) -> Self {
        Self { page, source }
    }

    pub fn page_id(&self) -> PageId {
        self.page
    }

    pub fn kind(&self) -> ErrorKind {
        self.source.kind()
    }

    pub fn code(&self) -> &'static str {
        match &self.source {
            PageBufferError::Invalid(error) => error.code(),
            PageBufferError::Io(_) => "page_io",
            PageBufferError::Allocation(_) => "page_buffer_allocation",
        }
    }
}

impl fmt::Display for PageDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "page {} generation {}: {}",
            self.page.slot,
            self.page.generation,
            self.code()
        )
    }
}

impl fmt::Debug for PageDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PageDecodeError")
            .field("page", &self.page)
            .field("code", &self.code())
            .finish()
    }
}

impl StdError for PageDecodeError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&self.source)
    }
}

impl From<PageDecodeError> for Error {
    fn from(source: PageDecodeError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
