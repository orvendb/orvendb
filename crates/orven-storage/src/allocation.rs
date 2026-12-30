use std::fmt;

use orven_core::identifier::TransactionId;
use orven_core::page::PageId;
use orven_core::scope::BranchScope;

use crate::{AppendAllocator, SegmentError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AllocationOwner {
    pub transaction: TransactionId,
    pub scope: BranchScope,
}

#[must_use = "retain private allocations until handoff or explicitly abort them"]
pub struct PrivateAllocation<'allocator, 'store> {
    allocator: &'allocator AppendAllocator<'store>,
    page: PageId,
    owner: AllocationOwner,
    failed: bool,
}

impl<'store> AppendAllocator<'store> {
    pub fn reserve_for(
        &self,
        owner: AllocationOwner,
    ) -> Result<PrivateAllocation<'_, 'store>, SegmentError> {
        let page = self.reserve_id(&owner)?;
        Ok(PrivateAllocation {
            allocator: self,
            page,
            owner,
            failed: false,
        })
    }

    pub fn validate_allocation(
        &self,
        allocation: &PrivateAllocation<'_, '_>,
        owner: &AllocationOwner,
    ) -> Result<(), SegmentError> {
        if !std::ptr::eq(self, allocation.allocator) || &allocation.owner != owner {
            return Err(SegmentError::AllocationOwnerMismatch);
        }
        Ok(())
    }
}

impl PrivateAllocation<'_, '_> {
    pub fn sync_all(&mut self, owner: &AllocationOwner) -> Result<(), SegmentError> {
        self.allocator.ensure_healthy()?;
        if self.failed {
            return Err(SegmentError::AllocationFailed);
        }
        self.allocator.validate_allocation(self, owner)?;
        let (segment, _) = self.allocator.layout.page_location(self.page)?;
        let result = self
            .allocator
            .storage
            .open_segment_file(self.allocator.layout, segment, true)
            .and_then(|file| {
                self.allocator
                    .storage
                    .counters()
                    .sync_file(&file)
                    .map_err(SegmentError::from)
            });
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn write(
        &mut self,
        owner: &AllocationOwner,
        page: &crate::PageWriteBuffer,
    ) -> Result<(), SegmentError> {
        if self.failed {
            return Err(SegmentError::AllocationFailed);
        }
        self.allocator.validate_allocation(self, owner)?;
        if page.header().id() != self.page || page.page_size() != self.allocator.layout.page_size()
        {
            return Err(SegmentError::AllocationPageMismatch);
        }
        let result = self.allocator.write_private_page(self.page, page);
        if result.is_err() {
            self.failed = true;
        }
        result
    }

    pub fn abort(self) -> Result<(), SegmentError> {
        self.allocator.recycle_allocation(self.page)
    }

    pub fn page_id(&self) -> PageId {
        self.page
    }
    pub fn owner(&self) -> &AllocationOwner {
        &self.owner
    }
}

impl fmt::Debug for PrivateAllocation<'_, '_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateAllocation")
            .field("page", &self.page)
            .field("owner", &self.owner)
            .finish_non_exhaustive()
    }
}
