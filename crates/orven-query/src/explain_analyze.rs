use crate::{
    AuthorizationRequirement, BoundScript, ErrorCode, ExecutionError, PinnedCatalog,
    QueryExecutionLimits, execution_error::failure,
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use sha2::{Digest, Sha256};
pub struct AnalyzeAuthorization {
    collection: orven_core::CollectionId,
    registry: orven_branch::RootRegistry,
    session: crate::limits::Budget,
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    query: [u8; 32],
    parameters: [u8; 32],
}
impl BoundScript<'_, '_> {
    pub fn authorize_explain<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        authorize: &mut dyn FnMut(&AuthorizationRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<AnalyzeAuthorization, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        if !self.read_request(catalog.statement())?.analyze {
            return Err(failure(ErrorCode::InvalidArgument));
        }
        for requirement in self.authorization_requirements(catalog, cancel)? {
            if !authorize(&requirement) {
                return Err(orven_core::Error::new(orven_core::ErrorKind::PermissionDenied).into());
            }
        }
        Ok(AnalyzeAuthorization {
            collection: catalog
                .collection()
                .ok_or(orven_catalog::CatalogError::Missing)?
                .id()
                .clone(),
            registry: catalog.registry.clone(),
            session: self.script.arena().budget.clone(),
            root: catalog.root().clone(),
            branch: catalog.selection().branch().clone(),
            query: self.normalized_query(catalog.statement(), cancel)?,
            parameters: Sha256::digest(self.parameters().canonical_data(cancel)?).into(),
        })
    }
    pub fn explain_analyze<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        permit: &AnalyzeAuthorization,
        limits: QueryExecutionLimits,
        cancel: &CancellationToken,
    ) -> Result<serde_json::Value, ExecutionError> {
        let token = crate::query_deadline::window(limits, cancel)?;
        if catalog.collection().map(|c| c.id()) != Some(&permit.collection)
            || !permit.registry.same_authority(&catalog.registry)
            || !permit.session.same_session(&self.script.arena().budget)
            || !permit.root.same_version(catalog.root())
            || &permit.branch != catalog.selection().branch()
            || permit.query != self.normalized_query(catalog.statement(), &token)?
            || permit.parameters
                != <[u8; 32]>::from(Sha256::digest(self.parameters().canonical_data(&token)?))
        {
            return Err(failure(ErrorCode::TransactionScope));
        }
        let reader = catalog.reader().fork_reader();
        let pinned = catalog.with_reader(&reader);
        let start = std::time::Instant::now();
        let plan = self.plan_query(&pinned, &token)?;
        let mut rendered = self.render_plan(&plan, &pinned, &token)?;
        let mut output = self.execute_physical(&plan, &pinned, limits, &token)?;
        let requests = output
            .statistics
            .logical_page_read_requests
            .unwrap_or(0)
            .saturating_add(reader.page_read_requests());
        let bytes = output
            .statistics
            .logical_page_bytes_returned
            .unwrap_or(0)
            .saturating_add(reader.page_bytes_returned());
        output.finish_statistics(start, Some((requests, bytes)));
        if let Some(fields) = rendered.as_object_mut() {
            fields.insert("executed".into(), true.into());
            fields.insert("statistics".into(), serde_json::json!(output.statistics));
        }
        crate::result_encoding::json_size(&rendered, limits.maximum_response_bytes)?;
        crate::query_deadline::finish(Ok(rendered), &token)
    }
}
