use std::io::{self, Read, Write};

use private_fs::{Durability, Publication};

use crate::{AppendAllocator, DirectoryError, JournalId, SegmentError, WritableStorage};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ControlFile {
    Checkpoint { anchor: JournalId, slot: u8 },
    FreeList,
    SweepProgress,
}
impl ControlFile {
    pub fn file_name(self) -> Result<String, SegmentError> {
        match self {
            Self::Checkpoint { anchor, slot } if slot < 2 => {
                Ok(format!("checkpoint-{anchor}-{slot}.orv"))
            }
            Self::Checkpoint { .. } => Err(SegmentError::InvalidName),
            Self::FreeList => Ok(".orvendb-free-list".into()),
            Self::SweepProgress => Ok(".orvendb-sweep".into()),
        }
    }
    pub fn parse_file_name(name: &str) -> Result<Option<Self>, SegmentError> {
        match name {
            ".orvendb-free-list" => return Ok(Some(Self::FreeList)),
            ".orvendb-sweep" => return Ok(Some(Self::SweepProgress)),
            _ => {}
        }
        if !name.starts_with("checkpoint-") {
            return Ok(None);
        }
        let value = name
            .strip_prefix("checkpoint-")
            .and_then(|name| name.strip_suffix(".orv"))
            .ok_or(SegmentError::InvalidName)?;
        let (anchor, slot) = value.rsplit_once('-').ok_or(SegmentError::InvalidName)?;
        let slot = match slot {
            "0" => 0,
            "1" => 1,
            _ => return Err(SegmentError::InvalidName),
        };
        let anchor = JournalId::parse_file_name(&format!("journal-{anchor}.orv"))?;
        Ok(Some(Self::Checkpoint { anchor, slot }))
    }
}

#[derive(Clone, Copy)]
pub struct ControlStore<'store> {
    pub(crate) storage: &'store WritableStorage,
}
impl<'store> AppendAllocator<'store> {
    pub fn control_store(&self) -> ControlStore<'store> {
        ControlStore {
            storage: self.storage,
        }
    }
}
impl ControlStore<'_> {
    pub fn inventory(&self) -> Result<(Vec<JournalId>, Vec<ControlFile>), orven_core::Error> {
        self.storage.verify()?;
        let mut journals = Vec::new();
        let mut controls = Vec::new();
        for entry in self
            .storage
            .root()
            .entries()
            .map_err(DirectoryError::Filesystem)?
        {
            let name = entry.to_str().ok_or(SegmentError::InvalidName)?;
            if journals.len() + controls.len() >= 65_536 {
                return Err(SegmentError::Capacity.into());
            }
            if name.starts_with("journal-") {
                journals
                    .try_reserve(1)
                    .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                journals.push(JournalId::parse_file_name(name)?);
            } else if let Some(control) = ControlFile::parse_file_name(name)? {
                controls
                    .try_reserve(1)
                    .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
                controls.push(control);
            }
        }
        self.storage.verify()?;
        Ok((journals, controls))
    }
    pub fn store_id(&self) -> &orven_core::identifier::StoreId {
        self.storage.manifest().store_id()
    }
    pub fn read(
        &self,
        name: ControlFile,
        maximum_bytes: usize,
    ) -> Result<Option<Vec<u8>>, orven_core::Error> {
        if maximum_bytes == 0 || maximum_bytes > 16_777_216 {
            return Err(orven_core::Error::new(orven_core::ErrorKind::InvalidInput));
        }
        self.storage.verify()?;
        let file = match self.storage.root().open_file(name.file_name()?) {
            Ok(file) => file,
            Err(private_fs::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(DirectoryError::Filesystem(error).into()),
        };
        let length = crate::file_io::duplicate_file(&file)?.metadata()?.len();
        if length > maximum_bytes as u64 {
            return Err(orven_core::Error::new(
                orven_core::ErrorKind::ResourceExhausted,
            ));
        }
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(length as usize + 1)
            .map_err(|error| {
                orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
            })?;
        file.take(maximum_bytes as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() != length as usize {
            return Err(orven_core::Error::new(orven_core::ErrorKind::Corruption));
        }
        self.storage.verify()?;
        Ok(Some(bytes))
    }
    pub fn write_new(&self, name: ControlFile, bytes: &[u8]) -> Result<(), orven_core::Error> {
        self.write(name, bytes, Publication::CreateNew)
    }
    pub fn replace(&self, name: ControlFile, bytes: &[u8]) -> Result<(), orven_core::Error> {
        self.write(name, bytes, Publication::Replace)
    }
    fn write(
        &self,
        name: ControlFile,
        bytes: &[u8],
        policy: Publication,
    ) -> Result<(), orven_core::Error> {
        if bytes.len() > 16_777_216 {
            return Err(orven_core::Error::new(
                orven_core::ErrorKind::ResourceExhausted,
            ));
        }
        self.storage.verify()?;
        let mut file = self
            .storage
            .root()
            .atomic_with_policy(name.file_name()?, Durability::Full, policy)
            .map_err(DirectoryError::Filesystem)?;
        file.write_all(bytes)?;
        file.commit().map_err(DirectoryError::Publication)?;
        self.storage.verify()?;
        Ok(())
    }
}
