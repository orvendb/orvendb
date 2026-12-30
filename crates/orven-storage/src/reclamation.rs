use std::io::{self, Read};

use orven_core::{cancellation::CancellationToken, identifier::TransactionId, page::PageId};

use crate::{
    AllocatorSnapshot, AppendAllocator, PAGE_HEADER_BYTES, PageHeader, PageReadBuffer, SegmentError,
};

pub struct AllocationBarrier<'a, 'store> {
    pub(crate) allocator: &'a AppendAllocator<'store>,
    pub(crate) watermark: AllocatorSnapshot,
}
impl<'store> AppendAllocator<'store> {
    pub fn allocation_barrier(&self) -> Result<AllocationBarrier<'_, 'store>, SegmentError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned || state.maintenance {
            return Err(SegmentError::AllocatorPoisoned);
        }
        let watermark = AllocatorSnapshot::from_parts(state.next_slot, state.last_generation)?;
        state.maintenance = true;
        Ok(AllocationBarrier {
            allocator: self,
            watermark,
        })
    }
}
impl AllocationBarrier<'_, '_> {
    pub fn watermark(&self) -> AllocatorSnapshot {
        self.watermark
    }
    pub fn inspect_slot(
        &self,
        slot: u64,
        cancel: &CancellationToken,
    ) -> Result<Option<PageId>, orven_core::Error> {
        cancel.check()?;
        if slot >= self.watermark.next_slot() {
            return Err(SegmentError::InvalidAllocatorState.into());
        }
        let id = PageId {
            slot,
            generation: self.watermark.last_generation(),
        };
        let (segment, index) = self.allocator.layout.page_location(id)?;
        let mut file =
            self.allocator
                .storage
                .open_segment_file(self.allocator.layout, segment, false)?;
        let range = crate::checked_page_range(
            index,
            self.allocator.layout.page_size(),
            self.allocator.layout.segment_bytes(),
        )?;
        crate::file_io::seek_to(&mut file, range.start)?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(self.allocator.layout.page_size().bytes() as usize)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        bytes.resize(self.allocator.layout.page_size().bytes() as usize, 0);
        crate::io_counters::MeasuredIo::new(&mut file, self.allocator.storage.counters())
            .read_exact(&mut bytes)?;
        if bytes.iter().all(|byte| *byte == 0) {
            return Ok(None);
        }
        let header = PageHeader::decode(
            bytes
                .get(..PAGE_HEADER_BYTES)
                .ok_or(crate::PageError::InvalidHeader)?,
        )?;
        if header.id().slot != slot || header.id().generation > self.watermark.last_generation() {
            return Err(SegmentError::InvalidAllocatorState.into());
        }
        PageReadBuffer::decode(bytes, self.allocator.layout.page_size(), header.id())?;
        cancel.check()?;
        Ok(Some(header.id()))
    }
    pub fn retire_private(
        &self,
        transaction: &TransactionId,
        page: PageId,
        cancel: &CancellationToken,
    ) -> Result<bool, orven_core::Error> {
        cancel.check()?;
        if page.generation > self.watermark.last_generation() {
            return Err(SegmentError::InvalidAllocatorState.into());
        }
        let observed = self.inspect_slot(page.slot, cancel)?;
        if observed.is_some_and(|id| id != page) {
            return Ok(false);
        }
        let mut state = self
            .allocator
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned || !state.maintenance {
            return Err(SegmentError::AllocatorPoisoned.into());
        }
        let mut protected = self
            .allocator
            .protected
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if protected
            .iter()
            .any(|(id, owner)| id.slot == page.slot && (*id != page || owner != transaction))
        {
            return Ok(false);
        }
        let mut free = self
            .allocator
            .free_slots
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        let position = match free.binary_search_by_key(&page.slot, |id| id.slot) {
            Ok(_) => return Ok(false),
            Err(position) => position,
        };
        if free.len() >= crate::free_list::MAX_FREE_PAGES {
            return Err(SegmentError::Capacity.into());
        }
        free.try_reserve(1)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        free.insert(position, page);
        state.poisoned = true;
        crate::free_list::save(self.allocator.storage, self.allocator.layout, *state, &free)?;
        state.poisoned = false;
        protected.remove(&page);
        Ok(true)
    }
    pub fn retire_unreachable(
        &self,
        slot: u64,
        cancel: &CancellationToken,
    ) -> Result<bool, orven_core::Error> {
        cancel.check()?;
        let page = self.inspect_slot(slot, cancel)?.unwrap_or(PageId {
            slot,
            generation: self.watermark.last_generation(),
        });
        let mut state = self
            .allocator
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned || !state.maintenance {
            return Err(SegmentError::AllocatorPoisoned.into());
        }
        let protected = self
            .allocator
            .protected
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if protected.keys().any(|id| id.slot == slot) {
            return Ok(false);
        }
        let mut free = self
            .allocator
            .free_slots
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        let position = match free.binary_search_by_key(&slot, |id| id.slot) {
            Ok(_) => return Ok(false),
            Err(position) => position,
        };
        if free.len() >= crate::free_list::MAX_FREE_PAGES {
            return Err(SegmentError::Capacity.into());
        }
        free.try_reserve(1)
            .map_err(|error| io::Error::new(io::ErrorKind::OutOfMemory, error))?;
        free.insert(position, page);
        state.poisoned = true;
        crate::free_list::save(self.allocator.storage, self.allocator.layout, *state, &free)?;
        state.poisoned = false;
        Ok(true)
    }
}
impl Drop for AllocationBarrier<'_, '_> {
    fn drop(&mut self) {
        match self.allocator.state.lock() {
            Ok(mut state) => {
                if !state.maintenance {
                    state.poisoned = true;
                }
                state.maintenance = false;
            }
            Err(poisoned) => poisoned.into_inner().poisoned = true,
        }
    }
}
