use std::fmt;
use std::io::{self, Read, Write};
use std::path::Path;

use orven_core::identifier::StoreId;
use private_fs::{Durability, PrivateDir, Publication};

use crate::{
    DirectoryError, MANIFEST_BYTES, MANIFEST_FILE, Manifest, ManifestError, NewDataDirectory,
    OwnedDataDirectory, ReadOnlyDataDirectory, ReadOnlyFile, StorageConfig, WriterGuard,
};

pub struct ReadOnlyStorage {
    directory: ReadOnlyDataDirectory,
    manifest: Manifest,
}

pub struct WritableStorage {
    pub(crate) writer: WriterGuard,
    manifest: Manifest,
}

impl ReadOnlyStorage {
    pub fn open(config: &StorageConfig) -> Result<Self, DirectoryError> {
        let directory = ReadOnlyDataDirectory::open(config)?;
        let manifest = read_manifest(
            directory
                .open_file(MANIFEST_FILE)
                .map_err(missing_manifest)?,
        )?;
        verify_identity(&manifest, directory.store_id())?;
        manifest
            .check_compatibility(config)
            .map_err(DirectoryError::Manifest)?;
        directory.verify()?;
        Ok(Self {
            directory,
            manifest,
        })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn open_file(&self, name: impl AsRef<Path>) -> Result<ReadOnlyFile<'_>, DirectoryError> {
        self.directory.open_file(name)
    }
}

impl WritableStorage {
    pub fn create(config: &StorageConfig) -> Result<Self, DirectoryError> {
        let writer = NewDataDirectory::create(config)?
            .initialize()?
            .try_writer()?;
        let manifest = Manifest::new(config.page_size_candidate(), writer.store_id().clone());
        writer.verify()?;
        let mut publication = writer
            .directory()
            .root
            .atomic_with_policy(MANIFEST_FILE, Durability::Full, Publication::CreateNew)
            .map_err(DirectoryError::Filesystem)?;
        publication
            .write_all(&manifest.encode())
            .map_err(DirectoryError::Io)?;
        publication.commit().map_err(DirectoryError::Publication)?;
        writer.verify()?;
        Ok(Self { writer, manifest })
    }

    pub fn open(config: &StorageConfig) -> Result<Self, DirectoryError> {
        let directory = OwnedDataDirectory::open(config)?;
        let manifest = read_owned_manifest(&directory)?;
        manifest
            .check_compatibility(config)
            .map_err(DirectoryError::Manifest)?;
        let writer = directory.try_writer()?;
        let locked_manifest = read_owned_manifest(writer.directory())?;
        locked_manifest
            .check_compatibility(config)
            .map_err(DirectoryError::Manifest)?;
        if locked_manifest != manifest {
            return Err(DirectoryError::Manifest(ManifestError::ChangedDuringOpen));
        }
        writer.verify()?;
        Ok(Self { writer, manifest })
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn verify(&self) -> Result<(), DirectoryError> {
        self.writer.verify()?;
        if read_owned_manifest(self.writer.directory())? != self.manifest {
            return Err(DirectoryError::Manifest(ManifestError::ChangedDuringOpen));
        }
        Ok(())
    }
}

fn read_owned_manifest(directory: &OwnedDataDirectory) -> Result<Manifest, DirectoryError> {
    let manifest = read_manifest(open_manifest(&directory.root)?)?;
    verify_identity(&manifest, directory.store_id())?;
    directory.verify_ownership()?;
    Ok(manifest)
}

fn open_manifest(root: &PrivateDir) -> Result<private_fs::PrivateFile, DirectoryError> {
    root.open_file(MANIFEST_FILE)
        .map_err(DirectoryError::Filesystem)
        .map_err(missing_manifest)
}

fn missing_manifest(error: DirectoryError) -> DirectoryError {
    if error.kind() == orven_core::ErrorKind::NotFound {
        DirectoryError::IncompleteInitialization
    } else {
        error
    }
}

fn read_manifest(mut file: impl Read) -> Result<Manifest, DirectoryError> {
    let mut bytes = [0; MANIFEST_BYTES];
    file.read_exact(&mut bytes).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            DirectoryError::Manifest(ManifestError::InvalidLength)
        } else {
            DirectoryError::Io(error)
        }
    })?;
    let mut extra = [0; 1];
    loop {
        match file.read(&mut extra) {
            Ok(0) => break,
            Ok(_) => return Err(DirectoryError::Manifest(ManifestError::InvalidLength)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(DirectoryError::Io(error)),
        }
    }
    Manifest::decode(&bytes).map_err(DirectoryError::Manifest)
}

fn verify_identity(manifest: &Manifest, store_id: &StoreId) -> Result<(), DirectoryError> {
    if manifest.store_id() != store_id {
        return Err(DirectoryError::Manifest(
            ManifestError::StoreIdentityMismatch,
        ));
    }
    Ok(())
}

impl fmt::Debug for ReadOnlyStorage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReadOnlyStorage")
            .field("manifest", &self.manifest)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for WritableStorage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WritableStorage")
            .field("manifest", &self.manifest)
            .finish_non_exhaustive()
    }
}
