use orven_core::identifier::StoreId;
use orven_core::page::PageId;

use crate::{PageError, encode_page_id};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PageCacheKey {
    store: StoreId,
    page: PageId,
}

impl PageCacheKey {
    pub fn new(store: StoreId, page: PageId) -> Result<Self, PageError> {
        encode_page_id(page)?;
        Ok(Self { store, page })
    }
    pub fn store_id(&self) -> &StoreId {
        &self.store
    }
    pub fn page_id(&self) -> PageId {
        self.page
    }
}
