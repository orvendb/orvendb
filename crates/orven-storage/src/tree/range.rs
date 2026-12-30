use std::ops::Bound;
use std::{collections::HashSet, fmt, iter::FusedIterator};

use orven_core::{
    cancellation::CancellationToken,
    page::{PageId, PageReader},
};

use super::{
    InternalNode, KeyRange, LeafNode, LeafSearch, MAX_TREE_HEIGHT, OwnedLeafValue, TraversalLimits,
    TreeError, TreeReader, TreeRoot, private_leaf::copy_bytes, walk::Fence,
};
use crate::PageReadBuffer;

pub struct RangeEntry {
    pub key: Vec<u8>,
    pub value: OwnedLeafValue,
}
impl fmt::Debug for RangeEntry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RangeEntry")
            .field("key_bytes", &self.key.len())
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}

struct Pending {
    page: PageId,
    height: u8,
    fence: Fence,
}
struct Frame {
    buffer: PageReadBuffer,
    height: u8,
    fence: Fence,
    position: usize,
}
enum Step {
    Skip,
    Descend(Pending),
    Yield(RangeEntry),
    Pop,
}

pub struct RangeResume {
    root: TreeRoot,
    bounds: KeyRange,
    descending: bool,
}
impl RangeResume {
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn after_key(&self) -> Option<&[u8]> {
        self.bounds.start(self.descending)
    }
    pub fn descending(&self) -> bool {
        self.descending
    }
}
impl fmt::Debug for RangeResume {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RangeResume")
            .field("descending", &self.descending)
            .finish_non_exhaustive()
    }
}

pub struct RangeIter<'reader, 'source, R: PageReader + ?Sized> {
    reader: &'reader TreeReader<'source, R>,
    root: TreeRoot,
    cancel: CancellationToken,
    limits: TraversalLimits,
    stack: Vec<Frame>,
    seen: HashSet<u64>,
    pending: Option<Pending>,
    reads: u64,
    done: bool,
    descending: bool,
    bounds: KeyRange,
    last_key: Option<Vec<u8>>,
}

impl<'source, R: PageReader + ?Sized> TreeReader<'source, R> {
    pub fn resume_range<'reader>(
        &'reader self,
        root: &TreeRoot,
        resume: &RangeResume,
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        cancel.check()?;
        self.check_root(root)?;
        if !root.same_version(&resume.root) {
            return Err(TreeError::StaleRoot);
        }
        self.range_ordered(
            root,
            KeyRange::new(resume.bounds.lower_bound(), resume.bounds.upper_bound())?,
            limits,
            cancel,
            resume.descending,
        )
    }
    pub fn range_prefix<'reader>(
        &'reader self,
        root: &TreeRoot,
        prefix: &[u8],
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        self.range_bounded(root, KeyRange::prefix(prefix)?, limits, cancel)
    }
    pub fn range_prefix_reverse<'reader>(
        &'reader self,
        root: &TreeRoot,
        prefix: &[u8],
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        self.range_bounded_reverse(root, KeyRange::prefix(prefix)?, limits, cancel)
    }
    pub fn range<'reader>(
        &'reader self,
        root: &TreeRoot,
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        self.range_bounded(root, KeyRange::all(), limits, cancel)
    }

    pub fn range_reverse<'reader>(
        &'reader self,
        root: &TreeRoot,
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        self.range_bounded_reverse(root, KeyRange::all(), limits, cancel)
    }

    pub fn range_bounded<'reader>(
        &'reader self,
        root: &TreeRoot,
        bounds: KeyRange,
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        self.range_ordered(root, bounds, limits, cancel, false)
    }
    pub fn range_bounded_reverse<'reader>(
        &'reader self,
        root: &TreeRoot,
        bounds: KeyRange,
        limits: TraversalLimits,
        cancel: CancellationToken,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        self.range_ordered(root, bounds, limits, cancel, true)
    }

    fn range_ordered<'reader>(
        &'reader self,
        root: &TreeRoot,
        bounds: KeyRange,
        limits: TraversalLimits,
        cancel: CancellationToken,
        descending: bool,
    ) -> Result<RangeIter<'reader, 'source, R>, TreeError> {
        cancel.check()?;
        self.check_root(root)?;
        Ok(RangeIter {
            reader: self,
            root: root.clone(),
            cancel,
            limits,
            stack: Vec::new(),
            seen: HashSet::new(),
            pending: root
                .local()
                .page_id()
                .filter(|_| !bounds.is_empty())
                .map(|page| Pending {
                    page,
                    height: root.local().height(),
                    fence: Fence::default(),
                }),
            reads: 0,
            done: false,
            descending,
            bounds,
            last_key: None,
        })
    }
}

