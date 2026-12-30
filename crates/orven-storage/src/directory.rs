use std::error::Error as StdError;
use std::fmt;
use std::io;

use orven_core::{Error, ErrorKind};
use private_fs::PrivateDir;

use crate::StorageConfig;

pub struct NewDataDirectory {
    pub(crate) root: PrivateDir,
    pub(crate) parent: PrivateDir,
}

impl NewDataDirectory {
    pub fn create(config: &StorageConfig) -> Result<Self, DirectoryError> {
        let path = config.directory();
        let parent = path.parent().ok_or(DirectoryError::InvalidLocation)?;
        let name = path.file_name().ok_or(DirectoryError::InvalidLocation)?;
        let parent = PrivateDir::open(parent).map_err(DirectoryError::Parent)?;
        let root = parent.create_dir(name).map_err(|error| match error {
            private_fs::Error::Io(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                DirectoryError::AlreadyExists
            }
            error => DirectoryError::Filesystem(error),
        })?;
        Ok(Self { root, parent })
    }

    pub fn is_empty(&self) -> Result<bool, DirectoryError> {
        self.root
            .entries()
            .map(|entries| entries.is_empty())
            .map_err(DirectoryError::Filesystem)
    }
}

impl fmt::Debug for NewDataDirectory {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NewDataDirectory { .. }")
    }
}

pub enum DirectoryError {
    MissingWriterLock,
    InvalidLocation,
    AlreadyExists,
    Parent(private_fs::Error),
    Filesystem(private_fs::Error),
    NotEmpty,
    Unowned,
    InvalidOwnershipMarker,
    Publication(private_fs::Error),
    Io(io::Error),
    Random(getrandom::Error),
    WriterBusy,
    IncompleteInitialization,
    Manifest(crate::ManifestError),
    DirectorySync(private_fs::Error),
}

impl DirectoryError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::MissingWriterLock => ErrorKind::Corruption,
            Self::InvalidLocation => ErrorKind::InvalidInput,
            Self::AlreadyExists | Self::WriterBusy => ErrorKind::Conflict,
            Self::NotEmpty => ErrorKind::Conflict,
            Self::Unowned => ErrorKind::InvalidInput,
            Self::InvalidOwnershipMarker => ErrorKind::Corruption,
            Self::IncompleteInitialization => ErrorKind::Corruption,
            Self::Manifest(error) => error.kind(),
            Self::Random(_) => ErrorKind::Io,
            Self::Io(error) => match error.kind() {
                io::ErrorKind::StorageFull | io::ErrorKind::OutOfMemory => {
                    ErrorKind::ResourceExhausted
                }
                io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
                io::ErrorKind::Unsupported => ErrorKind::Unsupported,
                _ => ErrorKind::Io,
            },
            Self::Parent(error)
            | Self::Filesystem(error)
            | Self::Publication(error)
            | Self::DirectorySync(error) => filesystem_error_kind(error),
        }
    }
}

fn filesystem_error_kind(error: &private_fs::Error) -> ErrorKind {
    match error {
        private_fs::Error::Io(error) => match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::OutOfMemory => ErrorKind::ResourceExhausted,
            io::ErrorKind::NotFound => ErrorKind::NotFound,
            io::ErrorKind::AlreadyExists | io::ErrorKind::WouldBlock => ErrorKind::Conflict,
            io::ErrorKind::PermissionDenied => ErrorKind::PermissionDenied,
            io::ErrorKind::Unsupported => ErrorKind::Unsupported,
            _ => ErrorKind::Io,
        },
        private_fs::Error::UnsupportedPolicy { .. }
        | private_fs::Error::UnsupportedFilesystem { .. } => ErrorKind::Unsupported,
        private_fs::Error::InvalidRelativePath => ErrorKind::InvalidInput,
        private_fs::Error::IdentityChanged => ErrorKind::Conflict,
        private_fs::Error::AtomicCommit { source, .. }
        | private_fs::Error::Removal { source, .. } => filesystem_error_kind(source),
        private_fs::Error::WriterFailed => ErrorKind::Io,
        _ => ErrorKind::PermissionDenied,
    }
}

impl fmt::Display for DirectoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::MissingWriterLock=>"writer lock control file is missing; read-only inspection cannot establish a stable view",
            Self::InvalidLocation => "invalid storage directory location",
            Self::AlreadyExists => {
                "storage directory already exists; existing directories are not adopted"
            }
            Self::Parent(_) => {
                "storage parent must already exist and be private to the current user"
            }
            Self::Filesystem(_) => "private storage directory operation failed",
            Self::NotEmpty => {
                "new storage directory contains unexpected entries; initialization refused"
            }
            Self::Unowned => {
                "storage directory has no ownership marker; existing directories are not adopted"
            }
            Self::InvalidOwnershipMarker => "storage ownership marker is invalid or unsupported",
            Self::Publication(_) => {
                "storage initialization publication failed; inspect the directory before retrying"
            }
            Self::Io(_) => "storage control file operation failed",
            Self::Random(_) => "could not obtain operating-system randomness for store identity",
            Self::WriterBusy => {
                "storage directory already has an active writer; stop the other writer and retry"
            }
            Self::IncompleteInitialization => {
                "storage initialization is incomplete; ownership exists but the manifest is missing"
            }
            Self::Manifest(error) => return fmt::Display::fmt(error, formatter),
            Self::DirectorySync(_) => {
                "storage directory sync failed; metadata durability was not acknowledged"
            }
        })
    }
}

impl fmt::Debug for DirectoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("DirectoryError")
            .field("kind", &self.kind())
            .finish_non_exhaustive()
    }
}

impl StdError for DirectoryError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Parent(error)
            | Self::Filesystem(error)
            | Self::Publication(error)
            | Self::DirectorySync(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Random(error) => Some(error),
            Self::Manifest(error) => Some(error),
            _ => None,
        }
    }
}

impl From<DirectoryError> for Error {
    fn from(source: DirectoryError) -> Self {
        Self::with_source(source.kind(), source)
    }
}
