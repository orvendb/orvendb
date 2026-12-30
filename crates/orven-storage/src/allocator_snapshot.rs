use std::num::NonZeroU64;

use crate::{AppendAllocator, MAX_PAGE_SLOT, SegmentError};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AllocatorSnapshot {
    next_slot: u64,
    last_generation: NonZeroU64,
}
impl AllocatorSnapshot {
    pub fn from_parts(next_slot: u64, last_generation: NonZeroU64) -> Result<Self, SegmentError> {
        if next_slot > MAX_PAGE_SLOT + 1 {
            return Err(SegmentError::InvalidAllocatorState);
        }
        Ok(Self {
            next_slot,
            last_generation,
        })
    }
    pub fn next_slot(self) -> u64 {
        self.next_slot
    }
    pub fn last_generation(self) -> NonZeroU64 {
        self.last_generation
    }
}
impl AppendAllocator<'_> {
    pub fn store_id(&self) -> &orven_core::identifier::StoreId {
        self.storage.manifest().store_id()
    }
    pub fn snapshot(&self) -> Result<AllocatorSnapshot, SegmentError> {
        self.snapshot_state()
    }
}
