use std::error::Error as StdError;
use std::fmt;

use orven_core::{Error, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PageError {
    InvalidIdentifierLength,
    SlotOutOfRange,
    ZeroGeneration,
    InvalidHeader,
    InvalidMagic,
    UnsupportedVersion,
    InvalidPayloadRange,
    InvalidPageLength,
    ChecksumMismatch,
}

impl PageError {
    pub fn kind(self) -> ErrorKind {
        ErrorKind::Corruption
    }
}

impl fmt::Display for PageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidIdentifierLength => "page identifier length is invalid",
            Self::SlotOutOfRange => "page slot exceeds the supported address range",
            Self::ZeroGeneration => "page generation must be nonzero",
            Self::InvalidHeader => "page header is invalid",
            Self::InvalidMagic => "page signature is invalid",
            Self::UnsupportedVersion => "page format version is unsupported",
            Self::InvalidPayloadRange => "page payload length or offset is invalid",
            Self::InvalidPageLength => "page byte length is invalid",
            Self::ChecksumMismatch => "page checksum does not match",
        })
    }
}

impl StdError for PageError {}

impl From<PageError> for Error {
    fn from(source: PageError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
