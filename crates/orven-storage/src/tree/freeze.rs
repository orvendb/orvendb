use std::sync::Arc;

use orven_core::{
    cancellation::CancellationToken,
    page::{PageAddress, PageId, PageReader},
    scope::DatabaseScope,
};

use super::{
    InternalNode, InternalSeparator, LocalTreeRoot, MAX_TREE_HEIGHT, TreeEdit, TreeError, TreeRoot,
    edit::{Link, NodeData},
    private_leaf::copy_bytes,
};
use crate::{AllocationOwner, AppendAllocator, PageType, PageWriteBuffer, PrivateAllocation};

pub struct AllocatorTreePages<'a, 'store> {
    allocator: &'a AppendAllocator<'store>,
    database: DatabaseScope,
}
impl<'a, 'store> AllocatorTreePages<'a, 'store> {
    pub fn new(allocator: &'a AppendAllocator<'store>, database: DatabaseScope) -> Self {
        Self {
            allocator,
            database,
        }
    }
}
impl PageReader for AllocatorTreePages<'_, '_> {
    fn read_page(
        &self,
        address: &PageAddress,
        cancel: &CancellationToken,
    ) -> orven_core::Result<Arc<[u8]>> {
        cancel.check()?;
        if address.store != *self.allocator.storage.manifest().store_id()
            || address.database != self.database
        {
            return Err(orven_core::Error::new(
                orven_core::ErrorKind::PermissionDenied,
            ));
        }
        let page = self
            .allocator
            .storage
            .read_page(self.allocator.layout, address.page)
            .map_err(orven_core::Error::from)?;
        let bytes = copy_bytes(page.bytes()).map_err(orven_core::Error::from)?;
        cancel.check()?;
        Ok(Arc::from(bytes.into_boxed_slice()))
    }
}

pub struct FrozenTree {
    root: TreeRoot,
    owner: AllocationOwner,
    allocations: Vec<PageId>,
}
impl FrozenTree {
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn owner(&self) -> &AllocationOwner {
        &self.owner
    }
    pub fn written_pages(&self) -> usize {
        self.allocations.len()
    }
    pub fn allocated_pages(&self) -> &[PageId] {
        &self.allocations
    }
}

pub(crate) fn segment_error(error: crate::SegmentError) -> TreeError {
    TreeError::Source(error.into())
}

pub(crate) fn write_frozen<'a, 's>(
    allocator: &'a AppendAllocator<'s>,
    owner: &AllocationOwner,
    allocations: &mut Vec<PrivateAllocation<'a, 's>>,
    kind: PageType,
    payload: &[u8],
    cancel: &CancellationToken,
) -> Result<PageId, TreeError> {
    cancel.check()?;
    allocations.try_reserve(1)?;
    let token = allocator
        .reserve_for(owner.clone())
        .map_err(segment_error)?;
    let page = token.page_id();
    allocations.push(token);
    let buffer = PageWriteBuffer::new(page, kind, allocator.layout.page_size(), payload)
        .map_err(|source| TreeError::Source(source.into()))?;
    allocations
        .last_mut()
        .ok_or(TreeError::EntryIndex)?
        .write(owner, &buffer)
        .map_err(segment_error)?;
    Ok(page)
}

pub(crate) fn discard(allocations: Vec<PrivateAllocation<'_, '_>>, source: TreeError) -> TreeError {
    let mut cleanup = None;
    let mut cleanup_failures = 0;
    for token in allocations {
        if let Err(error) = token.abort() {
            cleanup_failures += 1;
            if cleanup.is_none() {
                cleanup = Some(Box::new(segment_error(error)));
            }
        }
    }
    if cleanup_failures == 0 {
        source
    } else {
        TreeError::Preparation {
            source: Box::new(source),
            cleanup,
            cleanup_failures,
        }
    }
}

struct Freezer<'a, 's> {
    allocator: &'a AppendAllocator<'s>,
    owner: &'a AllocationOwner,
    allocations: Vec<PrivateAllocation<'a, 's>>,
    active: Vec<usize>,
    resolved: Vec<Option<LocalTreeRoot>>,
}

