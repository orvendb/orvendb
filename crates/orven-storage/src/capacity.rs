use private_fs::PrivateFile;

use crate::{DirectoryError, SegmentError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AllocationLimits {
    maximum_segment_bytes: u64,
}

impl AllocationLimits {
    pub fn new(maximum_segment_bytes: u64) -> Self {
        Self {
            maximum_segment_bytes,
        }
    }
    pub fn maximum_segment_bytes(self) -> u64 {
        self.maximum_segment_bytes
    }

    pub(crate) fn check(self, current: u64, additional: u64) -> Result<(), SegmentError> {
        current
            .checked_add(additional)
            .filter(|total| *total <= self.maximum_segment_bytes)
            .ok_or(SegmentError::Capacity)?;
        Ok(())
    }
}

pub(crate) fn reserve_disk_space(file: &PrivateFile, length: u64) -> Result<(), SegmentError> {
    file.verify().map_err(DirectoryError::Filesystem)?;
    let native = crate::file_io::duplicate_file(file)?;
    fs4::FileExt::allocate(&native, length)?;
    file.verify().map_err(DirectoryError::Filesystem)?;
    Ok(())
}
