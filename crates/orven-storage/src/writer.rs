use std::fmt;
use std::fs::{File, TryLockError};

use orven_core::identifier::StoreId;
use private_fs::{FileAccess, FileCreation, OpenOptions, PrivateFile};

use crate::file_io::duplicate_file;
use crate::{DirectoryError, OwnedDataDirectory};

pub const WRITER_LOCK_FILE: &str = ".orvendb-writer.lock";

pub struct WriterGuard {
    directory: OwnedDataDirectory,
    lock_file: File,
    control_file: PrivateFile,
}

impl OwnedDataDirectory {
    pub fn try_writer(self) -> Result<WriterGuard, DirectoryError> {
        self.verify_ownership()?;
        let control_file = self
            .root
            .open_file_with(
                WRITER_LOCK_FILE,
                OpenOptions {
                    access: FileAccess::ReadWrite,
                    creation: FileCreation::OpenOrCreate,
                    truncate: false,
                    ..OpenOptions::default()
                },
            )
            .map_err(DirectoryError::Filesystem)?;
        let lock_file = duplicate_file(&control_file).map_err(DirectoryError::Io)?;
        match lock_file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(DirectoryError::WriterBusy),
            Err(TryLockError::Error(error)) => return Err(DirectoryError::Io(error)),
        }
        let guard = WriterGuard {
            directory: self,
            lock_file,
            control_file,
        };
        guard.verify()?;
        Ok(guard)
    }
}

impl WriterGuard {
    pub(crate) fn directory(&self) -> &OwnedDataDirectory {
        &self.directory
    }

    pub fn store_id(&self) -> &StoreId {
        self.directory.store_id()
    }

    pub fn verify(&self) -> Result<(), DirectoryError> {
        self.control_file
            .verify()
            .map_err(DirectoryError::Filesystem)?;
        self.directory.verify_ownership()
    }

    pub fn release(self) -> Result<OwnedDataDirectory, DirectoryError> {
        self.verify()?;
        self.lock_file.unlock().map_err(DirectoryError::Io)?;
        Ok(self.directory)
    }
}

impl fmt::Debug for WriterGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WriterGuard")
            .field("store_id", self.store_id())
            .finish_non_exhaustive()
    }
}
