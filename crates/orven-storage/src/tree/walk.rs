use orven_core::{
    cancellation::CancellationToken,
    page::{PageId, PageReader},
};

use super::{InternalNode, LeafNode, LeafValue, TreeError, TreeReader, private_leaf::copy_bytes};
use crate::{PageReadBuffer, PageType};

#[derive(Clone, Copy, Debug)]
pub struct TraversalLimits {
    pub(crate) maximum_pages: u64,
}
impl TraversalLimits {
    pub fn new(maximum_pages: u64) -> Result<Self, TreeError> {
        if maximum_pages == 0 || maximum_pages > 1_048_576 {
            return Err(TreeError::InvalidLimits);
        }
        Ok(Self { maximum_pages })
    }
}
impl Default for TraversalLimits {
    fn default() -> Self {
        Self {
            maximum_pages: 65536,
        }
    }
}

#[derive(Default)]
pub(crate) struct Fence {
    pub(crate) lower: Option<Vec<u8>>,
    pub(crate) upper: Option<Vec<u8>>,
}

impl Fence {
    pub(crate) fn buffer_bytes(&self) -> usize {
        self.lower.as_ref().map_or(0, Vec::capacity) + self.upper.as_ref().map_or(0, Vec::capacity)
    }
    pub(crate) fn internal_child(
        &self,
        node: &InternalNode<'_>,
        index: usize,
    ) -> Result<Self, TreeError> {
        if index > node.separator_count() {
            return Err(TreeError::EntryIndex);
        }
        let lower = if index == 0 {
            self.lower.as_deref()
        } else {
            Some(node.separator(index - 1)?.key)
        };
        let upper = if index == node.separator_count() {
            self.upper.as_deref()
        } else {
            Some(node.separator(index)?.key)
        };
        Ok(Self {
            lower: lower.map(copy_bytes).transpose()?,
            upper: upper.map(copy_bytes).transpose()?,
        })
    }
    pub(crate) fn check(&self, first: &[u8], last: &[u8]) -> Result<(), TreeError> {
        if self
            .lower
            .as_ref()
            .is_some_and(|lower| first < lower.as_slice())
            || self
                .upper
                .as_ref()
                .is_some_and(|upper| last >= upper.as_slice())
        {
            return Err(TreeError::KeyRange);
        }
        Ok(())
    }
    pub(crate) fn child(&self, keys: &[Vec<u8>], index: usize) -> Result<Self, TreeError> {
        if index > keys.len() {
            return Err(TreeError::EntryIndex);
        }
        let lower = if index == 0 {
            self.lower.as_deref()
        } else {
            Some(keys.get(index - 1).ok_or(TreeError::EntryIndex)?.as_slice())
        };
        let upper = if index == keys.len() {
            self.upper.as_deref()
        } else {
            Some(keys.get(index).ok_or(TreeError::EntryIndex)?.as_slice())
        };
        Ok(Self {
            lower: lower.map(copy_bytes).transpose()?,
            upper: upper.map(copy_bytes).transpose()?,
        })
    }
}

impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    pub(crate) fn read_node(
        &self,
        page: PageId,
        height: u8,
        fence: &Fence,
        cancel: &CancellationToken,
    ) -> Result<PageReadBuffer, TreeError> {
        let buffer = self.read_frame(page, cancel)?;
        let result = (|| {
            if height == 1 {
                if buffer.header().page_type()? != PageType::Leaf {
                    return Err(TreeError::NodeType);
                }
                let leaf = LeafNode::decode(buffer.payload())?;
                if leaf.entry_count() == 0 {
                    return Err(TreeError::MalformedLeaf);
                }
                fence.check(leaf.entry(0)?.key, leaf.entry(leaf.entry_count() - 1)?.key)?;
                for index in 0..leaf.entry_count() {
                    if let LeafValue::Overflow(value) = leaf.entry(index)?.value {
                        value.check_page_size(self.page_size)?;
                    }
                }
            } else {
                if buffer.header().page_type()? != PageType::Internal {
                    return Err(TreeError::NodeType);
                }
                let node = InternalNode::decode(buffer.payload())?;
                if node.height() != height {
                    return Err(TreeError::HeightMismatch);
                }
                fence.check(
                    node.separator(0)?.key,
                    node.separator(node.separator_count() - 1)?.key,
                )?;
            }
            Ok(())
        })();
        result.map_err(|source| TreeError::AtPage {
            page,
            source: Box::new(source),
        })?;
        Ok(buffer)
    }
}
