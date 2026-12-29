use std::error::Error as StdError;
use std::fmt;
use std::io::Read;
use std::num::NonZeroU16;

use orven_core::format::{FormatError, FormatSupport, FormatVersion};
use orven_core::identifier::StoreId;
use orven_core::{Error, ErrorKind};

use crate::{PageSizeCandidate, StorageConfig};

pub const MANIFEST_FILE: &str = "manifest";
pub const MANIFEST_BYTES: usize = 164;
const PAYLOAD_BYTES: usize = 160;
const MAGIC: &[u8; 8] = b"ORVENDB\0";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Manifest {
    version: FormatVersion,
    page_size_bytes: u32,
    required_features: u64,
    store_id: StoreId,
}

impl Manifest {
    pub fn new(page_size: PageSizeCandidate, store_id: StoreId) -> Self {
        Self {
            version: FormatVersion {
                major: NonZeroU16::MIN,
                minor: 0,
            },
            page_size_bytes: page_size.bytes() as u32,
            required_features: 0,
            store_id,
        }
    }

    pub fn version(&self) -> FormatVersion {
        self.version
    }

    pub fn page_size_bytes(&self) -> u32 {
        self.page_size_bytes
    }

    pub fn required_features(&self) -> u64 {
        self.required_features
    }

    pub fn store_id(&self) -> &StoreId {
        &self.store_id
    }

    pub fn check_compatibility(&self, config: &StorageConfig) -> Result<(), ManifestError> {
        FormatSupport {
            major: NonZeroU16::MIN,
            maximum_minor: 0,
        }
        .check(self.version)
        .map_err(ManifestError::UnsupportedVersion)?;
        if self.required_features != 0 {
            return Err(ManifestError::UnsupportedFeatures);
        }
        PageSizeCandidate::try_from(u64::from(self.page_size_bytes))
            .map_err(|_| ManifestError::UnsupportedPageSize)?;
        if u64::from(self.page_size_bytes) != config.page_size_candidate().bytes() {
            return Err(ManifestError::PageSizeMismatch);
        }
        Ok(())
    }

    pub fn encode(&self) -> [u8; MANIFEST_BYTES] {
        let major = self.version.major.get().to_le_bytes();
        let minor = self.version.minor.to_le_bytes();
        let page_size = self.page_size_bytes.to_le_bytes();
        let features = self.required_features.to_le_bytes();
        let identity_length = (self.store_id.as_str().len() as u16).to_le_bytes();
        let fields: [&[u8]; 8] = [
            MAGIC,
            &major,
            &minor,
            &page_size,
            &features,
            &identity_length,
            &[0; 6],
            self.store_id.as_str().as_bytes(),
        ];
        let mut bytes = [0; MANIFEST_BYTES];
        for (destination, source) in bytes.iter_mut().zip(fields.into_iter().flatten()) {
            *destination = *source;
        }
        let (payload, checksum) = bytes.split_at_mut(PAYLOAD_BYTES);
        checksum.copy_from_slice(&crc32fast::hash(payload).to_le_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, ManifestError> {
        if bytes.len() != MANIFEST_BYTES {
            return Err(ManifestError::InvalidLength);
        }
        let (mut input, mut checksum) = bytes.split_at(PAYLOAD_BYTES);
        if crc32fast::hash(input) != u32::from_le_bytes(read_field(&mut checksum)?) {
            return Err(ManifestError::ChecksumMismatch);
        }
        if &read_field::<8>(&mut input)? != MAGIC {
            return Err(ManifestError::InvalidMagic);
        }
        let major = NonZeroU16::new(u16::from_le_bytes(read_field(&mut input)?))
            .ok_or(ManifestError::InvalidEncoding)?;
        let minor = u16::from_le_bytes(read_field(&mut input)?);
        let page_size_bytes = u32::from_le_bytes(read_field(&mut input)?);
        let required_features = u64::from_le_bytes(read_field(&mut input)?);
        let identity_length = usize::from(u16::from_le_bytes(read_field(&mut input)?));
        if read_field::<6>(&mut input)? != [0; 6] {
            return Err(ManifestError::InvalidEncoding);
        }
        let identity = input
            .get(..identity_length)
            .ok_or(ManifestError::InvalidEncoding)?;
        let padding = input
            .get(identity_length..)
            .ok_or(ManifestError::InvalidEncoding)?;
        if padding.iter().any(|byte| *byte != 0) {
            return Err(ManifestError::InvalidEncoding);
        }
        let store_id = std::str::from_utf8(identity)
            .map_err(|_| ManifestError::InvalidEncoding)?
            .parse()
            .map_err(|_| ManifestError::InvalidEncoding)?;
        Ok(Self {
            version: FormatVersion { major, minor },
            page_size_bytes,
            required_features,
            store_id,
        })
    }
}

fn read_field<const N: usize>(input: &mut &[u8]) -> Result<[u8; N], ManifestError> {
    let mut bytes = [0; N];
    input
        .read_exact(&mut bytes)
        .map_err(|_| ManifestError::InvalidLength)?;
    Ok(bytes)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManifestError {
    InvalidLength,
    InvalidMagic,
    InvalidEncoding,
    ChecksumMismatch,
    StoreIdentityMismatch,
    ChangedDuringOpen,
    UnsupportedVersion(FormatError),
    UnsupportedFeatures,
    UnsupportedPageSize,
    PageSizeMismatch,
}

impl ManifestError {
    pub fn kind(self) -> ErrorKind {
        match self {
            Self::ChangedDuringOpen => ErrorKind::Conflict,
            Self::UnsupportedVersion(_) | Self::UnsupportedFeatures | Self::UnsupportedPageSize => {
                ErrorKind::Unsupported
            }
            Self::PageSizeMismatch => ErrorKind::InvalidInput,
            _ => ErrorKind::Corruption,
        }
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidLength => "storage manifest length is invalid",
            Self::InvalidMagic => "storage manifest signature is invalid",
            Self::InvalidEncoding => "storage manifest encoding is invalid",
            Self::ChecksumMismatch => "storage manifest checksum does not match",
            Self::StoreIdentityMismatch => "storage manifest and ownership identities differ",
            Self::ChangedDuringOpen => "storage manifest changed after opening",
            Self::UnsupportedVersion(error) => return fmt::Display::fmt(error, formatter),
            Self::UnsupportedFeatures => {
                "storage manifest requires unsupported file-format features"
            }
            Self::UnsupportedPageSize => "storage manifest page size is unsupported",
            Self::PageSizeMismatch => "configured page size differs from the storage manifest",
        })
    }
}

impl StdError for ManifestError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::UnsupportedVersion(error) => Some(error),
            _ => None,
        }
    }
}

impl From<ManifestError> for Error {
    fn from(source: ManifestError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
