use crate::{
    BoundScript, ErrorCode, ExecutionError, Operation, ParsedOperation as P, PinnedCatalog,
    execution_error::failure,
};
use orven_branch::BranchIdentity;
use orven_core::{
    CollectionId,
    cancellation::CancellationToken,
    identifier::StoreId,
    page::PageReader,
    scope::{DatabaseScope, SnapshotReference},
    value::DocumentValue,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthorizationAction {
    ComparePlans,
    Operation(Operation),
    ReadBranchSource,
}
#[derive(Clone)]
pub struct AuthorizationResource {
    pub store: StoreId,
    pub database: DatabaseScope,
    pub branch: Option<BranchIdentity>,
    pub collection: Option<CollectionId>,
    pub requested_name: Option<String>,
    pub snapshot: Option<SnapshotReference>,
}
pub struct AuthorizationRequirement {
    pub action: AuthorizationAction,
    pub resource: AuthorizationResource,
}
impl BoundScript<'_, '_> {
    pub fn authorization_requirements<R: PageReader + ?Sized>(
        &self,
        catalog: &PinnedCatalog<'_, '_, R>,
        cancel: &CancellationToken,
    ) -> Result<Vec<AuthorizationRequirement>, ExecutionError> {
        catalog.check(self, catalog.statement())?;
        crate::lexer::check_cancel(cancel, 0)?;
        let statement = self
            .script
            .statements()
            .get(catalog.statement() - 1)
            .ok_or_else(|| failure(ErrorCode::InvalidArgument))?;
        let name = match statement.parsed() {
            P::BranchCreate(request) => Some(request.name),
            P::CollectionCreate(request) => Some(request.name),
            P::IndexCreate(request) => Some(request.name),
            P::IndexDrop(request) | P::IndexRebuild(request) => Some(request.name),
            _ => None,
        };
        let requested_name = name
            .map(|id| match self.value(id)? {
                DocumentValue::String(name) => {
                    self.script.arena().budget.copy(name, statement.span())
                }
                _ => Err(self.bad(id)),
            })
            .transpose()?;
        let branch = if statement.operation() == Operation::BranchCreate {
            None
        } else {
            Some(catalog.selection().branch().clone())
        };
        let resource = AuthorizationResource {
            store: catalog.root().store_id().clone(),
            database: catalog.database().scope().clone(),
            branch,
            collection: catalog.collection().map(|c| c.id().clone()),
            requested_name,
            snapshot: catalog.selection().pin().reference().snapshot().cloned(),
        };
        let mut requirements = Vec::new();
        self.script
            .arena()
            .budget
            .reserve(&mut requirements, 1, 2, statement.span())?;
        requirements.push(AuthorizationRequirement {
            action: AuthorizationAction::Operation(statement.operation()),
            resource,
        });
        if statement.operation() == Operation::BranchCreate {
            self.script
                .arena()
                .budget
                .reserve(&mut requirements, 1, 2, statement.span())?;
            requirements.push(AuthorizationRequirement {
                action: AuthorizationAction::ReadBranchSource,
                resource: AuthorizationResource {
                    store: catalog.root().store_id().clone(),
                    database: catalog.database().scope().clone(),
                    branch: Some(catalog.selection().branch().clone()),
                    collection: None,
                    requested_name: None,
                    snapshot: catalog.selection().pin().reference().snapshot().cloned(),
                },
            });
        }
        if matches!(statement.parsed(),P::DocumentExplain(read)if read.analyze) {
            let resource = requirements
                .first()
                .ok_or_else(|| failure(ErrorCode::InvalidArgument))?
                .resource
                .clone();
            requirements.push(AuthorizationRequirement {
                action: AuthorizationAction::Operation(Operation::DocumentRead),
                resource,
            });
        }
        Ok(requirements)
    }
}
