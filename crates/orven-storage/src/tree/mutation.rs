use orven_core::{cancellation::CancellationToken, page::PageReader};

use super::{
    LeafSearch, LeafValue, LookupValue, MAX_TREE_HEIGHT, PrivateLeaf, TreeEdit, TreeError,
    edit::{BranchDraft, Checkpoint, EditNode, Link, NodeData},
    private_leaf::copy_bytes,
    walk::Fence,
};
use crate::{PAGE_HEADER_BYTES, PageSizeCandidate};

#[derive(Clone, Copy)]
pub enum EditOperation<'a> {
    Insert(&'a [u8], LeafValue<'a>),
    Replace(&'a [u8], LeafValue<'a>),
    Remove(&'a [u8]),
}

struct Pieces {
    children: Vec<Link>,
    keys: Vec<Vec<u8>>,
}

impl BranchDraft {
    pub(crate) fn payload_bytes(&self) -> usize {
        32 + self.keys.iter().map(|key| 24 + key.len()).sum::<usize>()
    }
    fn slice(
        &self,
        keys: std::ops::Range<usize>,
        children: std::ops::Range<usize>,
    ) -> Result<Self, TreeError> {
        let mut selected_keys = Vec::new();
        let mut selected_children = Vec::new();
        selected_keys.try_reserve_exact(keys.len())?;
        selected_children.try_reserve_exact(children.len())?;
        for key in self.keys.get(keys).ok_or(TreeError::EntryIndex)? {
            selected_keys.push(copy_bytes(key)?);
        }
        selected_children
            .extend_from_slice(self.children.get(children).ok_or(TreeError::EntryIndex)?);
        Ok(Self {
            height: self.height,
            keys: selected_keys,
            children: selected_children,
        })
    }
    fn partition(&self, size: PageSizeCandidate) -> Result<(Self, Vec<u8>, Self), TreeError> {
        let total = self.payload_bytes() - 32;
        let budget = size.bytes() as usize - PAGE_HEADER_BYTES - 32;
        let mut prefix = 0usize;
        let mut best = None;
        for (index, key) in self.keys.iter().enumerate() {
            let weight = 24 + key.len();
            let suffix = total - prefix - weight;
            if index > 0
                && index + 1 < self.keys.len()
                && prefix <= budget
                && suffix <= budget
                && best.is_none_or(|(_, difference)| prefix.abs_diff(suffix) < difference)
            {
                best = Some((index, prefix.abs_diff(suffix)));
            }
            prefix += weight;
        }
        let (pivot, _) = best.ok_or(TreeError::RebalanceImpossible)?;
        Ok((
            self.slice(0..pivot, 0..pivot + 1)?,
            copy_bytes(self.keys.get(pivot).ok_or(TreeError::EntryIndex)?)?,
            self.slice(pivot + 1..self.keys.len(), pivot + 1..self.children.len())?,
        ))
    }
    fn combined(&self, bridge: &[u8], right: &Self) -> Result<Self, TreeError> {
        if self.height != right.height {
            return Err(TreeError::HeightMismatch);
        }
        if self.keys.last().is_some_and(|key| key.as_slice() >= bridge)
            || right
                .keys
                .first()
                .is_some_and(|key| key.as_slice() <= bridge)
        {
            return Err(TreeError::KeyOrder);
        }
        let mut combined = self.copy()?;
        combined.keys.try_reserve(right.keys.len() + 1)?;
        combined.children.try_reserve(right.children.len())?;
        combined.keys.push(copy_bytes(bridge)?);
        for key in &right.keys {
            combined.keys.push(copy_bytes(key)?);
        }
        combined.children.extend_from_slice(&right.children);
        Ok(combined)
    }
}

