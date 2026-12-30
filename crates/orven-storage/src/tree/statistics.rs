use super::{TraversalLimits, TreeError, TreeReader, TreeRoot};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PageOccupancy {
    pages: u64,
    used_payload_bytes: u64,
    capacity_payload_bytes: u64,
    minimum_payload_bytes: u32,
    maximum_payload_bytes: u32,
}
impl PageOccupancy {
    pub fn pages(self) -> u64 {
        self.pages
    }
    pub fn used_payload_bytes(self) -> u64 {
        self.used_payload_bytes
    }
    pub fn capacity_payload_bytes(self) -> u64 {
        self.capacity_payload_bytes
    }
    pub fn minimum_payload_bytes(self) -> Option<u32> {
        if self.pages == 0 {
            None
        } else {
            Some(self.minimum_payload_bytes)
        }
    }
    pub fn maximum_payload_bytes(self) -> Option<u32> {
        if self.pages == 0 {
            None
        } else {
            Some(self.maximum_payload_bytes)
        }
    }
    pub fn fill_ratio(self) -> Option<f64> {
        if self.capacity_payload_bytes == 0 {
            None
        } else {
            Some(self.used_payload_bytes as f64 / self.capacity_payload_bytes as f64)
        }
    }
    pub(crate) fn record(&mut self, payload_bytes: usize, page_bytes: u64) {
        let payload_bytes = payload_bytes as u32;
        if self.pages == 0 {
            self.minimum_payload_bytes = payload_bytes;
        } else {
            self.minimum_payload_bytes = self.minimum_payload_bytes.min(payload_bytes);
        }
        self.maximum_payload_bytes = self.maximum_payload_bytes.max(payload_bytes);
        self.pages += 1;
        self.used_payload_bytes += u64::from(payload_bytes);
        self.capacity_payload_bytes += page_bytes - crate::PAGE_HEADER_BYTES as u64;
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TreeStatistics {
    pub(crate) depth: u8,
    pub(crate) page_size_bytes: u64,
    pub(crate) logical_entries: u64,
    pub(crate) inline_value_bytes: u64,
    pub(crate) overflow_value_bytes: u64,
    pub(crate) overflow_references: u64,
    pub(crate) page_reads: u64,
    pub(crate) internal: PageOccupancy,
    pub(crate) leaves: PageOccupancy,
    pub(crate) overflow: PageOccupancy,
}
impl TreeStatistics {
    pub fn depth(self) -> u8 {
        self.depth
    }
    pub fn logical_entries(self) -> u64 {
        self.logical_entries
    }
    pub fn inline_value_bytes(self) -> u64 {
        self.inline_value_bytes
    }
    pub fn overflow_value_bytes(self) -> u64 {
        self.overflow_value_bytes
    }
    pub fn overflow_references(self) -> u64 {
        self.overflow_references
    }
    pub fn logical_value_bytes(self) -> u64 {
        self.inline_value_bytes + self.overflow_value_bytes
    }
    pub fn page_reads(self) -> u64 {
        self.page_reads
    }
    pub fn internal(self) -> PageOccupancy {
        self.internal
    }
    pub fn leaves(self) -> PageOccupancy {
        self.leaves
    }
    pub fn overflow(self) -> PageOccupancy {
        self.overflow
    }
    pub fn tree_pages(self) -> u64 {
        self.internal.pages + self.leaves.pages
    }
    pub fn physical_pages(self) -> u64 {
        self.tree_pages() + self.overflow.pages
    }
    pub fn physical_bytes(self) -> u64 {
        self.physical_pages() * self.page_size_bytes
    }
}

impl<R: orven_core::page::PageReader + ?Sized> TreeReader<'_, R> {
    pub fn tree_statistics(
        &self,
        root: &TreeRoot,
        limits: TraversalLimits,
        cancel: &orven_core::cancellation::CancellationToken,
    ) -> Result<TreeStatistics, TreeError> {
        self.validate_tree(root, limits, cancel)
            .map(|validation| validation.statistics())
    }
}