impl Freezer<'_, '_> {
    fn node(
        &mut self,
        nodes: &[super::edit::EditNode],
        link: Link,
        cancel: &CancellationToken,
    ) -> Result<LocalTreeRoot, TreeError> {
        cancel.check()?;
        let Link::Draft(index) = link else {
            let Link::Shared { page, height } = link else {
                return Err(TreeError::NodeType);
            };
            return LocalTreeRoot::node(page, height);
        };
        if let Some(root) = *self.resolved.get(index).ok_or(TreeError::EntryIndex)? {
            return Ok(root);
        }
        if self.active.contains(&index) {
            return Err(TreeError::Cycle);
        }
        if self.active.len() >= MAX_TREE_HEIGHT as usize {
            return Err(TreeError::DepthLimit);
        }
        let node = nodes.get(index).ok_or(TreeError::EntryIndex)?;
        if !node.dirty
            && let Some(page) = node.original
        {
            return LocalTreeRoot::node(page, node.data.height());
        }
        self.active.push(index);
        let root = match &node.data {
            NodeData::Leaf(leaf) if leaf.entry_count() == 0 => LocalTreeRoot::empty(),
            NodeData::Leaf(leaf) => {
                let payload = leaf.encode()?;
                let page = write_frozen(
                    self.allocator,
                    self.owner,
                    &mut self.allocations,
                    PageType::Leaf,
                    &payload,
                    cancel,
                )?;
                LocalTreeRoot::node(page, 1)?
            }
            NodeData::Branch(branch) => {
                if branch.children.len() != branch.keys.len() + 1 {
                    return Err(TreeError::MalformedInternal);
                }
                if branch.keys.is_empty() {
                    self.node(
                        nodes,
                        *branch.children.first().ok_or(TreeError::EntryIndex)?,
                        cancel,
                    )?
                } else {
                    let mut children = Vec::new();
                    let mut separators = Vec::new();
                    children.try_reserve_exact(branch.children.len())?;
                    separators.try_reserve_exact(branch.keys.len())?;
                    for child in &branch.children {
                        let root = self.node(nodes, *child, cancel)?;
                        if root.height() + 1 != branch.height {
                            return Err(TreeError::HeightMismatch);
                        }
                        children.push(root.page_id().ok_or(TreeError::MalformedInternal)?);
                    }
                    for (index, key) in branch.keys.iter().enumerate() {
                        separators.push(InternalSeparator {
                            key,
                            right_child: *children.get(index + 1).ok_or(TreeError::EntryIndex)?,
                        });
                    }
                    let payload = InternalNode::encode(
                        branch.height,
                        *children.first().ok_or(TreeError::EntryIndex)?,
                        &separators,
                        self.allocator.layout.page_size(),
                    )?;
                    let page = write_frozen(
                        self.allocator,
                        self.owner,
                        &mut self.allocations,
                        PageType::Internal,
                        &payload,
                        cancel,
                    )?;
                    LocalTreeRoot::node(page, branch.height)?
                }
            }
        };
        self.active.pop();
        *self.resolved.get_mut(index).ok_or(TreeError::EntryIndex)? = Some(root);
        Ok(root)
    }
}

impl<R: PageReader + ?Sized> TreeEdit<'_, '_, R> {
    pub fn freeze(
        self,
        allocator: &AppendAllocator<'_>,
        cancel: &CancellationToken,
    ) -> Result<FrozenTree, TreeError> {
        cancel.check()?;
        if allocator.storage.manifest().store_id() != self.base.store_id() {
            return Err(TreeError::StoreMismatch);
        }
        if allocator.layout.page_size() != self.base.page_size() {
            return Err(TreeError::GeometryMismatch);
        }
        let mut resolved = Vec::new();
        resolved.try_reserve_exact(self.nodes.len())?;
        resolved.resize(self.nodes.len(), None);
        let mut active = Vec::new();
        active.try_reserve_exact(MAX_TREE_HEIGHT as usize)?;
        let mut freezer = Freezer {
            allocator,
            owner: &self.owner,
            allocations: Vec::new(),
            active,
            resolved,
        };
        let result = (|| {
            let local = match self.root {
                Some(root) => freezer.node(&self.nodes, root, cancel)?,
                None => LocalTreeRoot::empty(),
            };
            if !freezer.allocations.is_empty() {
                allocator.sync_all().map_err(segment_error)?;
            }
            cancel.check()?;
            Ok(local)
        })();
        match result {
            Ok(local) => {
                let mut allocations = Vec::new();
                if let Err(error) = allocations.try_reserve_exact(freezer.allocations.len()) {
                    return Err(discard(freezer.allocations, error.into()));
                }
                allocations.extend(freezer.allocations.iter().map(PrivateAllocation::page_id));
                drop(freezer);
                Ok(FrozenTree {
                    root: TreeRoot::new(
                        self.base.store_id().clone(),
                        self.base.database().clone(),
                        self.base.page_size(),
                        local,
                    ),
                    owner: self.owner,
                    allocations,
                })
            }
            Err(error) => Err(discard(freezer.allocations, error)),
        }
    }
}
