use std::error::Error as StdError;
use std::fmt;
use std::num::NonZeroU16;

use crate::{Error, ErrorKind};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FormatVersion {
    pub major: NonZeroU16,
    pub minor: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FormatSupport {
    pub major: NonZeroU16,
    pub maximum_minor: u16,
}

impl FormatSupport {
    pub fn check(self, version: FormatVersion) -> std::result::Result<(), FormatError> {
        if version.major != self.major {
            return Err(FormatError::UnsupportedMajor);
        }
        if version.minor > self.maximum_minor {
            return Err(FormatError::UnsupportedMinor);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormatError {
    UnsupportedMajor,
    UnsupportedMinor,
}

impl fmt::Display for FormatError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::UnsupportedMajor => "unsupported storage format major version",
            Self::UnsupportedMinor => "unsupported storage format minor version",
        })
    }
}

impl StdError for FormatError {}

impl From<FormatError> for Error {
    fn from(source: FormatError) -> Self {
        Self::with_source(ErrorKind::Unsupported, source)
    }
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
