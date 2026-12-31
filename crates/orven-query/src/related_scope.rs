use crate::{
    AuthorizationAction, AuthorizationRequirement, AuthorizationResource, BoundScript, ErrorCode,
    ExecutionError, Operation, PinnedCatalog, Projection, QuerySemantics, execution_error::failure,
};
use orven_catalog::{CatalogView, CollectionSelector};
use orven_core::{CollectionId, cancellation::CancellationToken, page::PageReader};
use std::collections::BTreeSet;
pub struct RelatedReadAuthorization {
    source: orven_core::CollectionId,
    session: crate::limits::Budget,
    registry: orven_branch::RootRegistry,
    root: orven_storage::tree::TreeRoot,
    branch: orven_branch::BranchIdentity,
    collections: BTreeSet<CollectionId>,
}
impl BoundScript<'_, '_> {
    pub fn authorize_related<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        collections: &[CollectionId],
        semantics: QuerySemantics,
        authorize: &mut dyn FnMut(&AuthorizationRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<RelatedReadAuthorization, ExecutionError> {
        semantics.validate()?;
        self.require_related_query(catalog)?;
        if collections.is_empty() || collections.len() > 16 {
            return Err(failure(ErrorCode::Limit));
        }
        for requirement in self.authorization_requirements(catalog, cancel)? {
            if !authorize(&requirement) {
                return Err(denied());
            }
        }
        let mut allowed = BTreeSet::new();
        for collection in collections {
            crate::lexer::check_cancel(cancel, 0)?;
            let requirement = AuthorizationRequirement {
                action: AuthorizationAction::Operation(Operation::DocumentRead),
                resource: AuthorizationResource {
                    store: catalog.root().store_id().clone(),
                    database: catalog.root().database().clone(),
                    branch: Some(catalog.selection().branch().clone()),
                    collection: Some(collection.clone()),
                    requested_name: None,
                    snapshot: catalog.selection().pin().reference().snapshot().cloned(),
                },
            };
            if !authorize(&requirement) {
                return Err(denied());
            }
            CatalogView::new(catalog.reader(), catalog.root())
                .collection(CollectionSelector::Id(collection), cancel)?
                .filter(|c| !c.is_retired())
                .ok_or(orven_catalog::CatalogError::Missing)?;
            allowed.insert(collection.clone());
        }
        Ok(RelatedReadAuthorization {
            source: catalog
                .collection()
                .ok_or(orven_catalog::CatalogError::Missing)?
                .id()
                .clone(),
            session: self.script.arena().budget.clone(),
            registry: catalog.registry.clone(),
            root: catalog.root().clone(),
            branch: catalog.selection().branch().clone(),
            collections: allowed,
        })
    }
    pub(crate) fn require_related_query<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
    ) -> Result<(), ExecutionError> {
        self.require_read_execution(catalog)?;
        let read = self.read_request(catalog.statement())?;
        if !read.aggregates.is_empty()
            || read.cursor.is_some()
            || !matches!(read.projection, Projection::All)
        {
            return Err(failure(ErrorCode::ExecutionUnsupported));
        }
        Ok(())
    }
}
impl RelatedReadAuthorization {
    pub(crate) fn check_source<R: PageReader + ?Sized>(
        &self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
    ) -> Result<(), ExecutionError> {
        catalog.check(bound, catalog.statement())?;
        if !self.session.same_session(&bound.script.arena().budget)
            || !self.registry.same_authority(&catalog.registry)
            || !self.root.same_version(catalog.root())
            || &self.branch != catalog.selection().branch()
            || catalog.collection().map(|c| c.id()) != Some(&self.source)
        {
            return Err(denied());
        }
        Ok(())
    }

    pub(crate) fn check<R: PageReader + ?Sized>(
        &self,
        bound: &BoundScript<'_, '_>,
        catalog: &PinnedCatalog<'_, '_, R>,
        collection: &CollectionId,
    ) -> Result<(), ExecutionError> {
        catalog.check(bound, catalog.statement())?;
        if !self.session.same_session(&bound.script.arena().budget)
            || !self.registry.same_authority(&catalog.registry)
            || !self.root.same_version(catalog.root())
            || &self.branch != catalog.selection().branch()
            || !self.collections.contains(collection)
        {
            return Err(denied());
        }
        Ok(())
    }
}
fn denied() -> ExecutionError {
    orven_core::Error::new(orven_core::ErrorKind::PermissionDenied).into()
}
