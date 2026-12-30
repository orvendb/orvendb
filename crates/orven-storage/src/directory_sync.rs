use crate::{AppendAllocator, DirectoryError, SegmentError, WritableStorage};

impl WritableStorage {
    pub fn sync_directory(&self) -> Result<(), DirectoryError> {
        self.counters().directory_sync(|| {
            self.verify_writer()?;
            self.root()
                .sync_all()
                .map_err(DirectoryError::DirectorySync)?;
            self.verify_writer()?;
            Ok(())
        })
    }

    pub fn sync_all(&self) -> Result<(), SegmentError> {
        self.flush_segments()?;
        self.sync_directory()?;
        Ok(())
    }
}

impl AppendAllocator<'_> {
    pub fn sync_all(&self) -> Result<(), SegmentError> {
        self.ensure_healthy()?;
        self.storage.sync_all()
    }
}
