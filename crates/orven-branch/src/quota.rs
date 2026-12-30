use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::tree::LeafValue;

use super::{
    BranchCatalog, BranchError, CatalogEdit,
    catalog::inline,
    encoding::{Decoder, Encoder},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchQuota {
    maximum_retained_branches: u64,
}
impl BranchQuota {
    pub fn new(maximum_retained_branches: u64) -> Result<Self, BranchError> {
        if maximum_retained_branches == 0 || maximum_retained_branches > 65536 {
            return Err(BranchError::InvalidLimit);
        }
        Ok(Self {
            maximum_retained_branches,
        })
    }
    pub fn maximum_retained_branches(self) -> u64 {
        self.maximum_retained_branches
    }
    fn encode(self) -> Result<Vec<u8>, BranchError> {
        let mut encoder = Encoder::new(b"ORQU")?;
        encoder.raw(&self.maximum_retained_branches.to_le_bytes())?;
        Ok(encoder.finish())
    }
    fn decode(bytes: &[u8]) -> Result<Self, BranchError> {
        let mut decoder = Decoder::new(bytes, b"ORQU")?;
        let maximum = u64::from_le_bytes(
            decoder
                .raw(8)?
                .try_into()
                .map_err(|_| BranchError::InvalidEncoding)?,
        );
        decoder.finish()?;
        Self::new(maximum).map_err(|_| BranchError::InvalidEncoding)
    }
}
impl<R: PageReader + ?Sized> BranchCatalog<'_, '_, R> {
    pub fn quota(&self, cancel: &CancellationToken) -> Result<Option<BranchQuota>, BranchError> {
        inline(self.reader.lookup_root(&self.root, b"U", cancel)?)?
            .map(|bytes| BranchQuota::decode(&bytes))
            .transpose()
    }
}
impl<R: PageReader + ?Sized> CatalogEdit<'_, '_, R> {
    pub fn quota(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Option<BranchQuota>, BranchError> {
        inline(self.tree.lookup(b"U", cancel)?)?
            .map(|bytes| BranchQuota::decode(&bytes))
            .transpose()
    }
    pub fn set_quota(
        &mut self,
        quota: BranchQuota,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        if !self.state.exists {
            return Err(BranchError::MissingMain);
        }
        if quota.maximum_retained_branches < self.state.maximum_order {
            return Err(BranchError::QuotaExceeded);
        }
        let exists = self.quota(cancel)?.is_some();
        let bytes = quota.encode()?;
        if exists {
            self.tree.replace(b"U", LeafValue::Inline(&bytes), cancel)?;
        } else {
            self.tree.insert(b"U", LeafValue::Inline(&bytes), cancel)?;
        }
        Ok(())
    }
    pub(crate) fn check_capacity(
        &mut self,
        additional: u64,
        cancel: &CancellationToken,
    ) -> Result<(), BranchError> {
        let maximum = self
            .quota(cancel)?
            .map_or(65536, |quota| quota.maximum_retained_branches);
        if self
            .state
            .maximum_order
            .checked_add(additional)
            .is_none_or(|count| count > maximum)
        {
            return Err(BranchError::QuotaExceeded);
        }
        Ok(())
    }
}
