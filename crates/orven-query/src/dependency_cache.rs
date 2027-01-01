use crate::{ExecutionError, PinnedCatalog};
use orven_core::{cancellation::CancellationToken, page::PageReader};
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DependencyCacheKey {
    scope: Option<orven_tx::dependency::DependencyScope>,
    graph: Vec<Option<orven_storage::tree::TreeRoot>>,
    visibility: Option<orven_storage::tree::TreeRoot>,
}
impl DependencyCacheKey {
    pub fn managed(&self) -> bool {
        self.scope.is_some()
    }
    pub fn same_graph(&self, other: &Self) -> bool {
        self.scope == other.scope && self.graph == other.graph
    }
    pub fn same_visibility(&self, other: &Self) -> bool {
        self == other
    }
}
impl<R: PageReader + ?Sized> PinnedCatalog<'_, '_, R> {
    pub fn dependency_cache_key(
        &self,
        cancel: &CancellationToken,
    ) -> Result<DependencyCacheKey, ExecutionError> {
        let mut graph = Vec::new();
        for name in [
            "edges",
            "policies",
            "forward",
            "reverse",
            "limits",
            "predicates",
            "predicate_policies",
            "predicate_targets",
            "predicate_collections",
        ] {
            graph.push(orven_catalog::CatalogRoots::lookup(
                self.reader(),
                self.root(),
                &orven_tx::dependency_root(name)?,
                cancel,
            )?);
        }
        let visibility = orven_catalog::CatalogRoots::lookup(
            self.reader(),
            self.root(),
            &orven_tx::dependency_root("states")?,
            cancel,
        )?;
        let managed = visibility.is_some() || graph.iter().any(Option::is_some);
        if managed {
            graph.push(orven_catalog::CatalogRoots::lookup(
                self.reader(),
                self.root(),
                &orven_index::metadata_root().map_err(orven_tx::TransactionError::from)?,
                cancel,
            )?);
        }
        Ok(DependencyCacheKey {
            scope: if managed {
                Some(
                    orven_tx::dependency_scope(self.selection().branch())
                        .map_err(orven_tx::TransactionError::from)?,
                )
            } else {
                None
            },
            graph,
            visibility,
        })
    }
}
