use orven_core::{
    cancellation::CancellationToken,
    page::{PageId, PageReader},
};

use super::{
    InternalNode, LeafNode, MAX_TREE_HEIGHT, PrivateLeaf, TreeError, TreeReader, TreeRoot,
    leaf::validate_key, private_leaf::copy_bytes, walk::Fence,
};
use crate::AllocationOwner;

#[derive(Clone, Copy, Debug)]
pub struct EditLimits {
    maximum_private_pages: usize,
    maximum_page_reads: u64,
}

impl EditLimits {
    pub fn new(maximum_private_pages: usize, maximum_page_reads: u64) -> Result<Self, TreeError> {
        if maximum_private_pages == 0
            || maximum_private_pages > 1_048_576
            || maximum_page_reads == 0
        {
            return Err(TreeError::InvalidLimits);
        }
        Ok(Self {
            maximum_private_pages,
            maximum_page_reads,
        })
    }
}
impl Default for EditLimits {
    fn default() -> Self {
        Self {
            maximum_private_pages: 4096,
            maximum_page_reads: 65536,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Link {
    Shared { page: PageId, height: u8 },
    Draft(usize),
}

pub(crate) struct BranchDraft {
    pub(crate) height: u8,
    pub(crate) keys: Vec<Vec<u8>>,
    pub(crate) children: Vec<Link>,
}

impl BranchDraft {
    fn from_node(node: &InternalNode<'_>) -> Result<Self, TreeError> {
        let mut keys = Vec::new();
        let mut children = Vec::new();
        keys.try_reserve_exact(node.separator_count())?;
        children.try_reserve_exact(node.separator_count() + 1)?;
        children.push(Link::Shared {
            page: node.first_child(),
            height: node.height() - 1,
        });
        for index in 0..node.separator_count() {
            let separator = node.separator(index)?;
            keys.push(copy_bytes(separator.key)?);
            children.push(Link::Shared {
                page: separator.right_child,
                height: node.height() - 1,
            });
        }
        Ok(Self {
            height: node.height(),
            keys,
            children,
        })
    }
    pub(crate) fn copy(&self) -> Result<Self, TreeError> {
        let mut keys = Vec::new();
        let mut children = Vec::new();
        keys.try_reserve_exact(self.keys.len())?;
        children.try_reserve_exact(self.children.len())?;
        for key in &self.keys {
            keys.push(copy_bytes(key)?);
        }
        children.extend_from_slice(&self.children);
        Ok(Self {
            height: self.height,
            keys,
            children,
        })
    }
    fn route(&self, key: &[u8]) -> usize {
        self.keys
            .partition_point(|separator| separator.as_slice() <= key)
    }
}

pub(crate) enum NodeData {
    Leaf(PrivateLeaf),
    Branch(BranchDraft),
}
impl NodeData {
    pub(crate) fn copy(&self) -> Result<Self, TreeError> {
        match self {
            Self::Leaf(leaf) => Ok(Self::Leaf(PrivateLeaf::from_node(
                &LeafNode::decode(&leaf.encode()?)?,
                leaf.page_size(),
            )?)),
            Self::Branch(branch) => Ok(Self::Branch(branch.copy()?)),
        }
    }
    pub(crate) fn height(&self) -> u8 {
        match self {
            Self::Leaf(_) => 1,
            Self::Branch(branch) => branch.height,
        }
    }
}
pub(crate) struct EditNode {
    pub(crate) data: NodeData,
    pub(crate) original: Option<PageId>,
    pub(crate) dirty: bool,
}
pub(crate) struct Checkpoint {
    root: Option<Link>,
    length: usize,
    undo: Vec<(usize, EditNode)>,
}
pub(crate) struct EditPath {
    pub(crate) parents: Vec<(usize, usize, Fence)>,
    pub(crate) leaf: usize,
}

pub struct TreeEdit<'edit, 'source, R: PageReader + ?Sized> {
    pub(crate) reader: &'edit TreeReader<'source, R>,
    pub(crate) base: TreeRoot,
    pub(crate) owner: AllocationOwner,
    limits: EditLimits,
    pub(crate) nodes: Vec<EditNode>,
    pub(crate) root: Option<Link>,
    reads: u64,
}

impl<'source, R: PageReader + ?Sized> TreeReader<'source, R> {
    pub fn edit<'edit>(
        &'edit self,
        root: &TreeRoot,
        owner: AllocationOwner,
        limits: EditLimits,
        cancel: &CancellationToken,
    ) -> Result<TreeEdit<'edit, 'source, R>, TreeError> {
        cancel.check()?;
        self.check_root(root)?;
        if &owner.scope.database != root.database() {
            return Err(TreeError::StoreMismatch);
        }
        Ok(TreeEdit {
            reader: self,
            base: root.clone(),
            owner,
            limits,
            nodes: Vec::new(),
            root: root.local().page_id().map(|page| Link::Shared {
                page,
                height: root.local().height(),
            }),
            reads: 0,
        })
    }
}

impl<R: PageReader + ?Sized> TreeEdit<'_, '_, R> {
    pub fn base(&self) -> &TreeRoot {
        &self.base
    }
    pub fn owner(&self) -> &AllocationOwner {
        &self.owner
    }
    pub fn cached_page_count(&self) -> usize {
        self.nodes.len()
    }
    pub fn dirty_page_count(&self) -> usize {
        self.nodes.iter().filter(|node| node.dirty).count()
    }
    pub fn page_reads(&self) -> u64 {
        self.reads
    }

    pub(crate) fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            root: self.root,
            length: self.nodes.len(),
            undo: Vec::new(),
        }
    }
    pub(crate) fn record(
        &self,
        index: usize,
        checkpoint: &mut Checkpoint,
    ) -> Result<(), TreeError> {
        if index < checkpoint.length && !checkpoint.undo.iter().any(|(saved, _)| *saved == index) {
            let node = self.nodes.get(index).ok_or(TreeError::EntryIndex)?;
            let saved = EditNode {
                data: node.data.copy()?,
                original: node.original,
                dirty: node.dirty,
            };
            checkpoint.undo.try_reserve(1)?;
            checkpoint.undo.push((index, saved));
        }
        Ok(())
    }
    pub(crate) fn rollback(&mut self, checkpoint: Checkpoint) {
        for (index, saved) in checkpoint.undo {
            if let Some(node) = self.nodes.get_mut(index) {
                *node = saved;
            }
        }
        self.nodes.truncate(checkpoint.length);
        self.root = checkpoint.root;
    }
    pub(crate) fn push(&mut self, node: EditNode) -> Result<usize, TreeError> {
        if self.nodes.len() >= self.limits.maximum_private_pages {
            return Err(TreeError::EditLimit);
        }
        self.nodes.try_reserve(1)?;
        let index = self.nodes.len();
        self.nodes.push(node);
        Ok(index)
    }
    pub(crate) fn load(
        &mut self,
        link: Link,
        fence: &Fence,
        cancel: &CancellationToken,
    ) -> Result<usize, TreeError> {
        cancel.check()?;
        match link {
            Link::Draft(index) => {
                self.nodes.get(index).ok_or(TreeError::EntryIndex)?;
                Ok(index)
            }
            Link::Shared { page, height } => {
                if self.reads >= self.limits.maximum_page_reads {
                    return Err(TreeError::EditLimit);
                }
                self.reads += 1;
                let buffer = self.reader.read_node(page, height, fence, cancel)?;
                let data = if height == 1 {
                    NodeData::Leaf(PrivateLeaf::from_node(
                        &LeafNode::decode(buffer.payload())?,
                        self.base.page_size(),
                    )?)
                } else {
                    NodeData::Branch(BranchDraft::from_node(&InternalNode::decode(
                        buffer.payload(),
                    )?)?)
                };
                self.push(EditNode {
                    data,
                    original: Some(page),
                    dirty: false,
                })
            }
        }
    }
    pub(crate) fn path(
        &mut self,
        key: &[u8],
        checkpoint: &mut Checkpoint,
        cancel: &CancellationToken,
    ) -> Result<EditPath, TreeError> {
        validate_key(key)?;
        cancel.check()?;
        let index = if let Some(root) = self.root {
            self.load(root, &Fence::default(), cancel)?
        } else {
            self.push(EditNode {
                data: NodeData::Leaf(PrivateLeaf::new(self.base.page_size())),
                original: None,
                dirty: false,
            })?
        };
        self.root = Some(Link::Draft(index));
        let mut index = index;
        let mut fence = Fence::default();
        let mut parents = Vec::new();
        let mut seen = Vec::new();
        parents.try_reserve_exact(MAX_TREE_HEIGHT as usize)?;
        seen.try_reserve_exact(MAX_TREE_HEIGHT as usize)?;
        for _ in 0..MAX_TREE_HEIGHT {
            let node = self.nodes.get(index).ok_or(TreeError::EntryIndex)?;
            if seen
                .iter()
                .any(|(previous, page): &(usize, Option<PageId>)| {
                    *previous == index
                        || page.is_some_and(|page| {
                            node.original
                                .is_some_and(|current| current.slot == page.slot)
                        })
                })
            {
                return Err(TreeError::Cycle);
            }
            seen.push((index, node.original));
            let NodeData::Branch(branch) = &node.data else {
                return Ok(EditPath {
                    parents,
                    leaf: index,
                });
            };
            let child_index = branch.route(key);
            let child_height = branch.height - 1;
            let next_fence = fence.child(&branch.keys, child_index)?;
            let link = *branch
                .children
                .get(child_index)
                .ok_or(TreeError::EntryIndex)?;
            let child = self.load(link, &next_fence, cancel)?;
            if self
                .nodes
                .get(child)
                .ok_or(TreeError::EntryIndex)?
                .data
                .height()
                != child_height
            {
                return Err(TreeError::HeightMismatch);
            }
            self.record(index, checkpoint)?;
            let NodeData::Branch(branch) =
                &mut self.nodes.get_mut(index).ok_or(TreeError::EntryIndex)?.data
            else {
                return Err(TreeError::NodeType);
            };
            *branch
                .children
                .get_mut(child_index)
                .ok_or(TreeError::EntryIndex)? = Link::Draft(child);
            parents.push((index, child_index, fence));
            fence = next_fence;
            index = child;
        }
        Err(TreeError::DepthLimit)
    }
    pub fn clone_path(&mut self, key: &[u8], cancel: &CancellationToken) -> Result<(), TreeError> {
        let mut checkpoint = self.checkpoint();
        match self.path(key, &mut checkpoint, cancel) {
            Ok(path) => {
                let _ = (path.leaf, path.parents);
                Ok(())
            }
            Err(error) => {
                self.rollback(checkpoint);
                Err(error)
            }
        }
    }
}
