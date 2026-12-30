use std::fmt;

use orven_core::page::PageId;

use super::{
    InternalNode, InternalSeparator, MAX_TREE_HEIGHT, TreeError, leaf::validate_key,
    private_leaf::copy_bytes,
};
use crate::{PAGE_HEADER_BYTES, PageSizeCandidate, encode_page_id};

struct OwnedSeparator {
    key: Vec<u8>,
    right_child: PageId,
}

pub struct PrivateInternal {
    height: u8,
    first_child: PageId,
    separators: Vec<OwnedSeparator>,
    page_size: PageSizeCandidate,
    payload_bytes: usize,
}

pub struct InternalSplit {
    left: PrivateInternal,
    right: PrivateInternal,
    promoted: Vec<u8>,
}

impl InternalSplit {
    pub fn left(&self) -> &PrivateInternal {
        &self.left
    }
    pub fn right(&self) -> &PrivateInternal {
        &self.right
    }
    pub fn separator_key(&self) -> &[u8] {
        &self.promoted
    }
}

impl PrivateInternal {
    pub fn merge(&self, bridge: &[u8], right: &Self) -> Result<Self, TreeError> {
        Self::from_separators(
            self.height,
            self.first_child,
            &self.combined(bridge, right)?,
            self.page_size,
        )
    }

    pub fn merge_siblings(
        &mut self,
        old_left: PageId,
        old_right: PageId,
        merged: PageId,
    ) -> Result<(), TreeError> {
        let index = self.sibling_index(old_left, old_right)?;
        let mut separators = self.borrowed_separators(0)?;
        separators.remove(index);
        let first_child = if index == 0 {
            merged
        } else {
            separators
                .get_mut(index - 1)
                .ok_or(TreeError::EntryIndex)?
                .right_child = merged;
            self.first_child
        };
        let replacement =
            Self::from_separators(self.height, first_child, &separators, self.page_size)?;
        *self = replacement;
        Ok(())
    }

