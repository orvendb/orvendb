use std::collections::HashSet;

use orven_core::{cancellation::CancellationToken, page::PageId};

use crate::{AppendAllocator, SegmentError, tree::TreeRoot};

pub struct PersistedPages {
    context: TreeRoot,
    count: usize,
}
impl PersistedPages {
    pub fn context(&self) -> &TreeRoot {
        &self.context
    }
    pub fn page_count(&self) -> usize {
        self.count
    }
}
impl AppendAllocator<'_> {
    pub fn seal_pages(&self, pages: &[PageId]) -> Result<(), SegmentError> {
        let state = self
            .state
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        if state.poisoned || state.maintenance {
            return Err(SegmentError::AllocatorPoisoned);
        }
        let mut protected = self
            .protected
            .lock()
            .map_err(|_| SegmentError::AllocatorPoisoned)?;
        for page in pages {
            if page.slot >= state.next_slot || page.generation > state.last_generation {
                return Err(SegmentError::InvalidAllocatorState);
            }
        }
        for page in pages {
            protected.remove(page);
        }
        Ok(())
    }
    pub fn persist_prepared_pages(
        &self,
        context: &TreeRoot,
        pages: &[PageId],
        cancel: &CancellationToken,
    ) -> Result<PersistedPages, orven_core::Error> {
        cancel.check()?;
        self.ensure_healthy()?;
        if context.store_id() != self.storage.manifest().store_id()
            || context.page_size() != self.layout.page_size()
        {
            return Err(orven_core::Error::new(
                orven_core::ErrorKind::PermissionDenied,
            ));
        }
        if pages.is_empty() || pages.len() > 65536 {
            return Err(SegmentError::Capacity.into());
        }
        self.seal_pages(pages)?;
        let mut slots = HashSet::new();
        slots.try_reserve(pages.len()).map_err(|error| {
            orven_core::Error::with_source(orven_core::ErrorKind::ResourceExhausted, error)
        })?;
        for page in pages {
            cancel.check()?;
            if !slots.insert(page.slot) {
                return Err(SegmentError::InvalidAllocatorState.into());
            }
            self.storage.read_page(self.layout, *page)?;
        }
        self.sync_all()?;
        cancel.check()?;
        Ok(PersistedPages {
            context: context.clone(),
            count: pages.len(),
        })
    }
}
