use orven_core::{cancellation::CancellationToken, page::PageReader};

use super::{
    LeafValue, MAX_OVERFLOW_BYTES, MAX_OVERFLOW_PAGES, OVERFLOW_HEADER_BYTES, OverflowDescriptor,
    OverflowPage, TreeEdit, TreeError, TreeRoot,
    freeze::{discard, segment_error, write_frozen},
};
use crate::{AllocationOwner, AppendAllocator, PAGE_HEADER_BYTES, PageType};

#[derive(Clone, Copy, Debug)]
pub struct OverflowWriteLimits {
    maximum_bytes: u64,
    maximum_pages: u32,
}
impl OverflowWriteLimits {
    pub fn new(maximum_bytes: u64, maximum_pages: u32) -> Result<Self, TreeError> {
        if maximum_bytes == 0
            || maximum_bytes > MAX_OVERFLOW_BYTES
            || maximum_pages == 0
            || maximum_pages > MAX_OVERFLOW_PAGES
        {
            return Err(TreeError::InvalidLimits);
        }
        Ok(Self {
            maximum_bytes,
            maximum_pages,
        })
    }
}

pub struct FrozenOverflow {
    allocations: Vec<orven_core::page::PageId>,
    context: TreeRoot,
    owner: AllocationOwner,
    descriptor: OverflowDescriptor,
}
impl FrozenOverflow {
    pub fn allocated_pages(&self) -> &[orven_core::page::PageId] {
        &self.allocations
    }
    pub fn descriptor(&self) -> OverflowDescriptor {
        self.descriptor
    }
    pub fn owner(&self) -> &AllocationOwner {
        &self.owner
    }

    pub fn create(
        context: &TreeRoot,
        owner: AllocationOwner,
        bytes: &[u8],
        limits: OverflowWriteLimits,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<Self, TreeError> {
        cancel.check()?;
        if allocator.storage.manifest().store_id() != context.store_id()
            || &owner.scope.database != context.database()
        {
            return Err(TreeError::StoreMismatch);
        }
        if allocator.layout.page_size() != context.page_size() {
            return Err(TreeError::GeometryMismatch);
        }
        let chunk_bytes =
            context.page_size().bytes() as usize - PAGE_HEADER_BYTES - OVERFLOW_HEADER_BYTES;
        let count = bytes.len().div_ceil(chunk_bytes);
        if bytes.is_empty() {
            return Err(TreeError::InvalidOverflowChunk);
        }
        if bytes.len() as u64 > limits.maximum_bytes || count > limits.maximum_pages as usize {
            return Err(TreeError::OverflowLimit);
        }
        let mut allocations = Vec::new();
        allocations.try_reserve_exact(count)?;
        let result = (|| {
            let mut next = None;
            for chunk in bytes.chunks(chunk_bytes).rev() {
                let payload = OverflowPage::encode(chunk, next, context.page_size())?;
                next = Some(write_frozen(
                    allocator,
                    &owner,
                    &mut allocations,
                    PageType::Overflow,
                    &payload,
                    cancel,
                )?);
            }
            let descriptor = OverflowDescriptor::new(
                next.ok_or(TreeError::InvalidOverflowChunk)?,
                bytes.len() as u64,
                count as u32,
            )?;
            allocator.sync_all().map_err(segment_error)?;
            cancel.check()?;
            Ok(descriptor)
        })();
        match result {
            Ok(descriptor) => Ok(Self {
                allocations: allocations
                    .iter()
                    .map(crate::PrivateAllocation::page_id)
                    .collect(),
                context: context.clone(),
                owner,
                descriptor,
            }),
            Err(error) => Err(discard(allocations, error)),
        }
    }
}

impl<R: PageReader + ?Sized> TreeEdit<'_, '_, R> {
    fn check_overflow(&self, overflow: &FrozenOverflow) -> Result<(), TreeError> {
        if overflow.context.store_id() != self.base.store_id()
            || overflow.context.database() != self.base.database()
            || overflow.owner != self.owner
        {
            return Err(TreeError::StoreMismatch);
        }
        if overflow.context.page_size() != self.base.page_size() {
            return Err(TreeError::GeometryMismatch);
        }
        Ok(())
    }
    pub fn insert_overflow(
        &mut self,
        key: &[u8],
        overflow: &FrozenOverflow,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        self.check_overflow(overflow)?;
        self.insert(key, LeafValue::Overflow(overflow.descriptor), cancel)
    }
    pub fn replace_overflow(
        &mut self,
        key: &[u8],
        overflow: &FrozenOverflow,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        self.check_overflow(overflow)?;
        self.replace(key, LeafValue::Overflow(overflow.descriptor), cancel)
    }
}
