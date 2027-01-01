use super::{
    KeyRange, LeafValue, OverflowReadLimits, OwnedLeafValue, TraversalLimits, TreeDiffPlan,
    TreeError, TreeReader, TreeRoot,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use std::{cmp::Ordering, ops::Bound};
#[derive(Clone, Copy)]
pub struct DiffKeyLimits {
    pub maximum_examined: usize,
    pub maximum_changes: usize,
    pub maximum_bytes: usize,
    pub maximum_pages: u64,
}
impl Default for DiffKeyLimits {
    fn default() -> Self {
        Self {
            maximum_examined: 4096,
            maximum_changes: 128,
            maximum_bytes: 4_194_304,
            maximum_pages: 4096,
        }
    }
}
#[derive(Clone)]
pub struct TreeDiffCursor {
    left: TreeRoot,
    right: TreeRoot,
    span: usize,
    after: Option<Vec<u8>>,
}
pub struct LeafKeyDifference {
    pub key: Vec<u8>,
    pub before: Option<OwnedLeafValue>,
    pub after: Option<OwnedLeafValue>,
}
pub struct TreeDiffPage {
    pub entries: Vec<LeafKeyDifference>,
    pub next: Option<TreeDiffCursor>,
    pub examined: usize,
    pub compared_bytes: usize,
}
fn bytes(value: Option<&OwnedLeafValue>) -> u64 {
    match value.map(OwnedLeafValue::as_value) {
        None => 0,
        Some(LeafValue::Inline(b)) => b.len() as u64,
        Some(LeafValue::Overflow(d)) => d.byte_length(),
    }
}
impl<R: PageReader + ?Sized> TreeReader<'_, R> {
    fn diff_value_equal(
        &self,
        left: Option<&OwnedLeafValue>,
        right: Option<&OwnedLeafValue>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<bool, TreeError> {
        match (
            left.map(OwnedLeafValue::as_value),
            right.map(OwnedLeafValue::as_value),
        ) {
            (None, None) => Ok(true),
            (Some(LeafValue::Inline(a)), Some(LeafValue::Inline(b))) => Ok(a == b),
            (Some(LeafValue::Overflow(a)), Some(LeafValue::Overflow(b))) if a == b => Ok(true),
            (None, _) | (_, None) => Ok(false),
            (Some(a), Some(b)) => {
                let materialize = |v: LeafValue<'_>| -> Result<Vec<u8>, TreeError> {
                    match v {
                        LeafValue::Inline(bytes) => Ok(bytes.to_vec()),
                        LeafValue::Overflow(d) => self.read_overflow(
                            d,
                            OverflowReadLimits::new(maximum as u64, d.page_count())?,
                            cancel,
                        ),
                    }
                };
                Ok(materialize(a)? == materialize(b)?)
            }
        }
    }
    pub fn diff_keys(
        &self,
        plan: &TreeDiffPlan,
        cursor: Option<&TreeDiffCursor>,
        limits: DiffKeyLimits,
        cancel: &CancellationToken,
    ) -> Result<TreeDiffPage, TreeError> {
        self.check_root(&plan.left)?;
        self.check_root(&plan.right)?;
        if !(1..=4096).contains(&limits.maximum_examined)
            || !(1..=256).contains(&limits.maximum_changes)
            || !(1024..=67_108_864).contains(&limits.maximum_bytes)
            || limits.maximum_pages == 0
            || limits.maximum_pages > 65536
        {
            return Err(TreeError::InvalidLimits);
        }
        if cursor.is_some_and(|c| {
            c.left != plan.left || c.right != plan.right || c.span >= plan.spans.len()
        }) {
            return Err(TreeError::StaleRoot);
        }
        let mut span = cursor.map_or(0, |c| c.span);
        let mut after = cursor.and_then(|c| c.after.clone());
        let mut page = TreeDiffPage {
            entries: Vec::new(),
            next: None,
            examined: 0,
            compared_bytes: 0,
        };
        while let Some(part) = plan.spans.get(span) {
            cancel.check()?;
            let full = part.range()?;
            let lower = after.as_deref().map_or(full.lower_bound(), Bound::Excluded);
            let range = || KeyRange::new(lower, full.upper_bound());
            let mut left = self.range_bounded(
                &plan.left,
                range()?,
                TraversalLimits::new(limits.maximum_pages)?,
                cancel.clone(),
            )?;
            let mut right = self.range_bounded(
                &plan.right,
                range()?,
                TraversalLimits::new(limits.maximum_pages)?,
                cancel.clone(),
            )?;
            let mut a = left.next().transpose()?;
            let mut b = right.next().transpose()?;
            while a.is_some() || b.is_some() {
                cancel.check()?;
                let size = bytes(a.as_ref().map(|e| &e.value))
                    .saturating_add(bytes(b.as_ref().map(|e| &e.value)));
                if page.examined >= limits.maximum_examined
                    || page.entries.len() >= limits.maximum_changes
                    || (page.compared_bytes as u64).saturating_add(size)
                        > limits.maximum_bytes as u64
                {
                    if page.examined == 0 {
                        return Err(TreeError::IteratorMemory);
                    }
                    page.next = Some(TreeDiffCursor {
                        left: plan.left.clone(),
                        right: plan.right.clone(),
                        span,
                        after,
                    });
                    return Ok(page);
                }
                let order = match (&a, &b) {
                    (Some(a), Some(b)) => a.key.cmp(&b.key),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => break,
                };
                let key = if order == Ordering::Greater {
                    b.as_ref().ok_or(TreeError::EntryIndex)?.key.clone()
                } else {
                    a.as_ref().ok_or(TreeError::EntryIndex)?.key.clone()
                };
                let before = if order != Ordering::Greater {
                    Some(a.take().ok_or(TreeError::EntryIndex)?.value)
                } else {
                    None
                };
                let next = if order != Ordering::Less {
                    Some(b.take().ok_or(TreeError::EntryIndex)?.value)
                } else {
                    None
                };
                let equal = self.diff_value_equal(
                    before.as_ref(),
                    next.as_ref(),
                    limits.maximum_bytes,
                    cancel,
                )?;
                page.examined += 1;
                page.compared_bytes = page
                    .compared_bytes
                    .saturating_add((bytes(before.as_ref()) + bytes(next.as_ref())) as usize);
                after = Some(key.clone());
                if !equal {
                    page.entries.push(LeafKeyDifference {
                        key,
                        before,
                        after: next,
                    });
                }
                if order != Ordering::Greater {
                    a = left.next().transpose()?;
                }
                if order != Ordering::Less {
                    b = right.next().transpose()?;
                }
            }
            span += 1;
            after = None;
        }
        Ok(page)
    }
}
