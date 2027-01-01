use crate::{BoundScript, ExecutionError, PinnedCatalog, QuerySemantics};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use sha2::{Digest, Sha256};
#[derive(Clone)]
pub struct PlanCacheKey {
    pub(crate) digest: [u8; 32],
    pub(crate) registry: orven_branch::RootRegistry,
    pub(crate) branch: orven_branch::BranchIdentity,
    pub(crate) root: orven_storage::tree::TreeRoot,
    pub(crate) collection: orven_core::CollectionId,
    pub(crate) semantics: QuerySemantics,
}
impl PlanCacheKey {
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn same_as(&self, other: &Self) -> bool {
        self.digest == other.digest
            && self.registry.same_authority(&other.registry)
            && self.branch == other.branch
            && self.root.same_version(&other.root)
            && self.collection == other.collection
            && self.semantics == other.semantics
    }
    pub fn memory_bytes(&self) -> usize {
        2048
    }
}
fn part(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_be_bytes());
    hash.update(bytes);
}
impl BoundScript<'_, '_> {
    pub fn plan_cache_key<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        semantics: QuerySemantics,
        cancel: &CancellationToken,
    ) -> Result<PlanCacheKey, ExecutionError> {
        semantics.validate()?;
        self.require_read_execution(catalog)?;
        self.operation_types(catalog, cancel)?;
        let collection = catalog
            .collection()
            .ok_or(orven_catalog::CatalogError::Missing)?
            .id()
            .clone();
        let mut hash = Sha256::new();
        hash.update(b"ORVEN-PLAN-CACHE-1");
        hash.update(crate::QUERY_SEMANTIC_VERSION.to_be_bytes());
        hash.update(crate::GRAMMAR_VERSION.to_be_bytes());
        part(&mut hash, &catalog.selection().branch().encode()?);
        part(
            &mut hash,
            &catalog
                .root()
                .local()
                .encode()
                .map_err(orven_tx::TransactionError::from)?,
        );
        hash.update(catalog.root().page_size().bytes().to_be_bytes());
        part(&mut hash, collection.as_str().as_bytes());
        hash.update(self.normalized_query(catalog.statement(), cancel)?);
        part(&mut hash, &self.parameters().canonical_data(cancel)?);
        if let Some(schema) = catalog.schema() {
            hash.update([1]);
            part(&mut hash, &schema.encode()?);
        } else {
            hash.update([0]);
        }
        hash.update((catalog.indexes().len() as u64).to_be_bytes());
        for index in catalog.indexes() {
            crate::lexer::check_cancel(cancel, 0)?;
            part(
                &mut hash,
                &index.encode().map_err(orven_tx::TransactionError::from)?,
            );
        }
        hash.update(semantics.authorization);
        for generation in [semantics.policy, semantics.lifecycle, semantics.visibility] {
            hash.update(generation.to_be_bytes());
        }
        hash.update(semantics.clock_micros.to_be_bytes());
        let lifecycle = catalog.lifecycle_cache_key(cancel)?;
        if lifecycle.requires_time_evaluation()
            || self.time_dependent_query(catalog.statement(), cancel)?
            || self.state_dependent_query(catalog.statement(), cancel)?
        {
            hash.update(
                catalog
                    .lifecycle_time()
                    .context()
                    .effective_time()
                    .unix_micros()
                    .to_be_bytes(),
            );
            hash.update([match catalog.lifecycle_time().context() {
                orven_core::clock::ClockContext::Authoritative(_) => 0,
                orven_core::clock::ClockContext::Pinned(_) => 1,
                orven_core::clock::ClockContext::Simulated(_) => 2,
            }]);
        }
        Ok(PlanCacheKey {
            digest: hash.finalize().into(),
            registry: catalog.registry.clone(),
            branch: catalog.selection().branch().clone(),
            root: catalog.root().clone(),
            collection,
            semantics,
        })
    }
}
