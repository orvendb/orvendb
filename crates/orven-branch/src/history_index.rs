use crate::catalog::{check_identity, inline};
use crate::{BranchCatalog, BranchError, BranchIdentity, CatalogEdit, CommitHistory};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{KeyRange, LeafValue, TraversalLimits};
use std::ops::Bound;
pub(crate) fn revision_key(
    branch: &BranchIdentity,
    revision: Revision,
) -> Result<Vec<u8>, BranchError> {
    let mut key = vec![b'R'];
    key.extend_from_slice(&branch.bytes()?);
    key.extend_from_slice(&revision.to_bytes());
    Ok(key)
}
pub struct HistoryPage {
    pub entries: Vec<CommitHistory>,
    pub next: Option<u64>,
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub(crate) fn index_history(
        &mut self,
        entry: &CommitHistory,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        let key = revision_key(
            entry.snapshot.source_branch(),
            entry.snapshot.reference().revision,
        )?;
        let value = entry.generation.to_be_bytes();
        if let Some(bytes) = inline(self.tree.lookup(&key, cancel)?)? {
            if bytes != value {
                return Err(BranchError::InvalidEncoding);
            }
        } else {
            self.tree.insert(&key, LeafValue::Inline(&value), cancel)?;
        }
        let mut reverse = vec![b'Y'];
        reverse.extend_from_slice(entry.snapshot.reference().snapshot.as_str().as_bytes());
        let target = crate::history::history_key(entry.snapshot.source_branch(), entry.generation)?;
        if let Some(bytes) = inline(self.tree.lookup(&reverse, cancel)?)? {
            if bytes != target {
                return Err(BranchError::InvalidEncoding);
            }
        } else {
            self.tree
                .insert(&reverse, LeafValue::Inline(&target), cancel)?;
        }
        self.index_history_time(entry, cancel)?;
        Ok(())
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn history_revision(
        &self,
        branch: &BranchIdentity,
        revision: Revision,
        cancel: &CancellationToken,
    ) -> Result<Option<CommitHistory>, BranchError> {
        check_identity(self.root(), branch)?;
        let Some(bytes) = inline(self.reader.lookup_root(
            self.root(),
            &revision_key(branch, revision)?,
            cancel,
        )?)?
        else {
            return Ok(None);
        };
        let generation = u64::from_be_bytes(
            bytes
                .as_slice()
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        );
        let entry = self
            .history_generation(branch, generation, cancel)?
            .ok_or(BranchError::InvalidEncoding)?;
        if entry.snapshot.reference().revision != revision {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(Some(entry))
    }
    pub fn history_page(
        &self,
        branch: &BranchIdentity,
        after: Option<u64>,
        maximum: usize,
        cancel: &CancellationToken,
    ) -> Result<HistoryPage, BranchError> {
        check_identity(self.root(), branch)?;
        if !(1..=256).contains(&maximum) {
            return Err(BranchError::InvalidLimit);
        }
        let mut prefix = vec![b'H'];
        prefix.extend_from_slice(&branch.bytes()?);
        let span = KeyRange::prefix(&prefix)?;
        let after = after
            .map(|g| crate::history::history_key(branch, g))
            .transpose()?;
        let range = KeyRange::new(
            after
                .as_ref()
                .map_or(Bound::Included(prefix.as_slice()), |k| {
                    Bound::Excluded(k.as_slice())
                }),
            span.upper_bound(),
        )?;
        let mut entries = Vec::new();
        for item in self
            .reader
            .range_bounded(
                self.root(),
                range,
                TraversalLimits::new(4096)?,
                cancel.clone(),
            )?
            .take(maximum + 1)
        {
            let item = item?;
            let LeafValue::Inline(bytes) = item.value.as_value() else {
                return Err(BranchError::InvalidEncoding);
            };
            let entry = CommitHistory::decode(bytes)?;
            if crate::history::history_key(entry.snapshot.source_branch(), entry.generation)?
                != item.key
                || entry.snapshot.source_branch() != branch
            {
                return Err(BranchError::InvalidEncoding);
            }
            entries.push(entry);
        }
        let next = if entries.len() > maximum {
            entries.pop();
            Some(
                entries
                    .last()
                    .ok_or(BranchError::InvalidEncoding)?
                    .generation,
            )
        } else {
            None
        };
        Ok(HistoryPage { entries, next })
    }
}
