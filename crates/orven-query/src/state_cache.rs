use crate::{ExecutionError, PinnedCatalog};
use orven_core::{cancellation::CancellationToken, page::PageReader};
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StateCacheKey {
    scope: Option<orven_tx::state::StateScope>,
    policies: Vec<Option<orven_storage::tree::TreeRoot>>,
    records: Option<orven_storage::tree::TreeRoot>,
}
impl StateCacheKey {
    pub fn same_policy(&self, other: &Self) -> bool {
        self.scope == other.scope && self.policies == other.policies
    }
}
impl<R: PageReader + ?Sized> PinnedCatalog<'_, '_, R> {
    pub fn state_cache_key(
        &self,
        cancel: &CancellationToken,
    ) -> Result<StateCacheKey, ExecutionError> {
        let mut policies = Vec::new();
        for name in ["versions", "latest", "active", "retired"] {
            policies.push(orven_catalog::CatalogRoots::lookup(
                self.reader(),
                self.root(),
                &orven_tx::state_root(name)?,
                cancel,
            )?);
        }
        let records = orven_catalog::CatalogRoots::lookup(
            self.reader(),
            self.root(),
            &orven_tx::state_root("records")?,
            cancel,
        )?;
        let scope = if records.is_some() || policies.iter().any(Option::is_some) {
            Some(
                orven_tx::dependency_scope(self.selection().branch())
                    .map_err(orven_tx::TransactionError::from)?,
            )
        } else {
            None
        };
        Ok(StateCacheKey {
            scope,
            policies,
            records,
        })
    }
}
