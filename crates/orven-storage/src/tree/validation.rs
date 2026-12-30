use std::collections::{HashMap, HashSet};

use orven_core::{
    cancellation::CancellationToken,
    page::{PageId, PageReader},
};

use super::{
    InternalNode, LeafNode, LeafValue, OVERFLOW_HEADER_BYTES, OverflowDescriptor, OverflowPage,
    TraversalLimits, TreeError, TreeReader, TreeRoot, TreeStatistics, private_leaf::copy_bytes,
    walk::Fence,
};
use crate::{PAGE_HEADER_BYTES, PageType};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OverflowValidation {
    byte_length: u64,
    page_count: u32,
}
impl OverflowValidation {
    pub fn byte_length(self) -> u64 {
        self.byte_length
    }
    pub fn page_count(self) -> u32 {
        self.page_count
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TreeValidation {
    structure: StructureReport,
    overflow_pages: u64,
    overflow_values: u64,
    logical_overflow_bytes: u64,
    statistics: TreeStatistics,
}
impl TreeValidation {
    pub fn statistics(self) -> TreeStatistics {
        self.statistics
    }
    pub fn structure(self) -> StructureReport {
        self.structure
    }
    pub fn overflow_pages(self) -> u64 {
        self.overflow_pages
    }
    pub fn overflow_values(self) -> u64 {
        self.overflow_values
    }
    pub fn logical_overflow_bytes(self) -> u64 {
        self.logical_overflow_bytes
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StructureReport {
    tree_pages: u64,
    internal_pages: u64,
    leaf_pages: u64,
    logical_entries: u64,
    depth: u8,
    page_reads: u64,
}
impl StructureReport {
    pub fn tree_pages(self) -> u64 {
        self.tree_pages
    }
    pub fn internal_pages(self) -> u64 {
        self.internal_pages
    }
    pub fn leaf_pages(self) -> u64 {
        self.leaf_pages
    }
    pub fn logical_entries(self) -> u64 {
        self.logical_entries
    }
    pub fn depth(self) -> u8 {
        self.depth
    }
    pub fn page_reads(self) -> u64 {
        self.page_reads
    }
}

struct ValidationState {
    report: StructureReport,
    slots: HashMap<u64, (PageId, bool)>,
    previous_last: Option<Vec<u8>>,
    limits: TraversalLimits,
    check_overflow: bool,
    overflow_pages: u64,
    overflow_values: u64,
    logical_overflow_bytes: u64,
    chains: HashMap<PageId, OverflowValidation>,
    statistics: TreeStatistics,
}
impl ValidationState {
    fn new(root: &TreeRoot, limits: TraversalLimits, check_overflow: bool) -> Self {
        Self {
            report: StructureReport {
                depth: root.local().height(),
                ..StructureReport::default()
            },
            slots: HashMap::new(),
            previous_last: None,
            limits,
            check_overflow,
            overflow_pages: 0,
            overflow_values: 0,
            logical_overflow_bytes: 0,
            chains: HashMap::new(),
            statistics: TreeStatistics {
                depth: root.local().height(),
                page_size_bytes: root.page_size().bytes(),
                ..TreeStatistics::default()
            },
        }
    }
    fn charge(&mut self, cancel: &CancellationToken) -> Result<(), TreeError> {
        cancel.check()?;
        if self.report.page_reads >= self.limits.maximum_pages {
            return Err(TreeError::TraversalLimit);
        }
        self.report.page_reads += 1;
        Ok(())
    }
    fn track(&mut self, page: PageId, overflow: bool) -> Result<bool, TreeError> {
        if let Some((previous, previous_overflow)) = self.slots.get(&page.slot) {
            let error = if *previous != page {
                TreeError::Page(crate::PageError::IdentityMismatch)
            } else if !overflow || !previous_overflow {
                TreeError::Cycle
            } else {
                return Ok(false);
            };
            return Err(TreeError::AtPage {
                page,
                source: Box::new(error),
            });
        }
        self.slots.try_reserve(1)?;
        self.slots.insert(page.slot, (page, overflow));
        Ok(true)
    }
}

impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    fn validate_chain(
        &self,
        descriptor: OverflowDescriptor,
        state: &mut ValidationState,
        cancel: &CancellationToken,
    ) -> Result<OverflowValidation, TreeError> {
        cancel.check()?;
        descriptor.check_page_size(self.page_size)?;
        if let Some(known) = state.chains.get(&descriptor.first_page()) {
            if known.byte_length != descriptor.byte_length()
                || known.page_count != descriptor.page_count()
            {
                return Err(TreeError::AtPage {
                    page: descriptor.first_page(),
                    source: Box::new(TreeError::OverflowLengthMismatch),
                });
            }
            return Ok(*known);
        }
        let mut page = descriptor.first_page();
        let mut seen = HashSet::new();
        let mut length = 0u64;
        let maximum_chunk =
            self.page_size.bytes() - PAGE_HEADER_BYTES as u64 - OVERFLOW_HEADER_BYTES as u64;
        for index in 0..descriptor.page_count() {
            state.charge(cancel)?;
            seen.try_reserve(1)?;
            if !seen.insert(page.slot) {
                return Err(TreeError::AtPage {
                    page,
                    source: Box::new(TreeError::Cycle),
                });
            }
            let fresh = state.track(page, true)?;
            let buffer = self.read_frame(page, cancel)?;
            let next = (|| {
                if buffer.header().page_type()? != PageType::Overflow {
                    return Err(TreeError::NodeType);
                }
                let overflow = OverflowPage::decode(buffer.payload())?;
                if overflow
                    .next_page()
                    .is_some_and(|next| seen.contains(&next.slot))
                {
                    return Err(TreeError::Cycle);
                }
                length = length
                    .checked_add(overflow.chunk().len() as u64)
                    .filter(|length| *length <= descriptor.byte_length())
                    .ok_or(TreeError::OverflowLengthMismatch)?;
                let remaining = descriptor.byte_length() - length;
                let pages_left = u64::from(descriptor.page_count() - index - 1);
                if remaining < pages_left
                    || remaining > pages_left * maximum_chunk
                    || overflow.next_page().is_some() != (pages_left != 0)
                {
                    return Err(TreeError::OverflowLengthMismatch);
                }
                Ok(overflow.next_page())
            })()
            .map_err(|source| TreeError::AtPage {
                page,
                source: Box::new(source),
            })?;
            if fresh {
                state.overflow_pages += 1;
                state
                    .statistics
                    .overflow
                    .record(buffer.payload().len(), self.page_size.bytes());
            }
            if let Some(next) = next {
                page = next;
            }
        }
        if length != descriptor.byte_length() {
            return Err(TreeError::AtPage {
                page,
                source: Box::new(TreeError::OverflowLengthMismatch),
            });
        }
        let report = OverflowValidation {
            byte_length: length,
            page_count: descriptor.page_count(),
        };
        state.chains.try_reserve(1)?;
        state.chains.insert(descriptor.first_page(), report);
        Ok(report)
    }
    fn validate_node(
        &self,
        page: PageId,
        height: u8,
        fence: &Fence,
        state: &mut ValidationState,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        state.charge(cancel)?;
        state.track(page, false)?;
        let buffer = self.read_node(page, height, fence, cancel)?;
        state.report.tree_pages += 1;
        if height == 1 {
            state
                .statistics
                .leaves
                .record(buffer.payload().len(), self.page_size.bytes());
            let leaf = LeafNode::decode(buffer.payload())?;
            let first = leaf.entry(0)?.key;
            if state
                .previous_last
                .as_ref()
                .is_some_and(|previous| previous.as_slice() >= first)
            {
                return Err(TreeError::AtPage {
                    page,
                    source: Box::new(TreeError::KeyOrder),
                });
            }
            state.previous_last = Some(copy_bytes(leaf.entry(leaf.entry_count() - 1)?.key)?);
            state.report.leaf_pages += 1;
            state.report.logical_entries += leaf.entry_count() as u64;
            state.statistics.logical_entries += leaf.entry_count() as u64;
            for index in 0..leaf.entry_count() {
                match leaf.entry(index)?.value {
                    LeafValue::Inline(value) => {
                        state.statistics.inline_value_bytes += value.len() as u64
                    }
                    LeafValue::Overflow(descriptor) => {
                        state.statistics.overflow_references += 1;
                        state.statistics.overflow_value_bytes += descriptor.byte_length();
                        if state.check_overflow {
                            self.validate_chain(descriptor, state, cancel)?;
                            state.overflow_values += 1;
                            state.logical_overflow_bytes += descriptor.byte_length();
                        }
                    }
                }
            }
        } else {
            state
                .statistics
                .internal
                .record(buffer.payload().len(), self.page_size.bytes());
            let node = InternalNode::decode(buffer.payload())?;
            state.report.internal_pages += 1;
            for index in 0..=node.separator_count() {
                let child = if index == 0 {
                    node.first_child()
                } else {
                    node.separator(index - 1)?.right_child
                };
                self.validate_node(
                    child,
                    height - 1,
                    &fence.internal_child(&node, index)?,
                    state,
                    cancel,
                )?;
            }
        }
        cancel.check()?;
        Ok(())
    }

    pub fn validate_structure(
        &self,
        root: &TreeRoot,
        limits: TraversalLimits,
        cancel: &CancellationToken,
    ) -> Result<StructureReport, TreeError> {
        cancel.check()?;
        self.check_root(root)?;
        let mut state = ValidationState::new(root, limits, false);
        if let Some(page) = root.local().page_id() {
            self.validate_node(
                page,
                root.local().height(),
                &Fence::default(),
                &mut state,
                cancel,
            )
            .map_err(|source| source.with_integrity(root, Some(page)))?;
        }
        cancel.check()?;
        Ok(state.report)
    }

    pub fn validate_tree(
        &self,
        root: &TreeRoot,
        limits: TraversalLimits,
        cancel: &CancellationToken,
    ) -> Result<TreeValidation, TreeError> {
        cancel.check()?;
        self.check_root(root)?;
        let mut state = ValidationState::new(root, limits, true);
        if let Some(page) = root.local().page_id() {
            self.validate_node(
                page,
                root.local().height(),
                &Fence::default(),
                &mut state,
                cancel,
            )
            .map_err(|source| source.with_integrity(root, Some(page)))?;
        }
        cancel.check()?;
        state.statistics.page_reads = state.report.page_reads;
        Ok(TreeValidation {
            structure: state.report,
            overflow_pages: state.overflow_pages,
            overflow_values: state.overflow_values,
            logical_overflow_bytes: state.logical_overflow_bytes,
            statistics: state.statistics,
        })
    }

    pub fn validate_overflow(
        &self,
        root: &TreeRoot,
        descriptor: OverflowDescriptor,
        limits: TraversalLimits,
        cancel: &CancellationToken,
    ) -> Result<OverflowValidation, TreeError> {
        cancel.check()?;
        self.check_root(root)?;
        let mut state = ValidationState::new(root, limits, true);
        let report = self
            .validate_chain(descriptor, &mut state, cancel)
            .map_err(|source| source.with_integrity(root, Some(descriptor.first_page())))?;
        cancel.check()?;
        Ok(report)
    }
}
