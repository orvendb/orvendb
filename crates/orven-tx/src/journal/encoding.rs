use std::num::NonZeroU64;

use orven_branch::{BranchHead, BranchIdentity};
use orven_core::{Revision, scope::DatabaseScope};
use orven_storage::{
    PageSizeCandidate,
    tree::{LocalTreeRoot, TreeRoot},
};

use super::JournalError;

pub(crate) struct Encoder(pub(crate) Vec<u8>);
impl Encoder {
    pub(crate) fn raw(&mut self, bytes: &[u8]) -> Result<(), JournalError> {
        if self
            .0
            .len()
            .checked_add(bytes.len())
            .is_none_or(|length| length > super::MAX_JOURNAL_RECORD_BYTES)
        {
            return Err(JournalError::Limit);
        }
        self.0.try_reserve(bytes.len())?;
        self.0.extend_from_slice(bytes);
        Ok(())
    }
    pub(crate) fn u64(&mut self, value: u64) -> Result<(), JournalError> {
        self.raw(&value.to_le_bytes())
    }
    pub(crate) fn text(&mut self, value: &str) -> Result<(), JournalError> {
        if value.is_empty() || value.len() > 128 {
            return Err(JournalError::Limit);
        }
        self.raw(&(value.len() as u16).to_le_bytes())?;
        self.raw(value.as_bytes())
    }
    pub(crate) fn root(&mut self, root: &TreeRoot) -> Result<(), JournalError> {
        self.text(root.store_id().as_str())?;
        self.text(root.database().namespace.as_str())?;
        self.text(root.database().database.as_str())?;
        self.u64(root.page_size().bytes())?;
        self.raw(
            &root
                .local()
                .encode()
                .map_err(|_| JournalError::Corruption)?,
        )
    }
    pub(crate) fn head(&mut self, head: &BranchHead) -> Result<(), JournalError> {
        self.root(head.root())?;
        self.raw(&head.revision().to_bytes())?;
        self.u64(head.generation().get())
    }
}

pub(crate) struct Decoder<'a>(pub(crate) &'a [u8]);
impl<'a> Decoder<'a> {
    pub(crate) fn take(&mut self, count: usize) -> Result<&'a [u8], JournalError> {
        let bytes = self.0.get(..count).ok_or(JournalError::Incomplete)?;
        self.0 = self.0.get(count..).ok_or(JournalError::Incomplete)?;
        Ok(bytes)
    }
    pub(crate) fn u64(&mut self) -> Result<u64, JournalError> {
        Ok(u64::from_le_bytes(
            self.take(8)?
                .try_into()
                .map_err(|_| JournalError::Corruption)?,
        ))
    }
    pub(crate) fn nonzero(&mut self) -> Result<NonZeroU64, JournalError> {
        NonZeroU64::new(self.u64()?).ok_or(JournalError::Sequence)
    }
    pub(crate) fn text(&mut self) -> Result<&'a str, JournalError> {
        let length = u16::from_le_bytes(
            self.take(2)?
                .try_into()
                .map_err(|_| JournalError::Corruption)?,
        ) as usize;
        if length == 0 || length > 128 {
            return Err(JournalError::Corruption);
        }
        std::str::from_utf8(self.take(length)?).map_err(|_| JournalError::Corruption)
    }
    pub(crate) fn root(&mut self) -> Result<TreeRoot, JournalError> {
        let store = self.text()?.parse().map_err(|_| JournalError::Corruption)?;
        let namespace = self.text()?.parse().map_err(|_| JournalError::Corruption)?;
        let database = self.text()?.parse().map_err(|_| JournalError::Corruption)?;
        let size =
            PageSizeCandidate::try_from(self.u64()?).map_err(|_| JournalError::Corruption)?;
        let local = LocalTreeRoot::decode(self.take(24)?).map_err(|_| JournalError::Corruption)?;
        Ok(TreeRoot::new(
            store,
            DatabaseScope {
                namespace,
                database,
            },
            size,
            local,
        ))
    }
    pub(crate) fn head(&mut self) -> Result<BranchHead, JournalError> {
        let root = self.root()?;
        let revision = Revision::try_from(self.take(16)?).map_err(|_| JournalError::Corruption)?;
        Ok(BranchHead::new(root, revision, self.nonzero()?))
    }
    pub(crate) fn branch(&mut self) -> Result<BranchIdentity, JournalError> {
        let count = u16::from_le_bytes(
            self.take(2)?
                .try_into()
                .map_err(|_| JournalError::Corruption)?,
        ) as usize;
        if count > 512 {
            return Err(JournalError::Limit);
        }
        BranchIdentity::decode(self.take(count)?).map_err(|_| JournalError::Corruption)
    }
    pub(crate) fn finish(self) -> Result<(), JournalError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(JournalError::Corruption)
        }
    }
}
