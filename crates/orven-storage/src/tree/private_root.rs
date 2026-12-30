use orven_core::{cancellation::CancellationToken, identifier::StoreId, page::PageId};

use super::{
    InternalNode, InternalSeparator, InternalSplit, LeafNode, LeafSplit, LocalTreeRoot,
    MAX_TREE_HEIGHT, PrivateInternal, PrivateLeaf, TreeError,
};
use crate::{
    AllocationOwner, AppendAllocator, PageSizeCandidate, PageType, PageWriteBuffer,
    PrivateAllocation,
};

pub enum PrivateNode<'a> {
    Leaf(&'a PrivateLeaf),
    Internal(&'a PrivateInternal),
}

impl PrivateNode<'_> {
    fn height(&self) -> u8 {
        match self {
            Self::Leaf(_) => 1,
            Self::Internal(node) => node.height(),
        }
    }
    fn page_size(&self) -> PageSizeCandidate {
        match self {
            Self::Leaf(node) => node.page_size(),
            Self::Internal(node) => node.page_size(),
        }
    }
    fn page_type(&self) -> PageType {
        match self {
            Self::Leaf(_) => PageType::Leaf,
            Self::Internal(_) => PageType::Internal,
        }
    }
    fn encode(&self) -> Result<Vec<u8>, TreeError> {
        match self {
            Self::Leaf(node) => node.encode(),
            Self::Internal(node) => node.encode(),
        }
    }
}

pub struct PrivateRoot {
    store: StoreId,
    owner: AllocationOwner,
    current: LocalTreeRoot,
}

fn segment_error(error: crate::SegmentError) -> TreeError {
    TreeError::Source(error.into())
}

fn write_node<'a, 's>(
    allocator: &'a AppendAllocator<'s>,
    owner: &AllocationOwner,
    allocations: &mut Vec<PrivateAllocation<'a, 's>>,
    kind: PageType,
    payload: &[u8],
    cancel: &CancellationToken,
) -> Result<PageId, TreeError> {
    cancel.check()?;
    allocations.try_reserve(1)?;
    let allocation = allocator
        .reserve_for(owner.clone())
        .map_err(segment_error)?;
    let id = allocation.page_id();
    allocations.push(allocation);
    let buffer = PageWriteBuffer::new(id, kind, allocator.layout.page_size(), payload)
        .map_err(|error| TreeError::Source(error.into()))?;
    allocations
        .last_mut()
        .ok_or(TreeError::EntryIndex)?
        .write(owner, &buffer)
        .map_err(segment_error)?;
    Ok(id)
}

fn finish(
    allocations: Vec<PrivateAllocation<'_, '_>>,
    result: Result<LocalTreeRoot, TreeError>,
) -> Result<LocalTreeRoot, TreeError> {
    match result {
        Ok(root) => Ok(root),
        Err(source) => {
            let mut cleanup = None;
            let mut cleanup_failures = 0;
            for allocation in allocations {
                if let Err(error) = allocation.abort() {
                    cleanup_failures += 1;
                    if cleanup.is_none() {
                        cleanup = Some(Box::new(segment_error(error)));
                    }
                }
            }
            if cleanup_failures == 0 {
                Err(source)
            } else {
                Err(TreeError::Preparation {
                    source: Box::new(source),
                    cleanup,
                    cleanup_failures,
                })
            }
        }
    }
}

impl PrivateRoot {
    pub fn install_after_delete(
        &mut self,
        expected: LocalTreeRoot,
        node: PrivateNode<'_>,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<LocalTreeRoot, TreeError> {
        self.check(expected, allocator, cancel)?;
        if node.page_size() != allocator.layout.page_size() {
            return Err(TreeError::GeometryMismatch);
        }
        if expected.is_empty() {
            return match node {
                PrivateNode::Leaf(leaf) if leaf.entry_count() == 0 => Ok(expected),
                _ => Err(TreeError::HeightMismatch),
            };
        }
        if node.height() != expected.height() {
            return Err(TreeError::HeightMismatch);
        }
        let mut allocations = Vec::new();
        let result = (|| {
            let root = match node {
                PrivateNode::Leaf(leaf) if leaf.entry_count() == 0 => LocalTreeRoot::empty(),
                PrivateNode::Internal(internal) if internal.separator_count() == 0 => {
                    self.surviving_child(internal.first_child(), internal.height() - 1, allocator)?
                }
                _ => {
                    let payload = node.encode()?;
                    let page = write_node(
                        allocator,
                        &self.owner,
                        &mut allocations,
                        node.page_type(),
                        &payload,
                        cancel,
                    )?;
                    LocalTreeRoot::node(page, node.height())?
                }
            };
            allocator.sync_all().map_err(segment_error)?;
            cancel.check()?;
            Ok(root)
        })();
        let root = finish(allocations, result)?;
        self.current = root;
        Ok(root)
    }

