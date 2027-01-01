use orven_catalog::RootKey;
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{LeafValue, LookupValue, OwnedLeafValue};

use crate::{
    Transaction, TransactionAccess, TransactionError,
    reads::{check_key, copy_bytes},
};

pub struct WriteEntry {
    pub(crate) root: RootKey,
    pub(crate) key: Vec<u8>,
    pub(crate) before: Option<OwnedLeafValue>,
    pub(crate) after: Option<Vec<u8>>,
    bytes: usize,
}

impl WriteEntry {
    pub(crate) fn materialize_before<R: PageReader + ?Sized>(
        &mut self,
        reader: &orven_storage::tree::TreeReader<'_, R>,
        remaining: usize,
        cancel: &CancellationToken,
    ) -> Result<usize, TransactionError> {
        let Some(OwnedLeafValue::Overflow(descriptor)) = self.before.as_ref() else {
            return Ok(0);
        };
        let descriptor = *descriptor;
        if descriptor.byte_length() > remaining as u64 {
            return Err(TransactionError::Limit);
        }
        let bytes = reader.read_overflow(
            descriptor,
            orven_storage::tree::OverflowReadLimits::new(
                remaining as u64,
                descriptor.page_count(),
            )?,
            cancel,
        )?;
        let added = bytes.len();
        self.bytes = self
            .bytes
            .checked_add(added)
            .ok_or(TransactionError::Limit)?;
        self.before = Some(OwnedLeafValue::Inline(bytes));
        Ok(added)
    }
    pub fn memory_bytes(&self) -> usize {
        size_of::<Self>()
            + self.root.name().len()
            + self.key.capacity()
            + self.after.as_ref().map_or(0, Vec::capacity)
            + match &self.before {
                Some(OwnedLeafValue::Inline(bytes)) => bytes.capacity(),
                _ => 0,
            }
    }
    pub fn root_key(&self) -> &RootKey {
        &self.root
    }
    pub fn key(&self) -> &[u8] {
        &self.key
    }
    pub fn before(&self) -> Option<LeafValue<'_>> {
        self.before.as_ref().map(OwnedLeafValue::as_value)
    }
    pub fn after(&self) -> Option<&[u8]> {
        self.after.as_deref()
    }
}

fn before_bytes(before: &Option<OwnedLeafValue>) -> usize {
    match before {
        Some(OwnedLeafValue::Inline(bytes)) => bytes.len(),
        _ => 0,
    }
}

