use std::fmt;
use std::io::{self, Read, Write};

use orven_core::identifier::StoreId;
use private_fs::{Durability, PrivateDir, Publication};

use crate::{DirectoryError, NewDataDirectory, StorageConfig};

pub const OWNERSHIP_MARKER: &str = ".orvendb-owner";
const MARKER_PREFIX: &str = "ORVENDB_OWNER_V1\n";
const MAX_MARKER_BYTES: u64 = 256;

pub struct OwnedDataDirectory {
    pub(crate) root: PrivateDir,
    store_id: StoreId,
}

impl NewDataDirectory {
    pub fn initialize(self) -> Result<OwnedDataDirectory, DirectoryError> {
        if !self.is_empty()? {
            return Err(DirectoryError::NotEmpty);
        }
        let mut entropy = [0u8; 16];
        getrandom::fill(&mut entropy).map_err(DirectoryError::Random)?;
        let encoded = format!("store-{:032x}", u128::from_be_bytes(entropy));
        let store_id = encoded
            .parse()
            .map_err(|_| DirectoryError::InvalidOwnershipMarker)?;
        let contents = format!("{MARKER_PREFIX}{encoded}\n");
        let mut marker = self
            .root
            .atomic_with_policy(OWNERSHIP_MARKER, Durability::Full, Publication::CreateNew)
            .map_err(DirectoryError::Filesystem)?;
        marker
            .write_all(contents.as_bytes())
            .map_err(DirectoryError::Io)?;
        marker.commit().map_err(DirectoryError::Publication)?;
        self.parent
            .sync_all()
            .map_err(DirectoryError::Publication)?;
        let directory = OwnedDataDirectory {
            root: self.root,
            store_id,
        };
        directory.verify_ownership()?;
        Ok(directory)
    }
}

impl OwnedDataDirectory {
    pub fn open(config: &StorageConfig) -> Result<Self, DirectoryError> {
        let root = PrivateDir::open(config.directory()).map_err(DirectoryError::Filesystem)?;
        let store_id = read_identity(&root)?;
        Ok(Self { root, store_id })
    }

    pub fn store_id(&self) -> &StoreId {
        &self.store_id
    }

    pub fn verify_ownership(&self) -> Result<(), DirectoryError> {
        if read_identity(&self.root)? != self.store_id {
            return Err(DirectoryError::InvalidOwnershipMarker);
        }
        Ok(())
    }
}

fn read_identity(root: &PrivateDir) -> Result<StoreId, DirectoryError> {
    let marker = root
        .open_file(OWNERSHIP_MARKER)
        .map_err(|error| match error {
            private_fs::Error::Io(error) if error.kind() == io::ErrorKind::NotFound => {
                DirectoryError::Unowned
            }
            error => DirectoryError::Filesystem(error),
        })?;
    let mut contents = String::new();
    marker
        .take(MAX_MARKER_BYTES + 1)
        .read_to_string(&mut contents)
        .map_err(|error| {
            if error.kind() == io::ErrorKind::InvalidData {
                DirectoryError::InvalidOwnershipMarker
            } else {
                DirectoryError::Io(error)
            }
        })?;
    if u64::try_from(contents.len()).map_err(|_| DirectoryError::InvalidOwnershipMarker)?
        > MAX_MARKER_BYTES
    {
        return Err(DirectoryError::InvalidOwnershipMarker);
    }
    let encoded = contents
        .strip_prefix(MARKER_PREFIX)
        .and_then(|value| value.strip_suffix('\n'))
        .ok_or(DirectoryError::InvalidOwnershipMarker)?;
    let hex = encoded
        .strip_prefix("store-")
        .ok_or(DirectoryError::InvalidOwnershipMarker)?;
    if hex.len() != 32
        || !hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(DirectoryError::InvalidOwnershipMarker);
    }
    encoded
        .parse()
        .map_err(|_| DirectoryError::InvalidOwnershipMarker)
}

impl fmt::Debug for OwnedDataDirectory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OwnedDataDirectory")
            .field("store_id", &self.store_id)
            .finish_non_exhaustive()
    }
}
