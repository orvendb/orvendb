use crate::{
    Transaction, TransactionError,
    dependency_storage::{dependency_root, dependency_scope, index_key, policy_key},
};
use orven_core::{cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyDefinition, DependencyEdge, DependencyError, DependencyId, DependencyRecord,
    DependencyValue,
};
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DependencyOperation {
    ReadPredicateSource,
    Reactivate,
    Insert,
    Remove,
    Replace,
    ReadSource,
    ReadTarget,
    InspectGraph,
    ConfigureLimits,
}
pub struct DependencyRequirement {
    pub operation: DependencyOperation,
    pub branch: orven_branch::BranchIdentity,
    pub edge: Option<DependencyId>,
    pub record: Option<DependencyRecord>,
    pub collection: Option<orven_core::CollectionId>,
}
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn authorize_dependency(
        &self,
        operation: DependencyOperation,
        id: Option<&DependencyId>,
        record: Option<&DependencyRecord>,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
    ) -> Result<(), TransactionError> {
        self.check_document_database()?;
        if !authorize(&DependencyRequirement {
            collection: record
                .map(|r| r.reference().map(|v| v.collection().clone()))
                .transpose()?,
            operation,
            branch: self.identity().branch().clone(),
            edge: id.cloned(),
            record: record.cloned(),
        }) {
            return Err(DependencyError::Denied.into());
        }
        Ok(())
    }
    pub(crate) fn authorize_dependency_definition(
        &self,
        operation: DependencyOperation,
        definition: &DependencyDefinition,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
    ) -> Result<(), TransactionError> {
        definition.validate_for(&dependency_scope(self.identity().branch())?)?;
        self.authorize_dependency(operation, Some(&definition.id), None, authorize)?;
        self.authorize_dependency(
            DependencyOperation::ReadSource,
            Some(&definition.id),
            Some(&definition.source.record),
            authorize,
        )?;
        self.authorize_dependency(
            DependencyOperation::ReadTarget,
            Some(&definition.id),
            Some(&definition.target.record),
            authorize,
        )
    }
    pub(crate) fn register_dependency_mutation(
        &mut self,
        id: &DependencyId,
    ) -> Result<(), TransactionError> {
        if !self.dependency_guards.contains(id) {
            let bytes = id.encode()?.len().saturating_mul(2).saturating_add(256);
            if self.dependency_guards.len() >= self.limits().maximum_keys()
                || self.tracked_bytes().saturating_add(bytes) > self.limits().maximum_bytes()
            {
                return Err(DependencyError::Limit.into());
            }
            self.dependency_guards.try_reserve(1)?;
            self.read_bytes += bytes;
            self.dependency_guards.push(id.clone());
        }
        Ok(())
    }
    pub(crate) fn stage_dependency_edge(
        &mut self,
        edge: &DependencyEdge,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let id = &edge.definition.id;
        let encoded = edge.encode()?;
        if self
            .dependency_policy_version(id, edge.policy.version(), cancel)?
            .is_some()
        {
            return Err(DependencyError::Conflict.into());
        }
        self.dependency_generation = self
            .dependency_generation
            .checked_add(1)
            .ok_or(DependencyError::Limit)?;
        self.stage_internal(
            &dependency_root("policies")?,
            &policy_key(id, edge.policy.version()),
            Some(&encoded),
            cancel,
        )?;
        self.stage_internal(
            &dependency_root("forward")?,
            &index_key(&edge.definition.target.record, id),
            Some(&encoded),
            cancel,
        )?;
        self.stage_internal(
            &dependency_root("reverse")?,
            &index_key(&edge.definition.source.record, id),
            Some(&encoded),
            cancel,
        )?;
        self.stage_internal(
            &dependency_root("edges")?,
            id.name().as_bytes(),
            Some(&encoded),
            cancel,
        )?;
        self.register_dependency_mutation(id)
    }
    pub fn insert_dependency(
        mut self,
        definition: DependencyDefinition,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, DependencyEdge), TransactionError> {
        self.authorize_dependency_definition(DependencyOperation::Insert, &definition, authorize)?;
        if self
            .dependency_predicate_policy_version(&definition.id, 1, cancel)?
            .is_some()
            || self.dependency_edge(&definition.id, cancel)?.is_some()
            || self
                .dependency_policy_version(&definition.id, 1, cancel)?
                .is_some()
        {
            return Err(DependencyError::Conflict.into());
        }
        let edge = DependencyEdge::new(definition, crate::catalog::catalog_revision()?)?;
        self.authorize_dependency(DependencyOperation::InspectGraph, None, None, authorize)?;
        self.check_dependency_change(None, Some(&edge), cancel)?;
        self.validate_dependency_records(&edge, cancel)?;
        self.stage_dependency_edge(&edge, cancel)?;
        Ok((self, edge))
    }
}
