use crate::{
    AuthorizationAction, AuthorizationRequirement, BoundScript, ErrorCode, ExecutionError,
    PinnedCatalog, QueryBaseline, QueryExecutionLimits, QueryOutput, QuerySemantics,
    QueryStatistics, QueryStrategy, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_tx::CommittedChanges;
use sha2::{Digest, Sha256};
use std::io::Write;
pub struct ComparisonAuthorization {
    collection: orven_core::CollectionId,
    session: crate::limits::Budget,
    registry: orven_branch::RootRegistry,
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    query: [u8; 32],
    parameters: [u8; 32],
}
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
pub struct CanonicalResultDigest {
    pub format: u32,
    pub sha256: String,
    pub canonical_bytes: usize,
    pub rows: usize,
    pub aggregate_groups: usize,
}
#[derive(serde::Serialize)]
pub struct PlanComparison {
    pub equivalent: bool,
    pub direct: CanonicalResultDigest,
    pub candidate: CanonicalResultDigest,
    pub candidate_strategy: &'static str,
    pub direct_statistics: QueryStatistics,
    pub candidate_statistics: QueryStatistics,
}
struct DigestWriter(Sha256);
impl Write for DigestWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn digest(
    output: &QueryOutput,
    maximum: usize,
    cancel: &CancellationToken,
) -> Result<CanonicalResultDigest, ExecutionError> {
    let mut writer = DigestWriter(Sha256::new());
    let canonical_bytes = output.write_canonical_result(&mut writer, maximum, cancel)?;
    let sha256 = writer
        .0
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(CanonicalResultDigest {
        format: 1,
        sha256,
        canonical_bytes,
        rows: output.rows.len(),
        aggregate_groups: output.statistics.aggregate_groups,
    })
}
impl BoundScript<'_, '_> {
    pub fn authorize_comparison<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        authorize: &mut dyn FnMut(&AuthorizationRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<ComparisonAuthorization, ExecutionError> {
        self.require_read_execution(catalog)?;
        let requirements = self.authorization_requirements(catalog, cancel)?;
        for requirement in &requirements {
            if !authorize(requirement) {
                return Err(orven_core::Error::new(orven_core::ErrorKind::PermissionDenied).into());
            }
        }
        let resource = requirements
            .into_iter()
            .next()
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
            .resource;
        if !authorize(&AuthorizationRequirement {
            action: AuthorizationAction::ComparePlans,
            resource,
        }) {
            return Err(orven_core::Error::new(orven_core::ErrorKind::PermissionDenied).into());
        }
        Ok(ComparisonAuthorization {
            collection: catalog
                .collection()
                .ok_or(orven_catalog::CatalogError::Missing)?
                .id()
                .clone(),
            session: self.script.arena().budget.clone(),
            registry: catalog.registry.clone(),
            root: catalog.root().clone(),
            branch: catalog.selection().branch().clone(),
            query: self.normalized_query(catalog.statement(), cancel)?,
            parameters: Sha256::digest(self.parameters().canonical_data(cancel)?).into(),
        })
    }
    fn check_comparison<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        permit: &ComparisonAuthorization,
        cancel: &CancellationToken,
    ) -> Result<(), ExecutionError> {
        catalog.check(self, catalog.statement())?;
        if catalog.collection().map(|c| c.id()) != Some(&permit.collection)
            || !permit.registry.same_authority(&catalog.registry)
            || !permit.session.same_session(&self.script.arena().budget)
            || !permit.registry.same_authority(&catalog.registry)
            || !permit.root.same_version(catalog.root())
            || &permit.branch != catalog.selection().branch()
            || permit.query != self.normalized_query(catalog.statement(), cancel)?
            || permit.parameters
                != <[u8; 32]>::from(Sha256::digest(self.parameters().canonical_data(cancel)?))
        {
            return Err(failure(ErrorCode::TransactionScope));
        }
        Ok(())
    }
    pub fn compare_access_plans<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        permit: &ComparisonAuthorization,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<PlanComparison, ExecutionError> {
        let token = crate::query_deadline::window(limits, cancel)?;
        self.check_comparison(catalog, permit, &token)?;
        let (direct, direct_statistics) = {
            let plan = self.logical_plan(catalog, &token)?;
            let output = self.execute_prepared_plan(&plan, catalog, limits, &token)?;
            (
                digest(&output, limits.maximum_response_bytes, &token)?,
                output.statistics,
            )
        };
        let (candidate, candidate_statistics) = {
            let output = self.execute_query(catalog, limits, &token)?;
            (
                digest(&output, limits.maximum_response_bytes, &token)?,
                output.statistics,
            )
        };
        let comparison = PlanComparison {
            equivalent: direct == candidate,
            direct,
            candidate,
            candidate_strategy: "planned_access",
            direct_statistics,
            candidate_statistics,
        };
        crate::query_deadline::finish(Ok(comparison), &token)
    }
    pub fn compare_incremental<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        permit: &ComparisonAuthorization,
        request: IncrementalComparison<'_>,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<PlanComparison, ExecutionError> {
        let token = crate::query_deadline::window(limits, cancel)?;
        self.check_comparison(catalog, permit, &token)?;
        let (direct, direct_statistics) = {
            let plan = self.logical_plan(catalog, &token)?;
            let output = self.execute_prepared_plan(&plan, catalog, limits, &token)?;
            (
                digest(&output, limits.maximum_response_bytes, &token)?,
                output.statistics,
            )
        };
        let (candidate, candidate_statistics, strategy) = {
            let output = self.evaluate_candidate(
                catalog,
                request.baseline,
                request.changes,
                request.semantics,
                limits,
                &token,
            )?;
            (
                digest(&output.output, limits.maximum_response_bytes, &token)?,
                output.output.statistics,
                output.strategy,
            )
        };
        let candidate_strategy = match strategy {
            QueryStrategy::Incremental => "incremental",
            QueryStrategy::SharedPages => "shared_immutable_pages",
            QueryStrategy::Direct(reason) => reason,
        };
        let comparison = PlanComparison {
            equivalent: direct == candidate,
            direct,
            candidate,
            candidate_strategy,
            direct_statistics,
            candidate_statistics,
        };
        crate::query_deadline::finish(Ok(comparison), &token)
    }
}
pub struct IncrementalComparison<'a> {
    pub baseline: Option<&'a QueryBaseline>,
    pub changes: &'a [&'a CommittedChanges],
    pub semantics: QuerySemantics,
}
