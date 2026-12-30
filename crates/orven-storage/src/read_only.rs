use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use orven_core::identifier::StoreId;
use private_fs::PrivateFile;

use crate::{DirectoryError, OwnedDataDirectory, StorageConfig};

pub struct ReadOnlyDataDirectory {
    directory: OwnedDataDirectory,
}

pub struct ReadOnlyFile<'a> {
    directory: &'a ReadOnlyDataDirectory,
    file: PrivateFile,
}

impl ReadOnlyDataDirectory {
    pub(crate) fn root(&self) -> &private_fs::PrivateDir {
        &self.directory.root
    }

    pub fn open(config: &StorageConfig) -> Result<Self, DirectoryError> {
        Ok(Self {
            directory: OwnedDataDirectory::open(config)?,
        })
    }

    pub fn store_id(&self) -> &StoreId {
        self.directory.store_id()
    }

    pub fn verify(&self) -> Result<(), DirectoryError> {
        self.directory.verify_ownership()
    }

    pub fn open_file(&self, name: impl AsRef<Path>) -> Result<ReadOnlyFile<'_>, DirectoryError> {
        self.verify()?;
        let file = self
            .directory
            .root
            .open_file(name)
            .map_err(DirectoryError::Filesystem)?;
        self.verify()?;
        Ok(ReadOnlyFile {
            directory: self,
            file,
        })
    }
}

impl Read for ReadOnlyFile<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.directory.verify().map_err(io::Error::other)?;
        self.file.read(buffer)
    }
}

impl Seek for ReadOnlyFile<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.directory.verify().map_err(io::Error::other)?;
        self.file.seek(position)
    }
}

impl fmt::Debug for ReadOnlyDataDirectory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadOnlyDataDirectory")
            .field("store_id", self.store_id())
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for ReadOnlyFile<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ReadOnlyFile { .. }")
    }
}
