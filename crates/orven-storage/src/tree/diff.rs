use super::{TreeError, TreeReader, TreeRoot};
use orven_core::{cancellation::CancellationToken, page::PageReader};
impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    pub fn diff_roots_equal(
        &self,
        left: &TreeRoot,
        right: &TreeRoot,
        cancel: &CancellationToken,
    ) -> Result<bool, TreeError> {
        cancel.check()?;
        self.check_root(left)?;
        self.check_root(right)?;
        Ok(left.same_version(right))
    }
}

use super::{InternalNode, KeyRange, LocalTreeRoot, walk::Fence};
use std::ops::Bound;
#[derive(Clone, Copy, Debug)]
pub struct TreeDiffLimits {
    pub maximum_pages: u64,
    pub maximum_spans: usize,
}
impl Default for TreeDiffLimits {
    fn default() -> Self {
        Self {
            maximum_pages: 4096,
            maximum_spans: 1024,
        }
    }
}
pub struct ChangedTreeSpan {
    lower: Option<Vec<u8>>,
    upper: Option<Vec<u8>>,
}
impl ChangedTreeSpan {
    pub fn range(&self) -> Result<KeyRange, TreeError> {
        KeyRange::new(
            self.lower
                .as_deref()
                .map_or(Bound::Unbounded, Bound::Included),
            self.upper
                .as_deref()
                .map_or(Bound::Unbounded, Bound::Excluded),
        )
    }
}
pub struct TreeDiffPlan {
    pub(crate) left: TreeRoot,
    pub(crate) right: TreeRoot,
    pub(crate) spans: Vec<ChangedTreeSpan>,
    pub internal_page_reads: u64,
    pub shared_subtrees: u64,
    pub equal_roots: bool,
}
impl TreeDiffPlan {
    pub fn left(&self) -> &TreeRoot {
        &self.left
    }
    pub fn right(&self) -> &TreeRoot {
        &self.right
    }
    pub fn spans(&self) -> &[ChangedTreeSpan] {
        &self.spans
    }
}
struct Pair {
    left: LocalTreeRoot,
    right: LocalTreeRoot,
    fence: Fence,
}
impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    pub fn plan_tree_diff(
        &self,
        left: &TreeRoot,
        right: &TreeRoot,
        limits: TreeDiffLimits,
        cancel: &CancellationToken,
    ) -> Result<TreeDiffPlan, TreeError> {
        if limits.maximum_pages == 0
            || limits.maximum_pages > 65536
            || limits.maximum_spans == 0
            || limits.maximum_spans > 4096
        {
            return Err(TreeError::InvalidLimits);
        }
        let equal_roots = self.diff_roots_equal(left, right, cancel)?;
        let mut plan = TreeDiffPlan {
            left: left.clone(),
            right: right.clone(),
            spans: Vec::new(),
            internal_page_reads: 0,
            shared_subtrees: 0,
            equal_roots,
        };
        if equal_roots {
            plan.shared_subtrees = u64::from(!left.local().is_empty());
            return Ok(plan);
        }
        let mut stack = vec![Pair {
            left: left.local(),
            right: right.local(),
            fence: Fence::default(),
        }];
        while let Some(pair) = stack.pop() {
            cancel.check()?;
            if pair.left == pair.right {
                if !pair.left.is_empty() {
                    plan.shared_subtrees = plan.shared_subtrees.saturating_add(1);
                }
                continue;
            }
            if pair.left.height() == pair.right.height() && pair.left.height() > 1 {
                if plan.internal_page_reads.saturating_add(2) > limits.maximum_pages {
                    return Err(TreeError::TraversalLimit);
                }
                let height = pair.left.height();
                let l = self.read_node(
                    pair.left.page_id().ok_or(TreeError::MalformedRoot)?,
                    height,
                    &pair.fence,
                    cancel,
                )?;
                let r = self.read_node(
                    pair.right.page_id().ok_or(TreeError::MalformedRoot)?,
                    height,
                    &pair.fence,
                    cancel,
                )?;
                plan.internal_page_reads += 2;
                let l = InternalNode::decode(l.payload())?;
                let r = InternalNode::decode(r.payload())?;
                let mut aligned = l.separator_count() == r.separator_count();
                if aligned {
                    for index in 0..l.separator_count() {
                        if l.separator(index)?.key != r.separator(index)?.key {
                            aligned = false;
                            break;
                        }
                    }
                }
                if aligned {
                    if stack.len().saturating_add(l.separator_count() + 1) > limits.maximum_spans {
                        return Err(TreeError::TraversalLimit);
                    }
                    for index in (0..=l.separator_count()).rev() {
                        let lc = if index == 0 {
                            l.first_child()
                        } else {
                            l.separator(index - 1)?.right_child
                        };
                        let rc = if index == 0 {
                            r.first_child()
                        } else {
                            r.separator(index - 1)?.right_child
                        };
                        stack.push(Pair {
                            left: LocalTreeRoot::node(lc, height - 1)?,
                            right: LocalTreeRoot::node(rc, height - 1)?,
                            fence: pair.fence.internal_child(&l, index)?,
                        });
                    }
                    continue;
                }
            }
            if plan.spans.len() >= limits.maximum_spans {
                return Err(TreeError::TraversalLimit);
            }
            plan.spans.try_reserve(1)?;
            plan.spans.push(ChangedTreeSpan {
                lower: pair.fence.lower,
                upper: pair.fence.upper,
            });
        }
        Ok(plan)
    }
}
