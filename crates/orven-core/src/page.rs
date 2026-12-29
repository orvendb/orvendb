use std::num::NonZeroU64;
use std::sync::Arc;

use crate::Result;
use crate::budget::ResourceBudget;
use crate::cancellation::CancellationToken;
use crate::identifier::{StoreId, TransactionId};
use crate::scope::{BranchScope, DatabaseScope};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct PageId {
    pub slot: u64,
    pub generation: NonZeroU64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PageAddress {
    pub store: StoreId,
    pub database: DatabaseScope,
    pub page: PageId,
}

pub trait PageReader: Send + Sync {
    fn read_page(
        &self,
        address: &PageAddress,
        cancellation: &CancellationToken,
    ) -> Result<Arc<[u8]>>;
}

pub trait PageStore: PageReader {
    type Batch: PrivatePageBatch;

    fn begin_write(
        &self,
        scope: BranchScope,
        transaction: TransactionId,
        budget: ResourceBudget,
        cancellation: CancellationToken,
    ) -> Result<Self::Batch>;
}

pub trait PrivatePageBatch: Send + Sized {
    type Prepared: PreparedPageBatch;

    fn scope(&self) -> &BranchScope;
    fn transaction(&self) -> &TransactionId;
    fn write_page(&mut self, bytes: &[u8]) -> Result<PageId>;
    fn prepare(self) -> Result<Self::Prepared>;
    fn abort(self) -> Result<()>;
}

pub trait PreparedPageBatch: Send {
    fn scope(&self) -> &BranchScope;
    fn transaction(&self) -> &TransactionId;
}

pub const CAPABILITY: crate::capability::CapabilityStatus =
    crate::capability::CapabilityStatus::ContractOnly;