    fn surviving_child(
        &self,
        page: PageId,
        height: u8,
        allocator: &AppendAllocator<'_>,
    ) -> Result<LocalTreeRoot, TreeError> {
        let buffer = allocator
            .storage
            .read_page(allocator.layout, page)
            .map_err(|source| TreeError::Read {
                page,
                source: source.into(),
            })?;
        let result = (|| {
            if height == 1 {
                if buffer.header().page_type()? != PageType::Leaf {
                    return Err(TreeError::NodeType);
                }
                let leaf = LeafNode::decode(buffer.payload())?;
                if leaf.entry_count() == 0 {
                    return Ok(LocalTreeRoot::empty());
                }
            } else {
                if buffer.header().page_type()? != PageType::Internal {
                    return Err(TreeError::NodeType);
                }
                if InternalNode::decode(buffer.payload())?.height() != height {
                    return Err(TreeError::HeightMismatch);
                }
            }
            LocalTreeRoot::node(page, height)
        })();
        result.map_err(|source| TreeError::AtPage {
            page,
            source: Box::new(source),
        })
    }

    pub fn new(store: StoreId, owner: AllocationOwner, current: LocalTreeRoot) -> Self {
        Self {
            store,
            owner,
            current,
        }
    }
    pub fn current(&self) -> LocalTreeRoot {
        self.current
    }
    pub fn owner(&self) -> &AllocationOwner {
        &self.owner
    }
    pub fn store_id(&self) -> &StoreId {
        &self.store
    }

    fn check(
        &self,
        expected: LocalTreeRoot,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        cancel.check()?;
        if self.current != expected {
            return Err(TreeError::StaleRoot);
        }
        if allocator.storage.manifest().store_id() != &self.store {
            return Err(TreeError::StoreMismatch);
        }
        Ok(())
    }

    pub fn split_leaf(
        &mut self,
        expected: LocalTreeRoot,
        split: &LeafSplit,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<LocalTreeRoot, TreeError> {
        let mut nodes = Vec::new();
        let mut keys = Vec::new();
        nodes.try_reserve_exact(split.pages().len())?;
        keys.try_reserve_exact(split.pages().len().saturating_sub(1))?;
        for (index, page) in split.pages().iter().enumerate() {
            nodes.push(PrivateNode::Leaf(page));
            if index > 0 {
                keys.push(split.separator_key(index - 1)?);
            }
        }
        self.split(expected, &nodes, &keys, allocator, cancel)
    }

    pub fn split_internal(
        &mut self,
        expected: LocalTreeRoot,
        split: &InternalSplit,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<LocalTreeRoot, TreeError> {
        self.split(
            expected,
            &[
                PrivateNode::Internal(split.left()),
                PrivateNode::Internal(split.right()),
            ],
            &[split.separator_key()],
            allocator,
            cancel,
        )
    }

    fn split(
        &mut self,
        expected: LocalTreeRoot,
        nodes: &[PrivateNode<'_>],
        keys: &[&[u8]],
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<LocalTreeRoot, TreeError> {
        self.check(expected, allocator, cancel)?;
        let height = expected.height();
        if height == 0 || height >= MAX_TREE_HEIGHT {
            return Err(TreeError::InvalidHeight);
        }
        if nodes.len() != keys.len() + 1 || nodes.len() < 2 {
            return Err(TreeError::MalformedInternal);
        }
        for node in nodes {
            if node.height() != height {
                return Err(TreeError::HeightMismatch);
            }
            if node.page_size() != allocator.layout.page_size() {
                return Err(TreeError::GeometryMismatch);
            }
        }
        let mut allocations = Vec::new();
        allocations.try_reserve_exact(nodes.len() + 1)?;
        let result = (|| {
            let mut children = Vec::new();
            children.try_reserve_exact(nodes.len())?;
            for node in nodes {
                let payload = node.encode()?;
                children.push(write_node(
                    allocator,
                    &self.owner,
                    &mut allocations,
                    node.page_type(),
                    &payload,
                    cancel,
                )?);
            }
            let mut separators = Vec::new();
            separators.try_reserve_exact(keys.len())?;
            for (index, key) in keys.iter().enumerate() {
                separators.push(InternalSeparator {
                    key,
                    right_child: *children.get(index + 1).ok_or(TreeError::EntryIndex)?,
                });
            }
            let payload = InternalNode::encode(
                height + 1,
                *children.first().ok_or(TreeError::EntryIndex)?,
                &separators,
                allocator.layout.page_size(),
            )?;
            let page = write_node(
                allocator,
                &self.owner,
                &mut allocations,
                PageType::Internal,
                &payload,
                cancel,
            )?;
            allocator.sync_all().map_err(segment_error)?;
            cancel.check()?;
            LocalTreeRoot::node(page, height + 1)
        })();
        let root = finish(allocations, result)?;
        self.current = root;
        Ok(root)
    }
}
