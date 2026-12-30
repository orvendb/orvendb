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

impl PrivateInternal {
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
