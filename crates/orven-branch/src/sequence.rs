use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{LeafValue, Mutation};

use super::{
    BranchCatalog, BranchError, BranchIdentity, CatalogEdit,
    catalog::{branch_key, check_identity, inline},
};

pub(crate) fn sequence_key(identity: &BranchIdentity) -> Result<Vec<u8>, BranchError> {
    let mut key = branch_key(identity)?;
    *key.first_mut().ok_or(BranchError::InvalidEncoding)? = b'C';
    Ok(key)
}
fn decode(bytes: &[u8]) -> Result<u64, BranchError> {
    let value = u64::from_le_bytes(bytes.try_into().map_err(|_| BranchError::InvalidEncoding)?);
    if value == 0 {
        return Err(BranchError::InvalidEncoding);
    }
    Ok(value)
}
pub(crate) struct SequenceUpdate {
    key: Vec<u8>,
    value: [u8; 8],
    exists: bool,
}
impl SequenceUpdate {
    pub(crate) fn mutation(&self) -> Mutation<'_> {
        if self.exists {
            Mutation::Replace(&self.key, LeafValue::Inline(&self.value))
        } else {
            Mutation::Insert(&self.key, LeafValue::Inline(&self.value))
        }
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn change_sequence(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<u64, BranchError> {
        check_identity(&self.root, identity)?;
        if self.read_entry(identity, cancel)?.is_none() {
            return Err(BranchError::BranchMissing);
        }
        Ok(inline(
            self.reader
                .lookup_root(&self.root, &sequence_key(identity)?, cancel)?,
        )?
        .map(|bytes| decode(&bytes))
        .transpose()?
        .unwrap_or(0))
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub(crate) fn sequence_update(
        &mut self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<SequenceUpdate, BranchError> {
        let key = sequence_key(identity)?;
        let old = inline(self.tree.lookup(&key, cancel)?)?
            .map(|bytes| decode(&bytes))
            .transpose()?;
        let next = old
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(BranchError::SequenceExhausted)?;
        Ok(SequenceUpdate {
            key,
            value: next.to_le_bytes(),
            exists: old.is_some(),
        })
    }
}
