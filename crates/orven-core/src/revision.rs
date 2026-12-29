use std::error::Error as StdError;
use std::{fmt, str::FromStr};

use crate::{Error, ErrorKind};

const REVISION_BYTES: usize = 16;
const REVISION_PREFIX: &str = "rev_";
const ENCODED_BYTES: usize = REVISION_PREFIX.len() + REVISION_BYTES * 2;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct Revision([u8; REVISION_BYTES]);

impl Revision {
    pub const fn from_bytes(bytes: [u8; REVISION_BYTES]) -> Self {
        Self(bytes)
    }

    pub const fn to_bytes(self) -> [u8; REVISION_BYTES] {
        self.0
    }
}

impl TryFrom<&[u8]> for Revision {
    type Error = RevisionError;

    fn try_from(value: &[u8]) -> std::result::Result<Self, Self::Error> {
        let bytes = value.try_into().map_err(|_| RevisionError::InvalidLength {
            expected_bytes: REVISION_BYTES,
        })?;
        Ok(Self::from_bytes(bytes))
    }
}

impl FromStr for Revision {
    type Err = RevisionError;

    fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
        if value.len() != ENCODED_BYTES {
            return Err(RevisionError::InvalidLength {
                expected_bytes: ENCODED_BYTES,
            });
        }

        let encoded = value
            .strip_prefix(REVISION_PREFIX)
            .ok_or(RevisionError::InvalidPrefix)?;
        let mut bytes = [0; REVISION_BYTES];

        for (target, pair) in bytes.iter_mut().zip(encoded.as_bytes().chunks_exact(2)) {
            let [high, low] = pair else {
                return Err(RevisionError::InvalidEncoding);
            };
            *target = (decode_hex(*high)? << 4) | decode_hex(*low)?;
        }

        Ok(Self::from_bytes(bytes))
    }
}

impl fmt::Display for Revision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(REVISION_PREFIX)?;
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Revision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Revision")
            .field(&format_args!("{self}"))
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RevisionError {
    InvalidLength { expected_bytes: usize },
    InvalidPrefix,
    InvalidEncoding,
}

impl fmt::Display for RevisionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength { expected_bytes } => {
                write!(
                    formatter,
                    "invalid revision length: expected {expected_bytes} bytes"
                )
            }
            Self::InvalidPrefix => formatter.write_str("invalid revision prefix"),
            Self::InvalidEncoding => formatter.write_str("revision must use lowercase hexadecimal"),
        }
    }
}

impl StdError for RevisionError {}

impl From<RevisionError> for Error {
    fn from(source: RevisionError) -> Self {
        Self::with_source(ErrorKind::InvalidInput, source)
    }
}

fn decode_hex(byte: u8) -> std::result::Result<u8, RevisionError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        _ => Err(RevisionError::InvalidEncoding),
    }
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::Available;
