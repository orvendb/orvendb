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
    OffsetOverflow,
    OutsideFile,
    TruncatedPage,
    IdentityMismatch,
    InvalidPadding,
    PayloadBounds,
    UnknownType,
}

impl PageError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidIdentifierLength => "page_id_length",
            Self::SlotOutOfRange => "page_slot_range",
            Self::ZeroGeneration => "page_generation_zero",
            Self::InvalidHeader => "page_header",
            Self::InvalidMagic => "page_magic",
            Self::UnsupportedVersion => "page_version",
            Self::InvalidPayloadRange => "page_payload_range",
            Self::InvalidPageLength => "page_length",
            Self::ChecksumMismatch => "page_checksum",
            Self::OffsetOverflow => "page_offset_overflow",
            Self::OutsideFile => "page_outside_file",
            Self::TruncatedPage => "page_truncated",
            Self::IdentityMismatch => "page_identity",
            Self::InvalidPadding => "page_padding",
            Self::PayloadBounds => "page_payload_bounds",
            Self::UnknownType => "page_type_unknown",
        }
    }

    pub fn kind(self) -> ErrorKind {
        match self {
            Self::UnsupportedVersion | Self::UnknownType => ErrorKind::Unsupported,
            _ => ErrorKind::Corruption,
        }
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
            Self::OffsetOverflow => "page byte offset exceeds the supported address range",
            Self::OutsideFile => "page byte range is outside the file",
            Self::TruncatedPage => "page read ended before the complete page",
            Self::IdentityMismatch => "page slot or generation differs from the requested page",
            Self::InvalidPadding => "page padding is invalid",
            Self::PayloadBounds => "page payload encoding exceeds its bounds",
            Self::UnknownType => "page type tag is unsupported",
        })
    }
}

impl StdError for PageError {}

impl From<PageError> for Error {
    fn from(source: PageError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
