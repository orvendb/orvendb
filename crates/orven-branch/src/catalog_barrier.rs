use orven_core::cancellation::CancellationToken;
use orven_storage::tree::TreeRoot;

use crate::{BranchError, RootRegistry};

pub struct CatalogBarrier {
    pub(crate) registry: RootRegistry,
    pub(crate) root: TreeRoot,
}
impl CatalogBarrier {
    pub fn root(&self) -> &TreeRoot {
        &self.root
    }
}
impl RootRegistry {
    pub fn catalog_barrier(
        &self,
        cancel: &CancellationToken,
    ) -> Result<CatalogBarrier, BranchError> {
        cancel.check()?;
        let mut state = self.lock()?;
        if state.closed {
            return Err(BranchError::Closed);
        }
        if state.publication.is_some() || state.maintenance {
            return Err(BranchError::PublicationBusy);
        }
        state.maintenance = true;
        Ok(CatalogBarrier {
            registry: self.clone(),
            root: state.root.clone(),
        })
    }
}
impl Drop for CatalogBarrier {
    fn drop(&mut self) {
        match self.registry.state.lock() {
            Ok(mut state) => {
                if !state.maintenance {
                    state.fail_closed = true;
                }
                state.maintenance = false;
            }
            Err(poisoned) => poisoned.into_inner().fail_closed = true,
        }
    }
}
