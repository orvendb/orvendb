use std::collections::HashMap;

use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{LeafValue, Mutation};

use super::{
    BranchCatalog, BranchError, BranchIdentity, BranchMetadata, CatalogEdit,
    catalog::{branch_key, check_identity, inline, order_key},
};

pub(crate) fn validate_index<R: PageReader + ?Sized>(
    catalog: &BranchCatalog<'_, '_, R>,
    entries: &HashMap<[u8; 16], super::BranchCatalogEntry>,
    cancel: &CancellationToken,
) -> Result<(), BranchError> {
    let mut ordered = Vec::new();
    ordered.try_reserve_exact(entries.len())?;
    ordered.extend(entries.values());
    ordered.sort_unstable_by_key(|entry| entry.metadata().creation_order());
    let mut expected = HashMap::new();
    let mut present = 0usize;
    for entry in ordered {
        cancel.check()?;
        let metadata = entry.metadata();
        let depth = if let Some(parent) = metadata.lineage().parent() {
            expected
                .get(&parent.bytes()?)
                .copied()
                .and_then(|depth: u32| depth.checked_add(1))
                .ok_or(BranchError::InvalidEncoding)?
        } else {
            0
        };
        if depth > 4096 {
            return Err(BranchError::DepthExceeded);
        }
        expected.try_reserve(1)?;
        expected.insert(metadata.identity().bytes()?, depth);
        match catalog.ancestry_depth(metadata.identity(), cancel) {
            Ok(stored) => {
                present += 1;
                if stored != depth {
                    return Err(BranchError::InvalidEncoding);
                }
            }
            Err(BranchError::DepthUnavailable) => (),
            Err(error) => return Err(error),
        }
    }
    if present != 0 && present != entries.len() {
        return Err(BranchError::InvalidEncoding);
    }
    Ok(())
}

pub(crate) fn depth_key(identity: &BranchIdentity) -> Result<Vec<u8>, BranchError> {
    let mut key = branch_key(identity)?;
    *key.first_mut().ok_or(BranchError::InvalidEncoding)? = b'D';
    Ok(key)
}
fn decode(bytes: &[u8]) -> Result<u32, BranchError> {
    let depth = u32::from_le_bytes(bytes.try_into().map_err(|_| BranchError::InvalidEncoding)?);
    if depth > 4096 {
        return Err(BranchError::InvalidEncoding);
    }
    Ok(depth)
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn ancestry_depth(
        &self,
        identity: &BranchIdentity,
        cancel: &CancellationToken,
    ) -> Result<u32, BranchError> {
        check_identity(&self.root, identity)?;
        let bytes = inline(
            self.reader
                .lookup_root(&self.root, &depth_key(identity)?, cancel)?,
        )?
        .ok_or(BranchError::DepthUnavailable)?;
        decode(&bytes)
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub(crate) fn insertion_depth(
        &mut self,
        metadata: &BranchMetadata,
        maximum_ancestor_reads: usize,
        cancel: &CancellationToken,
    ) -> Result<u32, BranchError> {
        if maximum_ancestor_reads == 0 || maximum_ancestor_reads > 65536 {
            return Err(BranchError::InvalidLimit);
        }
        let maximum = inline(self.tree.lookup(b"V", cancel)?)?
            .map(|bytes| decode(&bytes))
            .transpose()?
            .unwrap_or(4096);
        let depth = if let Some(parent) = metadata.lineage().parent() {
            let entry = self
                .read_entry(parent, cancel)?
                .ok_or(BranchError::MissingParent)?;
            if entry.metadata().creation_order() >= metadata.creation_order() {
                return Err(BranchError::InvalidParent);
            }
            let bytes = inline(self.tree.lookup(&depth_key(parent)?, cancel)?)?
                .ok_or(BranchError::DepthUnavailable)?;
            decode(&bytes)?
                .checked_add(1)
                .ok_or(BranchError::DepthExceeded)?
        } else {
            0
        };
        if depth > maximum {
            return Err(BranchError::DepthExceeded);
        }
        Ok(depth)
    }
    pub fn rebuild_depth_index(
        &mut self,
        maximum_depth: u32,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if maximum_depth > 4096 {
            return Err(BranchError::InvalidLimit);
        }
        let mut depths = HashMap::new();
        let mut records = Vec::new();
        for order in 1..=self.state.maximum_order {
            cancel.check()?;
            let id = inline(self.tree.lookup(&order_key(order), cancel)?)?
                .ok_or(BranchError::InvalidEncoding)?;
            let identity = BranchIdentity::from_bytes(
                self.tree.base().store_id().clone(),
                self.tree.base().database().clone(),
                id.as_slice()
                    .try_into()
                    .map_err(|_| BranchError::InvalidEncoding)?,
            )?;
            let entry = self
                .read_entry(&identity, cancel)?
                .ok_or(BranchError::InvalidEncoding)?;
            if entry.metadata().creation_order().get() != order {
                return Err(BranchError::InvalidEncoding);
            }
            let depth = if let Some(parent) = entry.metadata().lineage().parent() {
                depths
                    .get(&parent.bytes()?)
                    .copied()
                    .and_then(|depth: u32| depth.checked_add(1))
                    .ok_or(BranchError::InvalidParent)?
            } else {
                0
            };
            if depth > maximum_depth {
                return Err(BranchError::DepthExceeded);
            }
            depths.try_reserve(1)?;
            depths.insert(identity.bytes()?, depth);
            let key = depth_key(&identity)?;
            let exists = self.tree.lookup(&key, cancel)?.is_some();
            records.try_reserve(1)?;
            records.push((key, depth.to_le_bytes(), exists));
        }
        let limit = maximum_depth.to_le_bytes();
        let exists = self.tree.lookup(b"V", cancel)?.is_some();
        let mut operations = Vec::new();
        operations.try_reserve_exact(records.len() + 1)?;
        for (key, value, exists) in &records {
            operations.push(if *exists {
                Mutation::Replace(key, LeafValue::Inline(value))
            } else {
                Mutation::Insert(key, LeafValue::Inline(value))
            });
        }
        operations.push(if exists {
            Mutation::Replace(b"V", LeafValue::Inline(&limit))
        } else {
            Mutation::Insert(b"V", LeafValue::Inline(&limit))
        });
        self.tree.apply_batch(&operations, cancel)?;
        Ok(())
    }
}
