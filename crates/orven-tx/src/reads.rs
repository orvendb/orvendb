use orven_branch::{BranchIdentity, HeadVersion};
use orven_catalog::RootKey;
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::{LookupValue, MAX_KEY_BYTES};

use crate::{Transaction, TransactionError};

#[derive(Clone, Debug)]
pub struct KeyRevision {
    pub(crate) head: HeadVersion,
    pub(crate) root: RootKey,
    pub(crate) key: Vec<u8>,
}

impl KeyRevision {
    pub fn branch(&self) -> &BranchIdentity {
        self.head.identity()
    }
    pub fn head_version(&self) -> &HeadVersion {
        &self.head
    }
    pub fn root_key(&self) -> &RootKey {
        &self.root
    }
    pub fn key(&self) -> &[u8] {
        &self.key
    }
}

pub struct ReadObservation {
    root: RootKey,
    key: Vec<u8>,
    revision: Option<Revision>,
}

impl ReadObservation {
    pub fn root_key(&self) -> &RootKey {
        &self.root
    }
    pub fn key(&self) -> &[u8] {
        &self.key
    }
    pub fn revision(&self) -> Option<Revision> {
        self.revision
    }
}

pub struct TransactionRead {
    pub value: Option<LookupValue>,
    pub revision: Option<KeyRevision>,
    pub source: ReadSource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadSource {
    Snapshot,
    Staged,
}

pub(crate) fn copy_bytes(bytes: &[u8]) -> Result<Vec<u8>, TransactionError> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len())?;
    copy.extend_from_slice(bytes);
    Ok(copy)
}

pub(crate) fn check_key(key: &[u8]) -> Result<(), TransactionError> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(TransactionError::InvalidKey);
    }
    Ok(())
}

impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub fn read_bytes(
        &mut self,
        root: &RootKey,
        key: &[u8],
        maximum_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<u8>>, TransactionError> {
        if maximum_bytes == 0 {
            return Err(TransactionError::Limit);
        }
        let maximum_bytes = maximum_bytes.min(self.limits.maximum_bytes());
        match self.read(root, key, cancel)?.value {
            None => Ok(None),
            Some(LookupValue::Inline(bytes)) => {
                if bytes.len() > maximum_bytes {
                    return Err(TransactionError::Limit);
                }
                Ok(Some(bytes.into_vec()))
            }
            Some(LookupValue::Overflow(descriptor)) => {
                if descriptor.byte_length() > maximum_bytes as u64 {
                    return Err(TransactionError::Limit);
                }
                Ok(Some(self.reader.read_overflow(
                    descriptor,
                    orven_storage::tree::OverflowReadLimits::new(
                        maximum_bytes as u64,
                        descriptor.page_count(),
                    )?,
                    cancel,
                )?))
            }
        }
    }
    pub fn read(
        &mut self,
        root: &RootKey,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<TransactionRead, TransactionError> {
        cancel.check()?;
        check_key(key)?;
        if let Some(entry) = self
            .writes
            .iter()
            .find(|entry| entry.root_key() == root && entry.key() == key)
        {
            let value = entry
                .after()
                .map(|bytes| {
                    copy_bytes(bytes).map(|bytes| LookupValue::Inline(bytes.into_boxed_slice()))
                })
                .transpose()?;
            return Ok(TransactionRead {
                value,
                revision: None,
                source: ReadSource::Staged,
            });
        }
        self.read_snapshot(root, key, cancel)
    }

    pub fn read_set(&self) -> &[ReadObservation] {
        &self.reads
    }

    pub fn read_snapshot(
        &mut self,
        root: &RootKey,
        key: &[u8],
        cancel: &CancellationToken,
    ) -> Result<TransactionRead, TransactionError> {
        cancel.check()?;
        check_key(key)?;
        let previous = self
            .reads
            .iter()
            .any(|entry| entry.root_key() == root && entry.key() == key);
        let charge = std::mem::size_of::<ReadObservation>() + root.name().len() + key.len();
        if !previous
            && (self.reads.len().saturating_add(self.predicates.len()) >= self.limits.maximum_keys
                || self
                    .read_bytes
                    .checked_add(self.write_bytes)
                    .and_then(|bytes| bytes.checked_add(charge))
                    .is_none_or(|bytes| bytes > self.limits.maximum_bytes))
        {
            return Err(TransactionError::Limit);
        }
        let value = match self.roots.get(root) {
            Some(tree) => self.reader.lookup_root(tree, key, cancel)?,
            None => None,
        };
        let revision = if value.is_some() {
            Some(KeyRevision {
                head: self.expected.clone(),
                root: root.clone(),
                key: copy_bytes(key)?,
            })
        } else {
            None
        };
        if !previous {
            self.reads.try_reserve(1)?;
            let observation = ReadObservation {
                root: root.clone(),
                key: copy_bytes(key)?,
                revision: value.as_ref().map(|_| self.expected.head().revision()),
            };
            cancel.check()?;
            self.reads.push(observation);
            self.read_bytes += charge;
        }
        Ok(TransactionRead {
            value,
            revision,
            source: ReadSource::Snapshot,
        })
    }
}
