use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_storage::{AllocationOwner, tree::EditLimits};

use super::{
    BranchCatalog, BranchError, BranchIdentity, BranchSelector, BranchWrite, RootRegistry,
};

impl RootRegistry {
    pub fn begin_write<'reader, 'source, R: PageReader + ?Sized>(
        &self,
        catalog: &BranchCatalog<'reader, 'source, R>,
        identity: &BranchIdentity,
        owner: AllocationOwner,
        limits: EditLimits,
        cancel: &CancellationToken,
    ) -> Result<BranchWrite<'reader, 'source, R>, BranchError> {
        let pin = self.pin_transaction(identity, cancel)?;
        if !pin.reference().catalog_root().same_version(catalog.root()) {
            return Err(BranchError::StaleCatalog);
        }
        let selected = catalog.resolve(
            catalog.root().database(),
            BranchSelector::Id(identity),
            cancel,
        )?;
        let mut write = selected.edit(catalog.reader, owner, limits, cancel)?;
        write.pin = Some(pin);
        Ok(write)
    }
}
