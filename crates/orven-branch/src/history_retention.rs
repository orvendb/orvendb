use crate::catalog::inline;
use crate::encoding::{Decoder, Encoder};
use crate::{BranchCatalog, BranchError, CatalogEdit};
use orven_core::{
    cancellation::CancellationToken,
    page::PageReader,
    scope::{DatabaseScope, SnapshotReference},
};
use orven_storage::tree::LeafValue;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryOperation {
    ConfigureRetention,
    ExpireHistory,
    PlaceHold,
    ReleaseHold,
    DeleteSnapshot,
}
pub struct HistoryRequirement {
    pub operation: HistoryOperation,
    pub database: DatabaseScope,
    pub snapshot: Option<SnapshotReference>,
    pub name: Option<String>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HistoryRetention {
    pub keep_last: u64,
    pub maximum_age_micros: u64,
    pub maximum_batch: u16,
}
impl HistoryRetention {
    pub fn validate(self) -> Result<(), BranchError> {
        if !(1..=65536).contains(&self.keep_last)
            || !(1..=315_576_000_000_000).contains(&self.maximum_age_micros)
            || !(1..=256).contains(&self.maximum_batch)
        {
            return Err(BranchError::InvalidLimit);
        }
        Ok(())
    }
    pub fn encode(self) -> Result<Vec<u8>, BranchError> {
        self.validate()?;
        let mut e = Encoder::new(b"ORHR")?;
        e.raw(&self.keep_last.to_be_bytes())?;
        e.raw(&self.maximum_age_micros.to_be_bytes())?;
        e.raw(&self.maximum_batch.to_be_bytes())?;
        Ok(e.finish())
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        let mut d = Decoder::new(bytes, b"ORHR")?;
        let keep_last = u64::from_be_bytes(
            d.raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        );
        let maximum_age_micros = u64::from_be_bytes(
            d.raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        );
        let maximum_batch = u16::from_be_bytes(
            d.raw(2)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        );
        d.finish()?;
        let value = Self {
            keep_last,
            maximum_age_micros,
            maximum_batch,
        };
        value.validate()?;
        Ok(value)
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn history_retention(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Option<HistoryRetention>, BranchError> {
        inline(self.reader.lookup_root(self.root(), b"F", cancel)?)?
            .map(|b| HistoryRetention::decode(&b))
            .transpose()
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn configure_history_retention(
        &mut self,
        policy: HistoryRetention,
        authorize: &mut dyn FnMut(&HistoryRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        policy.validate()?;
        if self.history_retention_lock.is_some_and(|p| p != policy) {
            return Err(BranchError::InvalidState);
        }
        if !authorize(&HistoryRequirement {
            operation: HistoryOperation::ConfigureRetention,
            database: self.tree.base().database().clone(),
            snapshot: None,
            name: None,
        }) {
            return Err(BranchError::ScopeMismatch);
        }
        self.history_put(b"F", &policy.encode()?, cancel)?;
        Ok(())
    }
}

impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub(crate) fn history_put(
        &mut self,
        key: &[u8],
        bytes: &[u8],
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if self.tree.lookup(key, cancel)?.is_some() {
            self.tree.replace(key, LeafValue::Inline(bytes), cancel)?;
        } else {
            self.tree.insert(key, LeafValue::Inline(bytes), cancel)?;
        }
        Ok(())
    }
}
