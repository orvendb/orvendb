use crate::{
    DependencyOperation, DependencyRequirement, Transaction, TransactionError,
    dependency_storage::{dependency_root, dependency_scope, index_key, policy_key},
    predicate_storage::collection_key,
};
use orven_core::{Revision, cancellation::CancellationToken, page::PageReader};
use orven_dependency::{
    DependencyError, DependencyId, DependencyPredicate, DependencyPredicateDefinition,
    DependencyValue,
};
impl<R: PageReader + ?Sized> Transaction<'_, '_, R> {
    pub(crate) fn authorize_dependency_predicate(
        &self,
        operation: DependencyOperation,
        definition: &DependencyPredicateDefinition,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
    ) -> Result<(), TransactionError> {
        definition.validate()?;
        if definition.id.scope() != &dependency_scope(self.identity().branch())? {
            return Err(DependencyError::Scope.into());
        }
        self.authorize_dependency(
            operation,
            Some(&definition.id),
            Some(&definition.target),
            authorize,
        )?;
        self.authorize_dependency(DependencyOperation::InspectGraph, None, None, authorize)?;
        if !authorize(&DependencyRequirement {
            operation: DependencyOperation::ReadPredicateSource,
            branch: self.identity().branch().clone(),
            edge: Some(definition.id.clone()),
            record: None,
            collection: Some(definition.source.index.collection()?),
        }) {
            return Err(DependencyError::Denied.into());
        }
        Ok(())
    }
    fn stage_dependency_predicate(
        &mut self,
        predicate: &DependencyPredicate,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let id = &predicate.definition.id;
        if self
            .dependency_predicate_policy_version(id, predicate.policy.version(), cancel)?
            .is_some()
        {
            return Err(DependencyError::Conflict.into());
        }
        let bytes = predicate.encode()?;
        for (root, key) in [
            (
                "predicate_policies",
                policy_key(id, predicate.policy.version()),
            ),
            ("predicates", id.name().as_bytes().to_vec()),
            (
                "predicate_targets",
                index_key(&predicate.definition.target, id),
            ),
            ("predicate_collections", collection_key(predicate)?),
        ] {
            self.stage_internal(&dependency_root(root)?, &key, Some(&bytes), cancel)?;
        }
        self.dependency_generation = self
            .dependency_generation
            .checked_add(1)
            .ok_or(DependencyError::Limit)?;
        Ok(())
    }
    fn clear_dependency_predicate(
        &mut self,
        predicate: &DependencyPredicate,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let id = &predicate.definition.id;
        for (root, key) in [
            ("predicates", id.name().as_bytes().to_vec()),
            (
                "predicate_targets",
                index_key(&predicate.definition.target, id),
            ),
            ("predicate_collections", collection_key(predicate)?),
        ] {
            self.stage_internal(&dependency_root(root)?, &key, None, cancel)?;
        }
        self.dependency_generation = self
            .dependency_generation
            .checked_add(1)
            .ok_or(DependencyError::Limit)?;
        Ok(())
    }
    fn check_predicate_insertion(
        &mut self,
        predicate: &DependencyPredicate,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let target = predicate.definition.target.reference()?;
        if self
            .collection(
                orven_catalog::CollectionSelector::Id(target.collection()),
                cancel,
            )?
            .is_none()
            || self
                .document(
                    target.collection(),
                    target.record(),
                    orven_document::ValueLimits::default(),
                    cancel,
                )?
                .is_none()
        {
            return Err(DependencyError::Missing.into());
        }
        let observation = self.evaluate_dependency_predicate(predicate, cancel)?;
        if !observation.is_satisfied() {
            return Err(DependencyError::Evidence.into());
        }
        let edges = self.dependency_graph_edges(cancel)?;
        let mut observations = self.predicate_observations(cancel)?;
        observations.retain(|o| o.predicate.definition.id != predicate.definition.id);
        observations.push(observation);
        crate::predicate_plan::make_predicate_plan(
            &edges,
            &observations,
            self.dependency_graph_limits(cancel)?,
            cancel,
        )?;
        Ok(())
    }
    pub fn insert_dependency_predicate(
        mut self,
        definition: DependencyPredicateDefinition,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, DependencyPredicate), TransactionError> {
        self.authorize_dependency_predicate(DependencyOperation::Insert, &definition, authorize)?;
        let id = &definition.id;
        if self.dependency_edge(id, cancel)?.is_some()
            || self.dependency_policy_version(id, 1, cancel)?.is_some()
            || self.dependency_predicate(id, cancel)?.is_some()
            || self
                .dependency_predicate_policy_version(id, 1, cancel)?
                .is_some()
        {
            return Err(DependencyError::Conflict.into());
        }
        let predicate = DependencyPredicate::new(definition, crate::catalog::catalog_revision()?)?;
        self.check_predicate_insertion(&predicate, cancel)?;
        self.stage_dependency_predicate(&predicate, cancel)?;
        Ok((self, predicate))
    }
    pub fn replace_dependency_predicate(
        mut self,
        definition: DependencyPredicateDefinition,
        expected: Revision,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, DependencyPredicate), TransactionError> {
        let old = self
            .dependency_predicate(&definition.id, cancel)?
            .ok_or(DependencyError::Missing)?;
        self.authorize_dependency_predicate(
            DependencyOperation::Replace,
            &old.definition,
            authorize,
        )?;
        self.authorize_dependency_predicate(DependencyOperation::Replace, &definition, authorize)?;
        if old.policy.revision() != expected
            || self
                .dependency_predicate_policy_version(&definition.id, old.policy.version(), cancel)?
                .as_ref()
                != Some(&old)
        {
            return Err(DependencyError::Conflict.into());
        }
        let predicate = old.replacement(definition, crate::catalog::catalog_revision()?)?;
        self.check_predicate_insertion(&predicate, cancel)?;
        self.clear_dependency_predicate(&old, cancel)?;
        self.stage_dependency_predicate(&predicate, cancel)?;
        Ok((self, predicate))
    }
    pub fn remove_dependency_predicate(
        mut self,
        id: &DependencyId,
        expected: Revision,
        authorize: &mut dyn FnMut(&DependencyRequirement) -> bool,
        cancel: &CancellationToken,
    ) -> Result<(Self, DependencyPredicate), TransactionError> {
        let predicate = self
            .dependency_predicate(id, cancel)?
            .ok_or(DependencyError::Missing)?;
        self.authorize_dependency_predicate(
            DependencyOperation::Remove,
            &predicate.definition,
            authorize,
        )?;
        if predicate.policy.revision() != expected
            || self
                .dependency_predicate_policy_version(id, predicate.policy.version(), cancel)?
                .as_ref()
                != Some(&predicate)
        {
            return Err(DependencyError::Conflict.into());
        }
        self.clear_dependency_predicate(&predicate, cancel)?;
        Ok((self, predicate))
    }
    pub(crate) fn validate_predicate_mutations(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<(), TransactionError> {
        let tree = dependency_root("predicates")?;
        let ids: Vec<_> = self
            .writes
            .iter()
            .filter(|w| w.root == tree && w.after().is_some())
            .map(|w| w.key.clone())
            .collect();
        for key in ids {
            let name = std::str::from_utf8(&key).map_err(|_| DependencyError::Encoding)?;
            let id = DependencyId::new(dependency_scope(self.identity().branch())?, name)?;
            let predicate = self
                .dependency_predicate(&id, cancel)?
                .ok_or(DependencyError::Missing)?;
            let target = predicate.definition.target.reference()?;
            if self
                .collection(
                    orven_catalog::CollectionSelector::Id(target.collection()),
                    cancel,
                )?
                .is_none()
                || self
                    .document(
                        target.collection(),
                        target.record(),
                        orven_document::ValueLimits::default(),
                        cancel,
                    )?
                    .is_none()
            {
                return Err(DependencyError::Missing.into());
            }
            if !self
                .evaluate_dependency_predicate(&predicate, cancel)?
                .is_satisfied()
            {
                return Err(DependencyError::Evidence.into());
            }
        }
        Ok(())
    }
}