    fn combined<'a>(
        &'a self,
        bridge: &'a [u8],
        right: &'a Self,
    ) -> Result<Vec<InternalSeparator<'a>>, TreeError> {
        if self.page_size != right.page_size {
            return Err(TreeError::GeometryMismatch);
        }
        if self.height != right.height {
            return Err(TreeError::HeightMismatch);
        }
        validate_key(bridge)?;
        if self
            .separators
            .last()
            .is_some_and(|separator| separator.key.as_slice() >= bridge)
            || right
                .separators
                .first()
                .is_some_and(|separator| separator.key.as_slice() <= bridge)
        {
            return Err(TreeError::KeyOrder);
        }
        let mut separators = self.borrowed_separators(right.separator_count() + 1)?;
        separators.push(InternalSeparator {
            key: bridge,
            right_child: right.first_child,
        });
        for index in 0..right.separator_count() {
            separators.push(right.separator(index)?);
        }
        let mut children = std::collections::HashSet::new();
        children.try_reserve(separators.len() + 1)?;
        children.insert(self.first_child.slot);
        for separator in &separators {
            if !children.insert(separator.right_child.slot) {
                return Err(TreeError::DuplicateChild);
            }
        }
        Ok(separators)
    }

    pub fn redistribute(&self, bridge: &[u8], right: &Self) -> Result<InternalSplit, TreeError> {
        Self::partition(
            self.height,
            self.first_child,
            &self.combined(bridge, right)?,
            self.page_size,
        )
    }

    fn sibling_index(&self, left: PageId, right: PageId) -> Result<usize, TreeError> {
        for index in 0..self.separator_count() {
            if self.child(index)? == left && self.child(index + 1)? == right {
                return Ok(index);
            }
        }
        Err(TreeError::ChildNotFound)
    }

    pub fn replace_siblings(
        &mut self,
        old_left: PageId,
        old_right: PageId,
        new_left: PageId,
        key: &[u8],
        new_right: PageId,
    ) -> Result<(), TreeError> {
        let index = self.sibling_index(old_left, old_right)?;
        let mut separators = self.borrowed_separators(0)?;
        let first_child = if index == 0 {
            new_left
        } else {
            separators
                .get_mut(index - 1)
                .ok_or(TreeError::EntryIndex)?
                .right_child = new_left;
            self.first_child
        };
        *separators.get_mut(index).ok_or(TreeError::EntryIndex)? = InternalSeparator {
            key,
            right_child: new_right,
        };
        let replacement =
            Self::from_separators(self.height, first_child, &separators, self.page_size)?;
        *self = replacement;
        Ok(())
    }

    pub fn split_insert(
        &self,
        left_child: PageId,
        key: &[u8],
        right_child: PageId,
    ) -> Result<InternalSplit, TreeError> {
        let index = self.insertion_index(left_child, key, right_child)?;
        if self.payload_bytes + 24 + key.len()
            <= self.page_size.bytes() as usize - PAGE_HEADER_BYTES
        {
            return Err(TreeError::SplitNotRequired);
        }
        let mut separators = self.borrowed_separators(1)?;
        separators.insert(index, InternalSeparator { key, right_child });
        Self::partition(self.height, self.first_child, &separators, self.page_size)
    }

    fn borrowed_separators(
        &self,
        additional: usize,
    ) -> Result<Vec<InternalSeparator<'_>>, TreeError> {
        let mut separators = Vec::new();
        separators.try_reserve_exact(self.separator_count() + additional)?;
        for index in 0..self.separator_count() {
            separators.push(self.separator(index)?);
        }
        Ok(separators)
    }

    fn from_separators(
        height: u8,
        first_child: PageId,
        separators: &[InternalSeparator<'_>],
        page_size: PageSizeCandidate,
    ) -> Result<Self, TreeError> {
        let mut node = Self::new(height, first_child, page_size)?;
        let mut left = first_child;
        for separator in separators {
            node.insert_separator(left, separator.key, separator.right_child)?;
            left = separator.right_child;
        }
        Ok(node)
    }

    fn partition(
        height: u8,
        first_child: PageId,
        separators: &[InternalSeparator<'_>],
        page_size: PageSizeCandidate,
    ) -> Result<InternalSplit, TreeError> {
        let total: usize = separators
            .iter()
            .map(|separator| 24 + separator.key.len())
            .sum();
        let budget = page_size.bytes() as usize - PAGE_HEADER_BYTES - 32;
        let mut prefix = 0usize;
        let mut best = None;
        for (index, separator) in separators.iter().enumerate() {
            let weight = 24 + separator.key.len();
            let suffix = total - prefix - weight;
            if index > 0
                && index + 1 < separators.len()
                && prefix <= budget
                && suffix <= budget
                && best.is_none_or(|(_, difference)| prefix.abs_diff(suffix) < difference)
            {
                best = Some((index, prefix.abs_diff(suffix)));
            }
            prefix += weight;
        }
        let (pivot, _) = best.ok_or(TreeError::RebalanceImpossible)?;
        let separator = separators.get(pivot).ok_or(TreeError::EntryIndex)?;
        Ok(InternalSplit {
            left: Self::from_separators(
                height,
                first_child,
                separators.get(..pivot).ok_or(TreeError::EntryIndex)?,
                page_size,
            )?,
            right: Self::from_separators(
                height,
                separator.right_child,
                separators.get(pivot + 1..).ok_or(TreeError::EntryIndex)?,
                page_size,
            )?,
            promoted: copy_bytes(separator.key)?,
        })
    }
    pub fn new(
        height: u8,
        first_child: PageId,
        page_size: PageSizeCandidate,
    ) -> Result<Self, TreeError> {
        if !(2..=MAX_TREE_HEIGHT).contains(&height) {
            return Err(TreeError::InvalidHeight);
        }
        encode_page_id(first_child)?;
        Ok(Self {
            height,
            first_child,
            separators: Vec::new(),
            page_size,
            payload_bytes: 32,
        })
    }

    pub fn from_node(
        node: &InternalNode<'_>,
        page_size: PageSizeCandidate,
    ) -> Result<Self, TreeError> {
        let mut private = Self::new(node.height(), node.first_child(), page_size)?;
        let mut left = node.first_child();
        for index in 0..node.separator_count() {
            let separator = node.separator(index)?;
            private.insert_separator(left, separator.key, separator.right_child)?;
            left = separator.right_child;
        }
        Ok(private)
    }

    pub fn height(&self) -> u8 {
        self.height
    }
    pub fn first_child(&self) -> PageId {
        self.first_child
    }
    pub fn page_size(&self) -> PageSizeCandidate {
        self.page_size
    }
    pub fn payload_bytes(&self) -> usize {
        self.payload_bytes
    }
    pub fn separator_count(&self) -> usize {
        self.separators.len()
    }
    pub fn child(&self, index: usize) -> Result<PageId, TreeError> {
        if index == 0 {
            Ok(self.first_child)
        } else {
            Ok(self.separator(index - 1)?.right_child)
        }
    }
    pub fn separator(&self, index: usize) -> Result<InternalSeparator<'_>, TreeError> {
        self.separators
            .get(index)
            .map(|separator| InternalSeparator {
                key: &separator.key,
                right_child: separator.right_child,
            })
            .ok_or(TreeError::EntryIndex)
    }

    fn insertion_index(
        &self,
        left_child: PageId,
        key: &[u8],
        right_child: PageId,
    ) -> Result<usize, TreeError> {
        validate_key(key)?;
        encode_page_id(right_child)?;
        let mut found = None;
        for index in 0..=self.separator_count() {
            let child = self.child(index)?;
            if child == left_child {
                found = Some(index);
            }
            if child.slot == right_child.slot {
                return Err(TreeError::DuplicateChild);
            }
        }
        let index = found.ok_or(TreeError::ChildNotFound)?;
        if index > 0 && self.separator(index - 1)?.key >= key {
            return Err(TreeError::KeyOrder);
        }
        if index < self.separator_count() && self.separator(index)?.key <= key {
            return Err(TreeError::KeyOrder);
        }
        Ok(index)
    }

    pub fn insert_separator(
        &mut self,
        left_child: PageId,
        key: &[u8],
        right_child: PageId,
    ) -> Result<(), TreeError> {
        let index = self.insertion_index(left_child, key, right_child)?;
        let payload_bytes = self
            .payload_bytes
            .checked_add(24 + key.len())
            .filter(|size| *size <= self.page_size.bytes() as usize - PAGE_HEADER_BYTES)
            .ok_or(TreeError::PageFull)?;
        let separator = OwnedSeparator {
            key: copy_bytes(key)?,
            right_child,
        };
        self.separators.try_reserve(1)?;
        self.separators.insert(index, separator);
        self.payload_bytes = payload_bytes;
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, TreeError> {
        let mut separators = Vec::new();
        separators.try_reserve_exact(self.separator_count())?;
        for index in 0..self.separator_count() {
            separators.push(self.separator(index)?);
        }
        InternalNode::encode(self.height, self.first_child, &separators, self.page_size)
    }
}

impl fmt::Debug for PrivateInternal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PrivateInternal")
            .field("height", &self.height)
            .field("separators", &self.separators.len())
            .field("payload_bytes", &self.payload_bytes)
            .finish_non_exhaustive()
    }
}
