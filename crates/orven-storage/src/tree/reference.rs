use orven_core::{identifier::StoreId, scope::DatabaseScope};

use super::{LocalTreeRoot, LookupValue, TreeError, TreeReader};
use crate::PageSizeCandidate;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeRoot {
    store: StoreId,
    database: DatabaseScope,
    page_size: PageSizeCandidate,
    local: LocalTreeRoot,
}

impl TreeRoot {
    pub fn same_version(&self, other: &Self) -> bool {
        self == other
    }
    pub fn new(
        store: StoreId,
        database: DatabaseScope,
        page_size: PageSizeCandidate,
        local: LocalTreeRoot,
    ) -> Self {
        Self {
            store,
            database,
            page_size,
            local,
        }
    }
    pub fn store_id(&self) -> &StoreId {
        &self.store
    }
    pub fn database(&self) -> &DatabaseScope {
        &self.database
    }
    pub fn page_size(&self) -> PageSizeCandidate {
        self.page_size
    }
    pub fn local(&self) -> LocalTreeRoot {
        self.local
    }
}

impl<R: orven_core::page::PageReader + ?Sized> TreeReader<'_, R> {
    pub(crate) fn check_root(&self, root: &TreeRoot) -> Result<(), TreeError> {
        if root.store_id() != &self.store || root.database() != &self.database {
            return Err(TreeError::StoreMismatch);
        }
        if root.page_size() != self.page_size {
            return Err(TreeError::GeometryMismatch);
        }
        Ok(())
    }

    pub fn lookup_root(
        &self,
        root: &TreeRoot,
        key: &[u8],
        cancellation: &orven_core::cancellation::CancellationToken,
    ) -> Result<Option<LookupValue>, TreeError> {
        self.check_root(root)?;
        self.lookup(root.local(), key, cancellation)
            .map_err(|source| source.with_integrity(root, root.local().page_id()))
    }
}