impl<R: PageReader + ?Sized> RangeIter<'_, '_, R> {
    pub fn cancel(&mut self) {
        self.cancel.cancel();
        self.release_buffers();
    }
    pub fn buffered_page_count(&self) -> usize {
        self.stack.len()
    }
    fn release_buffers(&mut self) {
        self.stack = Vec::new();
        self.seen = HashSet::new();
        self.pending = None;
    }
    pub fn resume_token(&self) -> Result<Option<RangeResume>, TreeError> {
        let Some(key) = self.last_key.as_deref() else {
            return Ok(None);
        };
        let bounds = if self.descending {
            KeyRange::new(self.bounds.lower_bound(), Bound::Excluded(key))?
        } else {
            KeyRange::new(Bound::Excluded(key), self.bounds.upper_bound())?
        };
        Ok(Some(RangeResume {
            root: self.root.clone(),
            bounds,
            descending: self.descending,
        }))
    }
    fn start_position(&self, buffer: &PageReadBuffer, height: u8) -> Result<usize, TreeError> {
        let Some(key) = self.bounds.start(self.descending) else {
            return Ok(0);
        };
        if key.is_empty() {
            return Ok(if self.descending {
                if height == 1 {
                    LeafNode::decode(buffer.payload())?.entry_count()
                } else {
                    InternalNode::decode(buffer.payload())?.separator_count() + 1
                }
            } else {
                0
            });
        }
        if height == 1 {
            let leaf = LeafNode::decode(buffer.payload())?;
            let position = match leaf.search(key)? {
                LeafSearch::Found(index) => {
                    if self.descending {
                        leaf.entry_count() - index - 1
                    } else {
                        index
                    }
                }
                LeafSearch::InsertAt(index) => {
                    if self.descending {
                        leaf.entry_count() - index
                    } else {
                        index
                    }
                }
            };
            return Ok(position);
        }
        let node = InternalNode::decode(buffer.payload())?;
        let mut lower = 0;
        let mut upper = node.separator_count();
        while lower < upper {
            let middle = lower + (upper - lower) / 2;
            if node.separator(middle)?.key <= key {
                lower = middle + 1;
            } else {
                upper = middle;
            }
        }
        Ok(if self.descending {
            node.separator_count() - lower
        } else {
            lower
        })
    }
    fn finish(&mut self) {
        self.release_buffers();
        self.done = true;
    }
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
    pub fn page_reads(&self) -> u64 {
        self.reads
    }

    fn advance(&mut self) -> Result<Option<RangeEntry>, TreeError> {
        loop {
            self.cancel.check()?;
            if let Some(Pending {
                page,
                height,
                fence,
            }) = self.pending.take()
            {
                if self.reads >= self.limits.maximum_pages {
                    return Err(TreeError::TraversalLimit);
                }
                self.reads += 1;
                self.seen.try_reserve(1)?;
                if !self.seen.insert(page.slot) {
                    return Err(TreeError::AtPage {
                        page,
                        source: Box::new(TreeError::Cycle),
                    });
                }
                if self.stack.len() >= MAX_TREE_HEIGHT as usize {
                    return Err(TreeError::DepthLimit);
                }
                let buffer = self.reader.read_node(page, height, &fence, &self.cancel)?;
                let position = self.start_position(&buffer, height)?;
                self.stack.try_reserve(1)?;
                self.stack.push(Frame {
                    buffer,
                    height,
                    fence,
                    position,
                });
            }
            let Some(frame) = self.stack.last_mut() else {
                return Ok(None);
            };
            let step = if frame.height == 1 {
                let leaf = LeafNode::decode(frame.buffer.payload())?;
                if frame.position >= leaf.entry_count() {
                    Step::Pop
                } else {
                    let index = if self.descending {
                        leaf.entry_count() - 1 - frame.position
                    } else {
                        frame.position
                    };
                    let entry = leaf.entry(index)?;
                    if !self.bounds.contains(entry.key) {
                        frame.position += 1;
                        if (self.descending && self.bounds.before(entry.key))
                            || (!self.descending && self.bounds.after(entry.key))
                        {
                            return Ok(None);
                        }
                        continue;
                    }
                    let entry = RangeEntry {
                        key: copy_bytes(entry.key)?,
                        value: OwnedLeafValue::copy(entry.value)?,
                    };
                    frame.position += 1;
                    Step::Yield(entry)
                }
            } else {
                let node = InternalNode::decode(frame.buffer.payload())?;
                if frame.position > node.separator_count() {
                    Step::Pop
                } else {
                    let index = if self.descending {
                        node.separator_count() - frame.position
                    } else {
                        frame.position
                    };
                    let page = if index == 0 {
                        node.first_child()
                    } else {
                        node.separator(index - 1)?.right_child
                    };
                    let fence = frame.fence.internal_child(&node, index)?;
                    frame.position += 1;
                    if !self.bounds.intersects(&fence) {
                        Step::Skip
                    } else {
                        Step::Descend(Pending {
                            page,
                            height: frame.height - 1,
                            fence,
                        })
                    }
                }
            };
            match step {
                Step::Skip => (),
                Step::Descend(child) => self.pending = Some(child),
                Step::Yield(entry) => {
                    let key = copy_bytes(&entry.key)?;
                    self.cancel.check()?;
                    self.last_key = Some(key);
                    return Ok(Some(entry));
                }
                Step::Pop => {
                    self.stack.pop();
                }
            }
        }
    }
}

impl<R: PageReader + ?Sized> Iterator for RangeIter<'_, '_, R> {
    type Item = Result<RangeEntry, TreeError>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.done {
            return None;
        }
        match self.advance() {
            Ok(Some(entry)) => Some(Ok(entry)),
            Ok(None) => {
                self.finish();
                None
            }
            Err(error) => {
                self.finish();
                Some(Err(error))
            }
        }
    }
}
impl<R: PageReader + ?Sized> FusedIterator for RangeIter<'_, '_, R> {}
