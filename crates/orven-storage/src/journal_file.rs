use std::{
    fmt,
    fs::{File, TryLockError},
    io::{self, Read, Seek, SeekFrom, Write},
};

use private_fs::{FileAccess, FileCreation, OpenOptions, PrivateFile};

use crate::{AppendAllocator, DirectoryError, WritableStorage};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct JournalId([u8; 16]);
impl JournalId {
    pub fn parse_file_name(name: &str) -> Result<Self, crate::SegmentError> {
        let value = name
            .strip_prefix("journal-")
            .and_then(|value| value.strip_suffix(".orv"))
            .ok_or(crate::SegmentError::InvalidName)?;
        if value.len() != 32
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(crate::SegmentError::InvalidName);
        }
        let value =
            u128::from_str_radix(value, 16).map_err(|_| crate::SegmentError::InvalidName)?;
        Ok(Self(value.to_be_bytes()))
    }
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }
    pub fn to_bytes(self) -> [u8; 16] {
        self.0
    }
    pub fn file_name(self) -> String {
        format!("journal-{:032x}.orv", u128::from_be_bytes(self.0))
    }
}
impl fmt::Display for JournalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", u128::from_be_bytes(self.0))
    }
}

pub struct JournalFile<'store> {
    storage: &'store WritableStorage,
    file: PrivateFile,
    lock: File,
    id: JournalId,
}

impl<'store> AppendAllocator<'store> {
    pub fn create_journal(&self) -> Result<JournalFile<'store>, DirectoryError> {
        let state = self.state.lock().map_err(|_| DirectoryError::WriterBusy)?;
        if state.maintenance || state.poisoned {
            return Err(DirectoryError::WriterBusy);
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|error| DirectoryError::Io(io::Error::other(error)))?;
        let result = JournalFile::acquire(self.storage, JournalId(bytes), FileCreation::CreateNew);
        drop(state);
        result
    }
    pub fn open_journal(&self, id: JournalId) -> Result<JournalFile<'store>, DirectoryError> {
        JournalFile::acquire(self.storage, id, FileCreation::Existing)
    }
}
impl<'store> JournalFile<'store> {
    pub fn remove_retired(self) -> Result<(), DirectoryError> {
        self.verify()?;
        let Self {
            storage,
            file,
            lock,
            id,
        } = self;
        drop(lock);
        drop(file);
        storage
            .root()
            .remove_file(id.file_name(), private_fs::Durability::Full)
            .map_err(DirectoryError::Filesystem)?;
        storage.verify()
    }
    pub fn truncate_tail(&mut self, length: u64) -> Result<(), DirectoryError> {
        self.verify()?;
        if crate::file_io::duplicate_file(&self.file)
            .map_err(DirectoryError::Io)?
            .metadata()
            .map_err(DirectoryError::Io)?
            .len()
            < length
        {
            return Err(DirectoryError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "journal truncation cannot extend a stream",
            )));
        }
        self.file
            .set_len(length)
            .map_err(DirectoryError::Filesystem)?;
        self.sync_all()
    }
    fn acquire(
        storage: &'store WritableStorage,
        id: JournalId,
        creation: FileCreation,
    ) -> Result<Self, DirectoryError> {
        storage.verify()?;
        let file = storage
            .root()
            .open_file_with(
                id.file_name(),
                OpenOptions {
                    access: FileAccess::ReadWrite,
                    creation,
                    ..OpenOptions::default()
                },
            )
            .map_err(DirectoryError::Filesystem)?;
        let lock = crate::file_io::duplicate_file(&file).map_err(DirectoryError::Io)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(DirectoryError::WriterBusy),
            Err(TryLockError::Error(error)) => return Err(DirectoryError::Io(error)),
        }
        let handle = Self {
            storage,
            file,
            lock,
            id,
        };
        handle.verify()?;
        Ok(handle)
    }
    pub fn id(&self) -> JournalId {
        self.id
    }
    pub fn store_id(&self) -> &orven_core::identifier::StoreId {
        self.storage.manifest().store_id()
    }
    pub fn page_size_bytes(&self) -> u32 {
        self.storage.manifest().page_size_bytes()
    }
    pub fn verify(&self) -> Result<(), DirectoryError> {
        self.storage.verify()?;
        self.file.verify().map_err(DirectoryError::Filesystem)
    }
    pub fn sync_all(&self) -> Result<(), DirectoryError> {
        self.verify()?;
        self.storage.counters().sync_file(&self.file)?;
        self.storage.sync_directory()?;
        self.verify()
    }
    pub fn close(self) -> Result<(), DirectoryError> {
        self.sync_all()?;
        self.lock.unlock().map_err(DirectoryError::Io)?;
        Ok(())
    }
}
impl Read for JournalFile<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        crate::io_counters::MeasuredIo::new(&mut self.file, self.storage.counters()).read(bytes)
    }
}
impl Write for JournalFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        crate::io_counters::MeasuredIo::new(&mut self.file, self.storage.counters()).write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
impl Seek for JournalFile<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        self.file.seek(position)
    }
}