fn unchanged(before: &Option<OwnedLeafValue>, after: Option<&[u8]>) -> bool {
    match (before, after) {
        (None, None) => true,
        (Some(OwnedLeafValue::Inline(before)), Some(after)) => before == after,
        _ => false,
    }
}

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn write_set(&self) -> &[WriteEntry] {
        &self.writes
    }

    pub fn tracked_bytes(&self) -> usize {
        self.read_bytes + self.write_bytes
    }

    pub fn stage(
        &mut self,
        root: &RootKey,
        key: &[u8],
        after: Option<&[u8]>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        if root.kind() == orven_catalog::RootKind::Internal && root.name().starts_with("dc_") {
            return Err(orven_decision::DecisionError::Denied.into());
        }
        if root.kind() == orven_catalog::RootKind::Collection {
            let active = crate::state_root("active")?;
            if (self.roots.get(&active).is_some() || self.writes.iter().any(|w| w.root == active))
                && self
                    .read_bytes(&active, root.name().as_bytes(), 65536, cancel)?
                    .is_some()
            {
                return Err(TransactionError::ScopeMismatch);
            }
            let records = crate::state_root("records")?;
            if key.len() <= 128
                && (self.roots.get(&records).is_some()
                    || self.writes.iter().any(|w| w.root == records))
                && self
                    .read_bytes(
                        &records,
                        &crate::lifecycle_storage::record_key(root.name(), key),
                        65536,
                        cancel,
                    )?
                    .is_some()
            {
                return Err(TransactionError::ScopeMismatch);
            }
        }
        if root.kind() == orven_catalog::RootKind::Collection
            && (self
                .roots
                .get(&crate::lifecycle_storage::lifecycle_root("active_policy")?)
                .is_some()
                || self
                    .writes
                    .iter()
                    .any(|e| e.root_key().name() == "lc_active_policy"))
            && self
                .read_bytes(
                    &crate::lifecycle_storage::lifecycle_root("active_policy")?,
                    root.name().as_bytes(),
                    65536,
                    cancel,
                )?
                .is_some()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        if root.kind() == orven_catalog::RootKind::Collection
            && key.len() <= 128
            && (self
                .roots
                .get(&crate::lifecycle_storage::lifecycle_root("records")?)
                .is_some()
                || self.writes.iter().any(|e| {
                    e.root_key().name() == "lc_records"
                        && e.root_key().kind() == orven_catalog::RootKind::Internal
                }))
            && self
                .read_bytes(
                    &crate::lifecycle_storage::lifecycle_root("records")?,
                    &crate::lifecycle_storage::record_key(root.name(), key),
                    65536,
                    cancel,
                )?
                .is_some()
        {
            return Err(TransactionError::ScopeMismatch);
        }
        if root.kind() == orven_catalog::RootKind::Internal
            && (root.name().starts_with("lc_")
                || root.name().starts_with("dp_")
                || root.name().starts_with("sm_"))
        {
            return Err(TransactionError::ScopeMismatch);
        }
        if (root.kind() == orven_catalog::RootKind::Index && root.name().starts_with("ix_"))
            || root == &orven_index::metadata_root()?
        {
            return Err(orven_index::IndexError::Definition.into());
        }
        self.stage_internal(root, key, after, cancel)
    }
    pub(crate) fn stage_internal(
        &mut self,
        root: &RootKey,
        key: &[u8],
        after: Option<&[u8]>,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        cancel.check()?;
        if self.access != TransactionAccess::ReadWrite {
            return Err(TransactionError::ReadOnly);
        }
        if self.root_removals.contains(root) {
            return Err(orven_catalog::CatalogError::Missing.into());
        }
        check_key(key)?;
        self.mutation_epoch = self
            .mutation_epoch
            .checked_add(1)
            .ok_or(TransactionError::Limit)?;
        if let Some(bytes) = after
            && bytes.len() > self.limits.maximum_bytes()
        {
            return Err(TransactionError::Limit);
        }
        if let Some(index) = self
            .writes
            .iter()
            .position(|entry| &entry.root == root && entry.key == key)
        {
            let entry = self.writes.get(index).ok_or(TransactionError::Poisoned)?;
            let new_bytes = entry.bytes - entry.after.as_ref().map_or(0, Vec::len)
                + after.map_or(0, <[u8]>::len);
            let next = self.write_bytes - entry.bytes + new_bytes;
            if unchanged(&entry.before, after) {
                self.write_bytes -= self.writes.remove(index).bytes;
            } else {
                if self.read_bytes + next > self.limits.maximum_bytes {
                    return Err(TransactionError::Limit);
                }
                let after = after.map(copy_bytes).transpose()?;
                cancel.check()?;
                let entry = self
                    .writes
                    .get_mut(index)
                    .ok_or(TransactionError::Poisoned)?;
                entry.after = after;
                entry.bytes = new_bytes;
                self.write_bytes = next;
            }
            return Ok(());
        }
        let before = self
            .read_snapshot(root, key, cancel)?
            .value
            .map(|value| match value {
                LookupValue::Inline(bytes) => OwnedLeafValue::Inline(bytes.into_vec()),
                LookupValue::Overflow(descriptor) => OwnedLeafValue::Overflow(descriptor),
            });
        if unchanged(&before, after) {
            return Ok(());
        }
        let bytes = std::mem::size_of::<WriteEntry>()
            + root.name().len()
            + key.len()
            + before_bytes(&before)
            + after.map_or(0, <[u8]>::len);
        if self.writes.len() >= self.limits.maximum_keys
            || self.tracked_bytes() + bytes > self.limits.maximum_bytes
        {
            return Err(TransactionError::Limit);
        }
        self.writes.try_reserve(1)?;
        let entry = WriteEntry {
            root: root.clone(),
            key: copy_bytes(key)?,
            before,
            after: after.map(copy_bytes).transpose()?,
            bytes,
        };
        cancel.check()?;
        self.writes.push(entry);
        self.write_bytes += bytes;
        Ok(())
    }
}
