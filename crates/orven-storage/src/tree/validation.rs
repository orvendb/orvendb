use std::collections::HashMap;

use orven_core::{
    cancellation::CancellationToken,
    page::{PageId, PageReader},
};

use super::{
    InternalNode, LeafNode, TraversalLimits, TreeError, TreeReader, TreeRoot,
    private_leaf::copy_bytes, walk::Fence,
};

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
    slots: HashMap<u64, PageId>,
    previous_last: Option<Vec<u8>>,
    limits: TraversalLimits,
}
impl ValidationState {
    fn enter(&mut self, page: PageId, cancel: &CancellationToken) -> Result<(), TreeError> {
        cancel.check()?;
        if self.report.page_reads >= self.limits.maximum_pages {
            return Err(TreeError::TraversalLimit);
        }
        self.slots.try_reserve(1)?;
        if self.slots.insert(page.slot, page).is_some() {
            return Err(TreeError::AtPage {
                page,
                source: Box::new(TreeError::Cycle),
            });
        }
        self.report.page_reads += 1;
        Ok(())
    }
}

impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    fn validate_node(
        &self,
        page: PageId,
        height: u8,
        fence: &Fence,
        state: &mut ValidationState,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        state.enter(page, cancel)?;
        let buffer = self.read_node(page, height, fence, cancel)?;
        state.report.tree_pages += 1;
        if height == 1 {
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
        } else {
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
        let mut state = ValidationState {
            report: StructureReport {
                depth: root.local().height(),
                ..StructureReport::default()
            },
            slots: HashMap::new(),
            previous_last: None,
            limits,
        };
        if let Some(page) = root.local().page_id() {
            self.validate_node(
                page,
                root.local().height(),
                &Fence::default(),
                &mut state,
                cancel,
            )?;
        }
        cancel.check()?;
        Ok(state.report)
    }
}
