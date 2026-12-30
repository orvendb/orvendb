use std::collections::HashSet;

use orven_core::{
    cancellation::CancellationToken,
    page::{PageId, PageReader},
};

use super::{
    InternalNode, LeafNode, LeafValue, OVERFLOW_HEADER_BYTES, OverflowDescriptor, OverflowPage,
    TraversalLimits, TreeError, TreeReader, TreeRoot, private_leaf::copy_bytes, walk::Fence,
};
use crate::{PAGE_HEADER_BYTES, PageType};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PageSharing {
    pub left_tree_pages: u64,
    pub right_tree_pages: u64,
    pub shared_tree_pages: u64,
    pub left_overflow_pages: u64,
    pub right_overflow_pages: u64,
    pub shared_overflow_pages: u64,
}
impl PageSharing {
    pub fn left_only_pages(self) -> u64 {
        self.left_tree_pages + self.left_overflow_pages
            - self.shared_tree_pages
            - self.shared_overflow_pages
    }
    pub fn right_only_pages(self) -> u64 {
        self.right_tree_pages + self.right_overflow_pages
            - self.shared_tree_pages
            - self.shared_overflow_pages
    }
}

#[derive(Default)]
struct PageSet {
    tree: HashSet<PageId>,
    overflow: HashSet<PageId>,
}
struct Visit {
    page: PageId,
    height: u8,
    fence: Fence,
}

fn charge(reads: &mut u64, limits: TraversalLimits) -> Result<(), TreeError> {
    if *reads >= limits.maximum_pages {
        return Err(TreeError::TraversalLimit);
    }
    *reads += 1;
    Ok(())
}

impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    fn collect_overflow(
        &self,
        descriptor: OverflowDescriptor,
        set: &mut PageSet,
        reads: &mut u64,
        limits: TraversalLimits,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        descriptor.check_page_size(self.page_size)?;
        let mut seen = HashSet::new();
        let mut page = descriptor.first_page();
        let mut length = 0u64;
        let maximum_chunk =
            self.page_size.bytes() - PAGE_HEADER_BYTES as u64 - OVERFLOW_HEADER_BYTES as u64;
        for index in 0..descriptor.page_count() {
            cancel.check()?;
            charge(reads, limits)?;
            seen.try_reserve(1)?;
            if !seen.insert(page.slot) {
                return Err(TreeError::AtPage {
                    page,
                    source: Box::new(TreeError::Cycle),
                });
            }
            let buffer = self.read_frame(page, cancel)?;
            let result = (|| {
                if buffer.header().page_type()? != PageType::Overflow {
                    return Err(TreeError::NodeType);
                }
                let overflow = OverflowPage::decode(buffer.payload())?;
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
            set.overflow.try_reserve(1)?;
            set.overflow.insert(page);
            if let Some(next) = result {
                page = next;
            }
        }
        if length != descriptor.byte_length() {
            return Err(TreeError::OverflowLengthMismatch);
        }
        Ok(())
    }

    fn collect_pages(
        &self,
        root: &TreeRoot,
        reads: &mut u64,
        limits: TraversalLimits,
        cancel: &CancellationToken,
    ) -> Result<PageSet, TreeError> {
        let mut set = PageSet::default();
        let mut slots = HashSet::new();
        let mut stack = Vec::new();
        if let Some(page) = root.local().page_id() {
            stack.try_reserve(1)?;
            stack.push(Visit {
                page,
                height: root.local().height(),
                fence: Fence::default(),
            });
        }
        while let Some(Visit {
            page,
            height,
            fence,
        }) = stack.pop()
        {
            cancel.check()?;
            charge(reads, limits)?;
            slots.try_reserve(1)?;
            if !slots.insert(page.slot) {
                return Err(TreeError::AtPage {
                    page,
                    source: Box::new(TreeError::Cycle),
                });
            }
            let buffer = self.read_node(page, height, &fence, cancel)?;
            set.tree.try_reserve(1)?;
            set.tree.insert(page);
            if height == 1 {
                let leaf = LeafNode::decode(buffer.payload())?;
                for index in 0..leaf.entry_count() {
                    if let LeafValue::Overflow(value) = leaf.entry(index)?.value {
                        self.collect_overflow(value, &mut set, reads, limits, cancel)?;
                    }
                }
            } else {
                let node = InternalNode::decode(buffer.payload())?;
                let mut keys = Vec::new();
                keys.try_reserve_exact(node.separator_count())?;
                for index in 0..node.separator_count() {
                    keys.push(copy_bytes(node.separator(index)?.key)?);
                }
                if stack.len() as u64 + node.separator_count() as u64 + 1 > limits.maximum_pages {
                    return Err(TreeError::TraversalLimit);
                }
                stack.try_reserve(node.separator_count() + 1)?;
                for index in (0..=node.separator_count()).rev() {
                    let child = if index == 0 {
                        node.first_child()
                    } else {
                        node.separator(index - 1)?.right_child
                    };
                    stack.push(Visit {
                        page: child,
                        height: height - 1,
                        fence: fence.child(&keys, index)?,
                    });
                }
            }
        }
        Ok(set)
    }

    pub fn inspect_shared(
        &self,
        left: &TreeRoot,
        right: &TreeRoot,
        limits: TraversalLimits,
        cancel: &CancellationToken,
    ) -> Result<PageSharing, TreeError> {
        cancel.check()?;
        self.check_root(left)?;
        self.check_root(right)?;
        let mut reads = 0;
        let left_set = self
            .collect_pages(left, &mut reads, limits, cancel)
            .map_err(|source| source.with_integrity(left, left.local().page_id()))?;
        if left.same_version(right) {
            return Ok(PageSharing {
                left_tree_pages: left_set.tree.len() as u64,
                right_tree_pages: left_set.tree.len() as u64,
                shared_tree_pages: left_set.tree.len() as u64,
                left_overflow_pages: left_set.overflow.len() as u64,
                right_overflow_pages: left_set.overflow.len() as u64,
                shared_overflow_pages: left_set.overflow.len() as u64,
            });
        }
        let right_set = self
            .collect_pages(right, &mut reads, limits, cancel)
            .map_err(|source| source.with_integrity(right, right.local().page_id()))?;
        cancel.check()?;
        Ok(PageSharing {
            left_tree_pages: left_set.tree.len() as u64,
            right_tree_pages: right_set.tree.len() as u64,
            shared_tree_pages: left_set.tree.intersection(&right_set.tree).count() as u64,
            left_overflow_pages: left_set.overflow.len() as u64,
            right_overflow_pages: right_set.overflow.len() as u64,
            shared_overflow_pages: left_set.overflow.intersection(&right_set.overflow).count()
                as u64,
        })
    }
}
