use crate::{
    DependencyOperation, DependencyRequirement, Transaction, TransactionError,
    dependency_storage::{dependency_root, index_key},
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::{DependencyEdge, DependencyError, DependencyId};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn check_dependency_revision(
        &mut self,
        id: &DependencyId,
        expected: Revision,
        cancel: &CancellationToken,
    ) -> Result<DependencyEdge, TransactionError> {
        let edge = self
            .dependency_edge(id, cancel)?
            .ok_or(DependencyError::Missing)?;
        if edge.policy.revision() != expected {
            return Err(DependencyError::Conflict.into());
        }
        if self
            .dependency_policy_version(id, edge.policy.version(), cancel)?
            .as_ref()
            != Some(&edge)
        {
            return Err(DependencyError::Policy.into());
        }
        Ok(edge)
    }
    pub(crate) fn clear_dependency_indexes(
        &mut self,
        edge: &DependencyEdge,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        self.dependency_generation = self
            .dependency_generation
            .checked_add(1)
            .ok_or(DependencyError::Limit)?;
        let id = &edge.definition.id;
        self.stage_internal(
            &dependency_root("forward")?,
            &index_key(&edge.definition.target.record, id),
            None,
            cancel,
        )?;
        self.stage_internal(
            &dependency_root("reverse")?,
            &index_key(&edge.definition.source.record, id),
            None,
            cancel,
        )?;
        self.stage_internal(
            &dependency_root("edges")?,
            id.name().as_bytes(),
            None,
            cancel,
        )?;
        self.dependency_guards.retain(|guard| guard != id);
        Ok(())
    }
    pub fn remove_dependency(
        mut self,
        id: &DependencyId,
        expected: Revision,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, DependencyEdge), TransactionError> {
        self.authorize_dependency(DependencyOperation::Remove, Some(id), None, authorize)?;
        let edge = self.check_dependency_revision(id, expected, cancel)?;
        self.authorize_dependency_definition(
            DependencyOperation::Remove,
            &edge.definition,
            authorize,
        )?;
        self.authorize_dependency(DependencyOperation::InspectGraph, None, None, authorize)?;
        self.check_dependency_change(Some(id), None, cancel)?;
        self.clear_dependency_indexes(&edge, cancel)?;
        Ok((self, edge))
    }
}
