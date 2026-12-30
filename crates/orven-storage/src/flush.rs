use private_fs::{FileAccess, OpenOptions};

use crate::{
    AllocationOwner, AppendAllocator, DirectoryError, PrivateAllocation, SegmentError, SegmentId,
    WritableStorage,
};

impl WritableStorage {
    pub fn flush_segments(&self) -> Result<(), SegmentError> {
        self.verify()?;
        let mut failure = None;
        for entry in self.root().entries().map_err(DirectoryError::Filesystem)? {
            let Some(name) = entry.to_str() else {
                if failure.is_none() {
                    failure = Some(SegmentError::InvalidName);
                }
                continue;
            };
            if !name.starts_with("segment-") {
                continue;
            }
            let id = match SegmentId::parse_file_name(name) {
                Ok(id) => id,
                Err(error) => {
                    if failure.is_none() {
                        failure = Some(error);
                    }
                    continue;
                }
            };
            let result = (|| {
                let file = self
                    .root()
                    .open_file_with(
                        name,
                        OpenOptions {
                            access: FileAccess::ReadWrite,
                            ..OpenOptions::default()
                        },
                    )
                    .map_err(DirectoryError::Filesystem)?;
                let length = crate::file_io::duplicate_file(&file)?.metadata()?.len();
                if length == 0
                    || length > 1_073_741_824
                    || !length.is_multiple_of(u64::from(self.manifest().page_size_bytes()))
                {
                    return Err(SegmentError::InvalidLength);
                }
                file.sync_all().map_err(DirectoryError::Filesystem)?;
                Ok(())
            })();
            if let Err(source) = result
                && failure.is_none()
            {
                failure = Some(SegmentError::FlushFailed {
                    segment: id,
                    source: Box::new(source),
                });
            }
        }
        self.verify()?;
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl AppendAllocator<'_> {
    pub fn flush_pages(&self) -> Result<(), SegmentError> {
        self.storage.flush_segments()
    }
}

impl PrivateAllocation<'_, '_> {
    pub fn sync_all(&mut self, owner: &AllocationOwner) -> Result<(), SegmentError> {
        self.sync_private(owner)
    }
}