impl<R: PageReader + ?Sized> TreeEdit<'_, '_, R> {
    pub fn apply_batch(
        &mut self,
        operations: &[EditOperation<'_>],
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        cancel.check()?;
        let mut checkpoint = self.checkpoint();
        for (operation, edit) in operations.iter().enumerate() {
            if let Err(source) = self.edit_one(*edit, &mut checkpoint, cancel) {
                self.rollback(checkpoint);
                return Err(TreeError::Batch {
                    operation,
                    source: Box::new(source),
                });
            }
        }
        Ok(())
    }

    pub fn discard_edits(&mut self) {
        self.nodes.clear();
        self.root = self.base.local().page_id().map(|page| Link::Shared {
            page,
            height: self.base.local().height(),
        });
    }

    pub fn insert(
        &mut self,
        key: &[u8],
        value: LeafValue<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        self.apply_one(EditOperation::Insert(key, value), cancel)
    }
    pub fn replace(
        &mut self,
        key: &[u8],
        value: LeafValue<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        self.apply_one(EditOperation::Replace(key, value), cancel)
    }
    pub fn remove(&mut self, key: &[u8], cancel: &CancellationToken) -> Result<(), TreeError> {
        self.apply_one(EditOperation::Remove(key), cancel)
    }

    pub fn lookup(
        &mut self,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<Option<LookupValue>, TreeError> {
        let mut checkpoint = self.checkpoint();
        let result = (|| {
            let path = self.path(key, &mut checkpoint, cancel)?;
            let NodeData::Leaf(leaf) =
                &self.nodes.get(path.leaf).ok_or(TreeError::EntryIndex)?.data
            else {
                return Err(TreeError::NodeType);
            };
            let LeafSearch::Found(index) = leaf.search(key)? else {
                return Ok(None);
            };
            let value = match leaf.entry(index)?.value {
                LeafValue::Inline(value) => {
                    LookupValue::Inline(copy_bytes(value)?.into_boxed_slice())
                }
                LeafValue::Overflow(value) => LookupValue::Overflow(value),
            };
            cancel.check()?;
            Ok(Some(value))
        })();
        if result.is_err() {
            self.rollback(checkpoint);
        }
        result
    }

    fn apply_one(
        &mut self,
        operation: EditOperation<'_>,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        let mut checkpoint = self.checkpoint();
        let result = self.edit_one(operation, &mut checkpoint, cancel);
        if result.is_err() {
            self.rollback(checkpoint);
        }
        result
    }

    pub(crate) fn set(
        &mut self,
        index: usize,
        data: NodeData,
        checkpoint: &mut Checkpoint,
    ) -> Result<(), TreeError> {
        self.record(index, checkpoint)?;
        let node = self.nodes.get_mut(index).ok_or(TreeError::EntryIndex)?;
        node.data = data;
        node.dirty = true;
        Ok(())
    }

    fn new_draft(&mut self, data: NodeData) -> Result<Link, TreeError> {
        Ok(Link::Draft(self.push(EditNode {
            data,
            original: None,
            dirty: true,
        })?))
    }

    fn leaf_pieces(
        &mut self,
        index: usize,
        leaves: Vec<PrivateLeaf>,
        checkpoint: &mut Checkpoint,
    ) -> Result<Pieces, TreeError> {
        let mut children = Vec::new();
        let mut keys = Vec::new();
        children.try_reserve_exact(leaves.len())?;
        keys.try_reserve_exact(leaves.len().saturating_sub(1))?;
        for (part, leaf) in leaves.into_iter().enumerate() {
            if part > 0 {
                keys.push(copy_bytes(leaf.entry(0)?.key)?);
            }
            if part == 0 {
                self.set(index, NodeData::Leaf(leaf), checkpoint)?;
                children.push(Link::Draft(index));
            } else {
                children.push(self.new_draft(NodeData::Leaf(leaf))?);
            }
        }
        Ok(Pieces { children, keys })
    }

    fn branch_pieces(
        &mut self,
        index: usize,
        branch: BranchDraft,
        checkpoint: &mut Checkpoint,
    ) -> Result<Pieces, TreeError> {
        let mut children = Vec::new();
        let mut keys = Vec::new();
        children.try_reserve_exact(2)?;
        keys.try_reserve_exact(1)?;
        if branch.payload_bytes() <= self.base.page_size().bytes() as usize - PAGE_HEADER_BYTES {
            self.set(index, NodeData::Branch(branch), checkpoint)?;
            children.push(Link::Draft(index));
        } else {
            let (left, key, right) = branch.partition(self.base.page_size())?;
            self.set(index, NodeData::Branch(left), checkpoint)?;
            children.push(Link::Draft(index));
            children.push(self.new_draft(NodeData::Branch(right))?);
            keys.push(key);
        }
        Ok(Pieces { children, keys })
    }

    fn underfull(&self, link: Link) -> Result<bool, TreeError> {
        let Link::Draft(index) = link else {
            return Ok(false);
        };
        let budget = self.base.page_size().bytes() as usize - PAGE_HEADER_BYTES;
        Ok(
            match &self.nodes.get(index).ok_or(TreeError::EntryIndex)?.data {
                NodeData::Leaf(leaf) => {
                    leaf.entry_count() == 0 || leaf.payload_bytes() < budget / 2
                }
                NodeData::Branch(branch) => {
                    branch.children.len() < 2 || branch.payload_bytes() < budget / 2
                }
            },
        )
    }

    fn rebalance(
        &mut self,
        parent: &mut BranchDraft,
        child: usize,
        fence: &Fence,
        checkpoint: &mut Checkpoint,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        if parent.children.len() < 2
            || !self.underfull(*parent.children.get(child).ok_or(TreeError::EntryIndex)?)?
        {
            return Ok(());
        }
        let left = if child + 1 < parent.children.len() {
            child
        } else {
            child - 1
        };
        let right = left + 1;
        let left_index = self.load(
            *parent.children.get(left).ok_or(TreeError::EntryIndex)?,
            &fence.child(&parent.keys, left)?,
            cancel,
        )?;
        let right_index = self.load(
            *parent.children.get(right).ok_or(TreeError::EntryIndex)?,
            &fence.child(&parent.keys, right)?,
            cancel,
        )?;
        if left_index == right_index {
            return Err(TreeError::Cycle);
        }
        let left_node = &self
            .nodes
            .get(left_index)
            .ok_or(TreeError::EntryIndex)?
            .data;
        let right_node = &self
            .nodes
            .get(right_index)
            .ok_or(TreeError::EntryIndex)?
            .data;
        let bridge = parent.keys.get(left).ok_or(TreeError::EntryIndex)?;
        let (new_left, boundary, new_right) = match (left_node, right_node) {
            (NodeData::Leaf(left), NodeData::Leaf(right)) => match left.merge(right) {
                Ok(merged) => (NodeData::Leaf(merged), None, None),
                Err(TreeError::PageFull) => {
                    let split = left.redistribute(right)?;
                    let key = copy_bytes(split.separator_key(0)?)?;
                    let mut parts = split.into_pages().into_iter();
                    (
                        NodeData::Leaf(parts.next().ok_or(TreeError::EntryIndex)?),
                        Some(key),
                        Some(NodeData::Leaf(parts.next().ok_or(TreeError::EntryIndex)?)),
                    )
                }
                Err(error) => return Err(error),
            },
            (NodeData::Branch(left), NodeData::Branch(right)) => {
                let combined = left.combined(bridge, right)?;
                if combined.payload_bytes()
                    <= self.base.page_size().bytes() as usize - PAGE_HEADER_BYTES
                {
                    (NodeData::Branch(combined), None, None)
                } else {
                    let (left, key, right) = combined.partition(self.base.page_size())?;
                    (
                        NodeData::Branch(left),
                        Some(key),
                        Some(NodeData::Branch(right)),
                    )
                }
            }
            _ => return Err(TreeError::NodeType),
        };
        self.set(left_index, new_left, checkpoint)?;
        *parent.children.get_mut(left).ok_or(TreeError::EntryIndex)? = Link::Draft(left_index);
        if let (Some(key), Some(node)) = (boundary, new_right) {
            self.set(right_index, node, checkpoint)?;
            *parent
                .children
                .get_mut(right)
                .ok_or(TreeError::EntryIndex)? = Link::Draft(right_index);
            *parent.keys.get_mut(left).ok_or(TreeError::EntryIndex)? = key;
        } else {
            parent.children.remove(right);
            parent.keys.remove(left);
        }
        Ok(())
    }

    pub(crate) fn edit_one(
        &mut self,
        operation: EditOperation<'_>,
        checkpoint: &mut Checkpoint,
        cancel: &CancellationToken,
    ) -> Result<(), TreeError> {
        let (key, deleting) = match operation {
            EditOperation::Insert(key, _) | EditOperation::Replace(key, _) => (key, false),
            EditOperation::Remove(key) => (key, true),
        };
        let path = self.path(key, checkpoint, cancel)?;
        let NodeData::Leaf(mut leaf) = self
            .nodes
            .get(path.leaf)
            .ok_or(TreeError::EntryIndex)?
            .data
            .copy()?
        else {
            return Err(TreeError::NodeType);
        };
        let split = match operation {
            EditOperation::Insert(key, value) => match leaf.insert(key, value) {
                Ok(()) => None,
                Err(TreeError::PageFull) => Some(leaf.split_insert(key, value)?),
                Err(error) => return Err(error),
            },
            EditOperation::Replace(key, value) => match leaf.replace(key, value) {
                Ok(_) => None,
                Err(TreeError::PageFull) => {
                    leaf.remove(key)?;
                    match leaf.insert(key, value) {
                        Ok(()) => None,
                        Err(TreeError::PageFull) => Some(leaf.split_insert(key, value)?),
                        Err(error) => return Err(error),
                    }
                }
                Err(error) => return Err(error),
            },
            EditOperation::Remove(key) => {
                leaf.remove(key)?;
                None
            }
        };
        let leaves = if let Some(split) = split {
            split.into_pages()
        } else {
            let mut leaves = Vec::new();
            leaves.try_reserve_exact(1)?;
            leaves.push(leaf);
            leaves
        };
        let mut pieces = self.leaf_pieces(path.leaf, leaves, checkpoint)?;
        for (index, child, fence) in path.parents.into_iter().rev() {
            cancel.check()?;
            let NodeData::Branch(mut parent) = self
                .nodes
                .get(index)
                .ok_or(TreeError::EntryIndex)?
                .data
                .copy()?
            else {
                return Err(TreeError::NodeType);
            };
            parent.children.try_reserve(pieces.children.len())?;
            parent.keys.try_reserve(pieces.keys.len())?;
            parent.children.remove(child);
            for (offset, link) in pieces.children.into_iter().enumerate() {
                parent.children.insert(child + offset, link);
            }
            for (offset, key) in pieces.keys.into_iter().enumerate() {
                parent.keys.insert(child + offset, key);
            }
            if deleting {
                self.rebalance(&mut parent, child, &fence, checkpoint, cancel)?;
            }
            pieces = self.branch_pieces(index, parent, checkpoint)?;
        }
        if pieces.children.len() > 1 {
            let first = *pieces.children.first().ok_or(TreeError::EntryIndex)?;
            let height = self
                .link_height(first)?
                .checked_add(1)
                .filter(|height| *height <= MAX_TREE_HEIGHT)
                .ok_or(TreeError::DepthLimit)?;
            self.root = Some(self.new_draft(NodeData::Branch(BranchDraft {
                height,
                keys: pieces.keys,
                children: pieces.children,
            }))?);
        } else {
            self.root = pieces.children.first().copied();
        }
        for _ in 0..MAX_TREE_HEIGHT {
            let Some(Link::Draft(index)) = self.root else {
                break;
            };
            match &self.nodes.get(index).ok_or(TreeError::EntryIndex)?.data {
                NodeData::Leaf(leaf) if leaf.entry_count() == 0 => {
                    self.root = None;
                    break;
                }
                NodeData::Branch(branch) if branch.children.len() == 1 => {
                    self.root = branch.children.first().copied()
                }
                _ => break,
            }
        }
        cancel.check()?;
        Ok(())
    }

    pub(crate) fn link_height(&self, link: Link) -> Result<u8, TreeError> {
        match link {
            Link::Shared { height, .. } => Ok(height),
            Link::Draft(index) => Ok(self
                .nodes
                .get(index)
                .ok_or(TreeError::EntryIndex)?
                .data
                .height()),
        }
    }
}
