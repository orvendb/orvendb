use crate::catalog::{check_identity, inline};
use crate::{BranchCatalog, BranchError, BranchIdentity, CatalogEdit, CommitHistory};
use orven_core::{cancellation::CancellationToken, clock::Timestamp, page::PageReader};
use orven_storage::tree::{KeyRange, LeafValue, TraversalLimits};
use std::ops::Bound;
pub(crate) fn time_key(
    branch: &BranchIdentity,
    at: Timestamp,
    generation: u64,
) -> Result<Vec<u8>, BranchError> {
    let mut key = vec![b'J'];
    key.extend_from_slice(&branch.bytes()?);
    key.extend_from_slice(&((at.unix_micros() as u64) ^ (1u64 << 63)).to_be_bytes());
    key.extend_from_slice(&generation.to_be_bytes());
    Ok(key)
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub(crate) fn index_history_time(
        &mut self,
        entry: &CommitHistory,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if let Some(at) = entry.recorded_at {
            let key = time_key(entry.snapshot.source_branch(), at, entry.generation)?;
            let value = entry.generation.to_be_bytes();
            if let Some(bytes) = inline(self.tree.lookup(&key, cancel)?)? {
                if bytes != value {
                    return Err(BranchError::InvalidEncoding);
                }
            } else {
                self.tree.insert(&key, LeafValue::Inline(&value), cancel)?;
            }
        }
        Ok(())
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn history_as_of_time(
        &self,
        branch: &BranchIdentity,
        at: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<Option<CommitHistory>, BranchError> {
        check_identity(self.root(), branch)?;
        let mut prefix = vec![b'J'];
        prefix.extend_from_slice(&branch.bytes()?);
        let end = time_key(branch, at, u64::MAX)?;
        let range = KeyRange::new(Bound::Included(&prefix), Bound::Included(&end))?;
        let Some(item) = self
            .reader
            .range_bounded_reverse(
                self.root(),
                range,
                TraversalLimits::new(4096)?,
                cancel.clone(),
            )?
            .next()
        else {
            return Ok(None);
        };
        let item = item?;
        let LeafValue::Inline(bytes) = item.value.as_value() else {
            return Err(BranchError::InvalidEncoding);
        };
        let generation =
            u64::from_be_bytes(bytes.try_into().map_err(|_| BranchError::InvalidEncoding)?);
        let entry = self
            .history_generation(branch, generation, cancel)?
            .ok_or(BranchError::InvalidEncoding)?;
        if time_key(
            branch,
            entry.recorded_at.ok_or(BranchError::InvalidEncoding)?,
            generation,
        )? != item.key
        {
            return Err(BranchError::InvalidEncoding);
        }
        Ok(Some(entry))
    }
}
