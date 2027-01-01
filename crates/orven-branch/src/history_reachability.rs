use crate::catalog::{check_identity, inline};
use crate::{BranchCatalog, BranchError, CommitHistory, NamedCheckpoint, RetentionHold};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{LeafValue, TraversalLimits, TreeRoot};
pub struct HistoricReachability {
    pub retained_history_roots: Vec<TreeRoot>,
    pub checkpoint_roots: Vec<TreeRoot>,
    pub holds: usize,
    pub expired_entries: usize,
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn historic_reachability(
        &self,
        cancel: &CancellationToken,
    ) -> Result<HistoricReachability, BranchError> {
        let mut result = HistoricReachability {
            retained_history_roots: Vec::new(),
            checkpoint_roots: Vec::new(),
            holds: 0,
            expired_entries: 0,
        };
        for item in self
            .reader
            .range_prefix(
                self.root(),
                b"H",
                TraversalLimits::new(65536)?,
                cancel.clone(),
            )?
            .take(65537)
        {
            let item = item?;
            let LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let history = CommitHistory::decode(bytes)?;
            let reference = history.snapshot.reference();
            check_identity(self.root(), history.snapshot.source_branch())?;
            if item.key
                != crate::history::history_key(
                    history.snapshot.source_branch(),
                    history.generation,
                )?
            {
                return Err(BranchError::InvalidEncoding);
            }
            let reverse = [b"Y".as_slice(), reference.snapshot.as_str().as_bytes()].concat();
            if history.expired {
                result.expired_entries += 1;
                if self.read_snapshot(reference, cancel)?.is_some()
                    || self
                        .reader
                        .lookup_root(self.root(), &reverse, cancel)?
                        .is_some()
                {
                    return Err(BranchError::InvalidEncoding);
                }
            } else {
                if self.read_snapshot(reference, cancel)?.as_ref() != Some(&history.snapshot)
                    || inline(self.reader.lookup_root(self.root(), &reverse, cancel)?)?.as_deref()
                        != Some(item.key.as_slice())
                {
                    return Err(BranchError::InvalidEncoding);
                }
                result.retained_history_roots.try_reserve(1)?;
                result
                    .retained_history_roots
                    .push(history.snapshot.root().clone());
            }
            if result.expired_entries + result.retained_history_roots.len() > 65536 {
                return Err(BranchError::RegistryLimit);
            }
        }
        for item in self
            .reader
            .range_prefix(
                self.root(),
                b"X",
                TraversalLimits::new(65536)?,
                cancel.clone(),
            )?
            .take(65537)
        {
            let item = item?;
            let LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let checkpoint = NamedCheckpoint::decode(bytes)?;
            let reverse = [
                b"Z".as_slice(),
                checkpoint.snapshot.reference().snapshot.as_str().as_bytes(),
            ]
            .concat();
            if self.named_checkpoint(&checkpoint.name, cancel)?.as_ref() != Some(&checkpoint)
                || item.key != crate::checkpoint::checkpoint_key(&checkpoint.name)?
                || inline(self.reader.lookup_root(self.root(), &reverse, cancel)?)?.as_deref()
                    != Some(item.key.as_slice())
                || result.checkpoint_roots.len() >= 65536
            {
                return Err(BranchError::InvalidEncoding);
            }
            result.checkpoint_roots.try_reserve(1)?;
            result
                .checkpoint_roots
                .push(checkpoint.snapshot.root().clone());
        }
        let mut counts = std::collections::HashMap::<String, u16>::new();
        for item in self
            .reader
            .range_prefix(
                self.root(),
                b"K",
                TraversalLimits::new(65536)?,
                cancel.clone(),
            )?
            .take(65537)
        {
            let item = item?;
            let LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let hold = RetentionHold::decode(bytes)?;
            if hold.snapshot.database != *self.root().database()
                || self.read_snapshot(&hold.snapshot, cancel)?.is_none()
                || item.key != crate::history_holds::key(&hold.snapshot, &hold.name)?
                || result.holds >= 65536
            {
                return Err(BranchError::InvalidEncoding);
            }
            let total = counts
                .entry(hold.snapshot.snapshot.as_str().into())
                .or_default();
            *total = total
                .checked_add(1)
                .filter(|n| *n <= 64)
                .ok_or(BranchError::InvalidEncoding)?;
            result.holds += 1;
        }
        let mut counters = 0usize;
        for item in self
            .reader
            .range_prefix(
                self.root(),
                b"W",
                TraversalLimits::new(65536)?,
                cancel.clone(),
            )?
            .take(65537)
        {
            counters += 1;
            if counters > 65536 {
                return Err(BranchError::RegistryLimit);
            }
            let item = item?;
            let LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let name = std::str::from_utf8(item.key.get(1..).ok_or(BranchError::InvalidEncoding)?)
                .map_err(|_| BranchError::InvalidEncoding)?;
            let stored = crate::history_holds::count(Some(bytes.to_vec()))?;
            if counts.remove(name).unwrap_or(0) != stored {
                return Err(BranchError::InvalidEncoding);
            }
        }
        if !counts.is_empty() {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(result)
    }
}
